//! Pull requests: the lists, one in full, a write to it, and its head in a workspace.

use kubiq_proto::connectors::Connection;
use kubiq_proto::ids::{BindingId, ProjectId, TaskSrcQueryId};
use kubiq_proto::providers::{
    Action, CheckState, Note, ProvidersEvent, PullDetail, PullRef, PullState, PullWrite, Refusal,
};
use kubiq_proto::workspace::{BranchSpec, NewWorkspace};

use super::local::{self, plain};
use super::{Call, Side, spawn};
use crate::mcp::WorkspaceAsk;
use crate::repos::lend::Lent;
use crate::tasksrc::rights;

/// A repository of a provider, as a remote of this project.
pub struct Remote {
    pub name: String,
    pub url: String,
    pub repo: String,
}

impl Call {
    /// One thread for each provider, so a slow one holds nobody else.
    pub fn pulls(&self, ask: TaskSrcQueryId, wanted: &[BindingId]) {
        self.turn.wait();
        let bindings = self.file().bindings;
        for id in wanted {
            if !bindings.iter().any(|held| held.id == *id && held.forges()) {
                self.refuse(ask, Some(*id), Refusal::Absent);
            }
        }
        for binding in bindings
            .into_iter()
            .filter(|held| held.forges() && (wanted.is_empty() || wanted.contains(&held.id)))
        {
            let call = self.clone();
            spawn("providers-pulls", move || {
                let read = call.side(&binding).and_then(|side| side.read_pulls());
                match read {
                    Ok(pulls) => call.tell(ProvidersEvent::Pulls {
                        ask,
                        provider: binding.id,
                        rows: pulls.rows,
                    }),
                    Err(why) => call.refuse(ask, Some(binding.id), why),
                }
            });
        }
    }

    pub fn pull(&self, ask: TaskSrcQueryId, at: &PullRef) -> Result<(), Refusal> {
        let side = self.side_of(at.provider)?;
        let detail = side.read_pull(at)?;
        self.tell_pull(ask, &side, detail);
        self.recheck_draft(at);
        Ok(())
    }

    fn tell_pull(&self, ask: TaskSrcQueryId, side: &Side, detail: PullDetail) {
        self.tell(ProvidersEvent::Pull {
            ask,
            provider: side.binding.id,
            rights: rights::of_pull(&side.provider.traits(), &side.denied(), &detail),
            detail: Box::new(detail),
        });
    }

    pub fn pull_write(
        &self,
        ask: TaskSrcQueryId,
        at: &PullRef,
        write: &PullWrite,
        head: &str,
        confirmed: bool,
    ) -> Result<(), Refusal> {
        let _busy = self.busy(busy_name(at));
        let side = self.side_of(at.provider)?;
        let action = write.action();
        // These are for the commits that the user looked at, and not for the ones that came since.
        let bound = matches!(
            write,
            PullWrite::Vote(_) | PullWrite::Merge { .. } | PullWrite::AutoMerge { on: true, .. }
        );
        let seen = if bound {
            let now = side.read_pull(at)?;
            same_head(&now, head)?;
            now
        } else {
            side.seen_pull(at)?
        };
        let rights = rights::of_pull(&side.provider.traits(), &side.denied(), &seen);
        rights::enforce(rights.of(action), confirmed)?;
        possible(&side, &seen, write)?;
        // A refusal of these three is about this pull request: its votes, its policies or its
        // branch. It says nothing about the next one.
        let learns =
            (!matches!(action, Action::Merge | Action::AutoMerge | Action::Vote)).then_some(action);
        side.forge(learns, |held, forge| {
            forge.write(&held.who, &held.binding, at, head, write)
        })?;
        // The change is made. A read that fails after it is not a failure of the change.
        let after = side.read_pull(at).unwrap_or_else(|why| {
            let mut held = seen;
            if matches!(write, PullWrite::Merge { .. }) {
                held.row.state = PullState::Merged;
            }
            held.missing
                .push(format!("The change is made. It was not read again: {why}"));
            held
        });
        if after.row.state != PullState::Open {
            self.shared.memory.lock().pulls.remove(&at.provider);
        }
        self.tell_pull(ask, &side, after);
        Ok(())
    }

    // ── a pull request in a workspace ────────────────────────────────

    /// The connection of a provider, for a git call.
    fn connection(&self, side: &Side) -> Option<Connection> {
        self.shared
            .settings
            .host()
            .connections
            .iter()
            .find(|held| held.id == side.binding.connection)
            .cloned()
    }

    /// What a git call to `url` signs in with: the token of the connection when the address is on
    /// its own host, else the user's own keys.
    pub fn lend(&self, side: &Side, url: &str) -> Lent {
        match self.connection(side) {
            Some(held) => Lent::to(&self.shared.settings, &self.shared.connections, &held, url),
            None => Lent::Own,
        }
    }

    /// The remote of this project that is a repository of this provider. Empty `repo` is any.
    pub fn remote_of(&self, side: &Side, repo: &str) -> Option<Remote> {
        let forge = side.provider.forge()?;
        let mut remotes = self.remotes();
        remotes.sort_by_key(|(name, _)| name != "origin");
        remotes.into_iter().find_map(|(name, url)| {
            let found = forge.repo_of(&side.who, &side.binding, &url)?;
            (repo.is_empty() || found == repo).then_some(Remote {
                name,
                url,
                repo: found,
            })
        })
    }

