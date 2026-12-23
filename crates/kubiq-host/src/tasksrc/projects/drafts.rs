//! The review draft: a review that is only in Kubiq until a person publishes it.
//!
//! It is one machine's work, so it is in the project's `local` directory and not in the shared
//! `tasksrc.toml`. The host checks each entry against the pull request that it read last, so an
//! entry that cannot arrive says so before anybody publishes.

use kubiq_proto::ids::TaskSrcQueryId;
use kubiq_proto::providers::{
    Action, DraftAt, DraftEdit, DraftEntry, DraftState, Note, ProvidersEvent, PullDetail, PullRef,
    PullState, Refusal, ReviewDraft, Verdict,
};

use super::pulls::{busy_name, same_head};
use super::{Call, spawn};
use crate::tasksrc::rights;
use crate::tasksrc::service::hold;

pub const REVIEWS_FILE: &str = "reviews.json";

/// Said when the answer to a publish was lost.
const PERHAPS: &str = "It may have arrived. Look at the pull request before you send it again.";

/// Say for each entry why it cannot be published, or that it can.
pub fn check(draft: &mut ReviewDraft, detail: &PullDetail) {
    for entry in &mut draft.entries {
        entry.invalid = match &entry.at {
            DraftAt::Summary => None,
            DraftAt::Line(at) => match detail.files.iter().find(|file| file.path == at.path) {
                None => Some(format!("{} is not in this pull request.", at.path)),
                Some(file) if !file.has_line(at.side, at.line) => Some(format!(
                    "Line {} of {} is not in the changes.",
                    at.line, at.path
                )),
                Some(_) => None,
            },
            DraftAt::Thread(id) => (!detail.threads.iter().any(|one| one.id == *id))
                .then(|| "The thread is not there any more.".to_string()),
        };
    }
}

/// Apply one change that a window asked for. `None` is a draft that is gone.
fn apply(draft: &mut ReviewDraft, edit: DraftEdit) -> Option<()> {
    // Only the host knows what is at the provider.
    let asked = |state: &DraftState| {
        matches!(
            state,
            DraftState::Proposed | DraftState::Accepted | DraftState::Dropped
        )
    };
    match edit {
        DraftEdit::Put(mut entry) => {
            let held = draft.entries.iter().position(|one| one.id == entry.id);
            let published = held.is_some_and(|at| draft.entries[at].state == DraftState::Published);
            if !published {
                if !asked(&entry.state) {
                    entry.state = DraftState::Accepted;
                }
                match held {
                    Some(at) => draft.entries[at] = entry,
                    None => draft.entries.push(entry),
                }
            }
        }
        DraftEdit::SetState { entry, state } => {
            if let Some(held) = draft
                .entries
                .iter_mut()
                .find(|one| one.id == entry && one.state != DraftState::Published)
                && asked(&state)
            {
                held.state = state;
            }
        }
        DraftEdit::Verdict(verdict) => draft.verdict = verdict,
        DraftEdit::Discard => return None,
    }
    Some(())
}

impl Call {
    fn read_reviews(&self) -> Vec<ReviewDraft> {
        let Ok(raw) = std::fs::read(&self.reviews) else {
            return Vec::new();
        };
        serde_json::from_slice(&raw).unwrap_or_else(|error| {
            tracing::warn!("the review drafts could not be read: {error}");
            // The text of a person is in it, so the file is kept beside the new one.
            if let Err(error) = crate::atomic::preserve_aside(&self.reviews, chrono::Utc::now()) {
                tracing::warn!("the review drafts could not be set aside: {error}");
            }
            Vec::new()
        })
    }

    pub fn draft(&self, at: &PullRef) -> Option<ReviewDraft> {
        let _held = hold(&self.shared.reviews);
        self.read_reviews().into_iter().find(|one| one.pull == *at)
    }

    /// Change one draft, check it, store it and tell every window. `None` from `change` drops it.
    fn change_draft(&self, at: &PullRef, change: impl FnOnce(&mut ReviewDraft) -> Option<()>) {
        let detail = self.shared.memory.lock().details.get(at).cloned();
        let _held = hold(&self.shared.reviews);
        let mut all = self.read_reviews();
        let before = all.clone();
        let mut draft = match all.iter().position(|one| one.pull == *at) {
            Some(found) => all.remove(found),
            None => ReviewDraft {
                pull: at.clone(),
                verdict: None,
                entries: Vec::new(),
            },
        };
        let kept =
            change(&mut draft).is_some() && !(draft.entries.is_empty() && draft.verdict.is_none());
        if kept {
            if let Some(detail) = &detail {
                check(&mut draft, detail);
            }
            all.push(draft.clone());
        }
        // A draft goes to the end of the list, so the order alone is not a change.
        if kept && before.contains(&draft) {
            return;
        }
        let saved = serde_json::to_vec_pretty(&all)
            .map_err(std::io::Error::from)
            .and_then(|raw| {
                if let Some(folder) = self.reviews.parent() {
                    std::fs::create_dir_all(folder)?;
                }
                crate::atomic::write_atomic(&self.reviews, &raw)
            });
        if let Err(error) = saved {
            tracing::error!("the review draft could not be written: {error}");
        }
        self.tell_all(ProvidersEvent::Draft {
            pull: at.clone(),
            draft: kept.then(|| Box::new(draft)),
        });
    }