    /// Fetch the head of a pull request and open it in a workspace. A second time finds the same
    /// workspace.
    pub fn check_out(&self, ask: TaskSrcQueryId, at: &PullRef) -> Result<(), Refusal> {
        let _busy = self.busy(busy_name(at));
        let side = self.side_of(at.provider)?;
        let detail = side.read_pull(at)?;
        let remote = self.remote_of(&side, &at.repo).ok_or_else(|| {
            Refusal::Other(format!(
                "This project is not a checkout of {}.",
                detail.row.repo_name
            ))
        })?;
        let main = self.main();
        let head_ref = side.provider.forge().ok_or(Refusal::Absent)?.head_ref(at);
        let fetched = format!("refs/kubiq/pull/{}", at.number);
        local::fetch(
            &main,
            &remote.name,
            &head_ref,
            &fetched,
            &self.lend(&side, &remote.url),
        )
        .map_err(|error| Refusal::Other(format!("The branch was not fetched: {error}")))?;
        let head = local::tip(&main, &fetched)
            .ok_or_else(|| Refusal::Other("The fetched branch has no commit.".into()))?;
        // The branch keeps its own name when nothing else of the user's has that name. The name of
        // a branch of a fork says nothing here.
        let source = plain(&detail.row.source).to_string();
        let own =
            !local::is_fork(&source) && local::place_branch(&main, &source, &head, false).is_ok();
        let branch = match own {
            true => source,
            false => {
                let own = format!("pull/{}", at.number);
                local::place_branch(&main, &own, &head, true).map_err(Refusal::Other)?;
                own
            }
        };
        let (workspace, made) = self.workspace_on(&branch, None).map_err(Refusal::Other)?;
        let note = if made {
            format!("Opened {branch} in a workspace.")
        } else {
            format!("{branch} is open in a workspace already.")
        };
        self.done(
            ask,
            vec![Note::ok(note)],
            Some(workspace),
            None,
            Some(at.clone()),
        );
        Ok(())
    }

    /// The workspace that has a local branch, or a new one on it.
    pub fn workspace_on(
        &self,
        branch: &str,
        item: Option<kubiq_proto::providers::ItemRef>,
    ) -> Result<(ProjectId, bool), String> {
        if let Some(held) = self.local(&[]).holder(branch) {
            return Ok((held, false));
        }
        let record = self.ask_workspaces(|answer| WorkspaceAsk::Create {
            project: self.project,
            spec: NewWorkspace {
                branch: BranchSpec::Existing {
                    name: branch.to_string(),
                },
                binding: None,
                item,
            },
            answer,
        })?;
        Ok((record.id, true))
    }
}

/// Refuse what is for the commit `head` when the pull request has another one now.
pub fn same_head(detail: &PullDetail, head: &str) -> Result<(), Refusal> {
    if head.is_empty() || detail.head != head {
        return Err(Refusal::Conflict(
            "The pull request has other commits than the ones you looked at. Read it again first."
                .into(),
        ));
    }
    Ok(())
}

pub fn busy_name(at: &PullRef) -> String {
    format!("pull {} {} {}", at.provider, at.repo, at.number)
}

/// What one write needs of the pull request itself.
fn possible(side: &Side, detail: &PullDetail, write: &PullWrite) -> Result<(), Refusal> {
    let missing = |what: &str| Refusal::Missing(format!("The {what} is not there any more."));
    match write {
        PullWrite::Reply { thread, .. } => detail
            .threads
            .iter()
            .any(|one| one.id == *thread)
            .then_some(())
            .ok_or_else(|| missing("thread")),
        PullWrite::Resolve { thread, .. } => {
            let held = detail
                .threads
                .iter()
                .find(|one| one.id == *thread)
                .ok_or_else(|| missing("thread"))?;
            held.resolvable.then_some(()).ok_or(Refusal::Absent)
        }
        PullWrite::Vote(verdict) => side
            .provider
            .traits()
            .verdicts
            .contains(verdict)
            .then_some(())
            .ok_or(Refusal::Absent),
        PullWrite::Merge { strategy } | PullWrite::AutoMerge { strategy, on: true } => detail
            .strategies
            .contains(strategy)
            .then_some(())
            .ok_or_else(|| Refusal::Denied(format!("{} is not allowed here.", strategy.label()))),
        PullWrite::AutoMerge { .. } => Ok(()),
        PullWrite::Rerun { check } => {
            let held = detail
                .checks
                .iter()
                .find(|one| one.id == *check)
                .ok_or_else(|| missing("check"))?;
            (held.rerun && held.state != CheckState::Running)
                .then_some(())
                .ok_or_else(|| Refusal::Denied("This check cannot run again now.".into()))
        }
    }
}

impl Side<'_> {
    /// One pull request with everything, read now.
    pub fn read_pull(&self, at: &PullRef) -> Result<PullDetail, Refusal> {
        let detail = self.forge(None, |held, forge| forge.pull(&held.who, &held.binding, at))?;
        self.call
            .shared
            .memory
            .lock()
            .keep_detail(at.clone(), &detail);
        Ok(detail)
    }

    fn seen_pull(&self, at: &PullRef) -> Result<PullDetail, Refusal> {
        let held = self.call.shared.memory.lock().details.get(at).cloned();
        match held {
            Some(detail) => Ok(detail),
            None => self.read_pull(at),
        }
    }
}