    pub fn edit_draft(self, at: &PullRef, edit: DraftEdit) {
        self.change_draft(at, |draft| apply(draft, edit));
        // After a restart nothing was read yet, so the check comes a moment later.
        if self.shared.memory.lock().details.contains_key(at) {
            return;
        }
        let at = at.clone();
        spawn("providers-draft", move || {
            let read = self
                .side_of(at.provider)
                .and_then(|side| side.read_pull(&at));
            match read {
                Ok(_) => self.recheck_draft(&at),
                Err(why) => tracing::warn!("a review draft could not be checked: {why}"),
            }
        });
    }

    /// Check a draft again after its pull request was read.
    pub fn recheck_draft(&self, at: &PullRef) {
        if self.draft(at).is_some() {
            self.change_draft(at, |_| Some(()));
        }
    }

    /// Send every entry that goes, and the verdict.
    ///
    /// The pull request is read again first: a push after the review can take away the lines that
    /// a comment is on. What arrived is marked, and the draft goes only when nothing is left. A
    /// verdict is for the commit `head`, which the user looked at.
    pub fn publish_draft(
        &self,
        ask: TaskSrcQueryId,
        at: &PullRef,
        head: &str,
    ) -> Result<(), Refusal> {
        let _busy = self.busy(busy_name(at));
        let side = self.side_of(at.provider)?;
        let detail = side.read_pull(at)?;
        self.recheck_draft(at);
        let draft = self
            .draft(at)
            .ok_or_else(|| Refusal::Missing("There is no draft to publish.".into()))?;
        if detail.row.state != PullState::Open {
            return Err(Refusal::Denied("The pull request is not open.".into()));
        }
        let entries: Vec<DraftEntry> = draft
            .entries
            .iter()
            .filter(|entry| entry.goes())
            .cloned()
            .collect();
        let verdict = draft.verdict;
        if entries.is_empty() && verdict.is_none_or(|one| one == Verdict::Comment) {
            return Err(Refusal::Other("There is nothing to publish.".into()));
        }
        let traits = side.provider.traits();
        let rights = rights::of_pull(&traits, &side.denied(), &detail);
        if !entries.is_empty() {
            rights::enforce(rights.of(Action::Thread), true)?;
        }
        if let Some(verdict) = verdict.filter(|one| *one != Verdict::Comment) {
            same_head(&detail, head)?;
            rights::enforce(rights.of(Action::Vote), true)?;
            if !traits.verdicts.contains(&verdict) {
                return Err(Refusal::Absent);
            }
        }
        let sent = side.forge(None, |held, forge| {
            forge.publish(
                &held.who,
                &held.binding,
                at,
                &detail.head,
                &entries,
                verdict,
            )
        });
        // A lost answer can hide a review that arrived. To send it again with one click could
        // publish it twice, so a person has to accept each entry again.
        let sent = sent.map_err(|why| match why {
            Refusal::Unreachable(note) => Refusal::Unreachable(format!("{note} {PERHAPS}")),
            why => why,
        });
        // An error is the refusal of everything, so every entry keeps its text and its reason.
        let rows = match &sent {
            Ok(rows) => rows.clone(),
            Err(why) => vec![Err(why.clone()); entries.len()],
        };
        let arrived = rows.iter().filter(|row| row.is_ok()).count();
        self.change_draft(at, |draft| {
            for (at, entry) in entries.iter().enumerate() {
                let Some(held) = draft.entries.iter_mut().find(|one| one.id == entry.id) else {
                    continue;
                };
                // Somebody changed it while it was on its way. The new text was not sent.
                if (&held.text, &held.at) != (&entry.text, &entry.at) {
                    continue;
                }
                held.state = match rows.get(at) {
                    Some(Ok(())) => DraftState::Published,
                    Some(Err(Refusal::Unreachable(_))) => DraftState::Proposed,
                    Some(Err(why)) => DraftState::Failed(why.to_string()),
                    None => DraftState::Failed("The project provider did not answer it.".into()),
                };
            }
            if sent.is_ok() && draft.verdict == verdict {
                draft.verdict = None;
            }
            let left = draft.verdict.is_some()
                || draft
                    .entries
                    .iter()
                    .any(|one| !matches!(one.state, DraftState::Published | DraftState::Dropped));
            left.then_some(())
        });
        sent?;
        let mut notes = Vec::new();
        if let Some(verdict) = verdict {
            notes.push(Note::ok(format!("Verdict: {}.", verdict.label())));
        }
        if arrived > 0 {
            notes.push(Note::ok(format!("Published {arrived} comments.")));
        }
        if arrived < entries.len() {
            notes.push(Note::failed(format!(
                "{} comments did not arrive. They are still in the draft.",
                entries.len() - arrived
            )));
        }
        if rows
            .iter()
            .any(|row| matches!(row, Err(Refusal::Unreachable(_))))
        {
            notes.push(Note::failed(PERHAPS));
        }
        // The new threads are part of the pull request now. A failed read is asked again later.
        let _ = side.read_pull(at);
        self.done(ask, notes, None, None, Some(at.clone()));
        Ok(())
    }
}
