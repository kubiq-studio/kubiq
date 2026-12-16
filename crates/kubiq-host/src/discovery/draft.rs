//! The draft's own operations, with no store and no section behind them: propose, remove, decide,
//! the change against the saved configuration, and what a Save writes.

use kubiq_proto::discovery::{
    Change, Decision, Draft, DraftItem, Note, NoteKind, Origin, Progress, SectionDraft, Trial,
};
use serde_json::Value;

/// An item against its saved payload.
pub fn change_of(payload: &Value, saved: Option<&Value>) -> Change {
    match saved {
        None => Change::New,
        Some(saved) if saved == payload => Change::Unchanged,
        Some(_) => Change::Changed,
    }
}

/// A section's draft, seeded with the saved items (accepted, unchanged) and then the detected ones
/// whose name no saved item has.
pub fn seed(
    id: &str,
    label: &str,
    can_try: bool,
    saved: Vec<(String, Value)>,
    detected: Vec<(String, Value, String)>,
) -> SectionDraft {
    let mut section = SectionDraft {
        id: id.to_string(),
        label: label.to_string(),
        can_try,
        items: Vec::new(),
        notes: Vec::new(),
    };
    for (name, payload) in saved {
        section.items.push(DraftItem {
            name,
            payload: payload.clone(),
            origin: Origin::Saved,
            reason: String::new(),
            decision: Decision::Accepted,
            trial: Trial::Proposed,
            change: Change::Unchanged,
            saved: Some(payload),
        });
    }
    for (name, payload, reason) in detected {
        if section.items.iter().any(|item| item.name == name) {
            continue;
        }
        section.items.push(DraftItem {
            change: Change::New,
            name,
            payload,
            origin: Origin::Detected,
            reason,
            decision: Decision::Accepted,
            trial: Trial::Proposed,
            saved: None,
        });
    }
    section
}

pub fn section_mut<'a>(draft: &'a mut Draft, id: &str) -> Result<&'a mut SectionDraft, String> {
    draft
        .sections
        .iter_mut()
        .find(|section| section.id == id)
        .ok_or_else(|| format!("This discovery has no section `{id}`."))
}

pub fn item_mut<'a>(
    draft: &'a mut Draft,
    section: &str,
    name: &str,
) -> Result<&'a mut DraftItem, String> {
    section_mut(draft, section)?
        .items
        .iter_mut()
        .find(|item| item.name == name)
        .ok_or_else(|| format!("Section `{section}` has no item `{name}`."))
}

/// Add an item, or replace the one of the same name. `payload` is already valid. A replaced item
/// keeps the person's decision and its saved payload, and is not tried any more.
pub fn propose(
    draft: &mut Draft,
    section: &str,
    name: &str,
    payload: Value,
    origin: Origin,
    reason: String,
) -> Result<(), String> {
    let target = section_mut(draft, section)?;
    match target.items.iter_mut().find(|item| item.name == name) {
        Some(item) => {
            item.change = change_of(&payload, item.saved.as_ref());
            item.payload = payload;
            item.origin = origin;
            item.reason = reason;
            item.trial = Trial::Proposed;
        }
        None => target.items.push(DraftItem {
            name: name.to_string(),
            change: Change::New,
            payload,
            origin,
            reason,
            decision: Decision::Accepted,
            trial: Trial::Proposed,
            saved: None,
        }),
    }
    if origin == Origin::Agent {
        draft.progress = Progress::Proposing;
    }
    Ok(())
}

/// Withdraw an item the agent proposed. A saved item stays: only a person rejects it.
pub fn remove(draft: &mut Draft, section: &str, name: &str) -> Result<(), String> {
    let target = section_mut(draft, section)?;
    let at = target
        .items
        .iter()
        .position(|item| item.name == name)
        .ok_or_else(|| format!("Section `{section}` has no item `{name}`."))?;
    if target.items[at].saved.is_some() {
        return Err(format!(
            "`{name}` is in the saved configuration. Only the person can reject it: say why in a note."
        ));
    }
    target.items.remove(at);
    Ok(())
}

/// A person's edit: a new name and a valid payload. A renamed item is compared as a new one.
pub fn edit(
    draft: &mut Draft,
    section: &str,
    name: &str,
    new_name: &str,
    payload: Value,
) -> Result<(), String> {
    if new_name != name
        && section_mut(draft, section)?
            .items
            .iter()
            .any(|item| item.name == new_name)
    {
        return Err(format!(
            "Section `{section}` already has an item `{new_name}`."
        ));
    }
    let item = item_mut(draft, section, name)?;
    if new_name != name {
        item.name = new_name.to_string();
        item.saved = None;
    }
    item.change = change_of(&payload, item.saved.as_ref());
    item.payload = payload;
    item.origin = Origin::Person;
    item.trial = Trial::Proposed;
    Ok(())
}

pub fn note(draft: &mut Draft, section: &str, kind: NoteKind, text: String) -> Result<(), String> {
    section_mut(draft, section)?.notes.push(Note { kind, text });
    if kind == NoteKind::Question {
        draft.progress = Progress::Waiting;
    }
    Ok(())
}

/// The accepted items of a section, as a Save writes them.
pub fn accepted(section: &SectionDraft) -> Vec<(String, Value)> {
    section
        .items
        .iter()
        .filter(|item| item.decision == Decision::Accepted)
        .map(|item| (item.name.clone(), item.payload.clone()))
        .collect()
}

/// Compare a section again with what is now saved: after a Save, or when the saved configuration
/// changed under the draft.
pub fn rebase(section: &mut SectionDraft, saved: &[(String, Value)]) {
    for item in &mut section.items {
        item.saved = saved
            .iter()
            .find(|(name, _)| *name == item.name)
            .map(|(_, payload)| payload.clone());
        item.change = change_of(&item.payload, item.saved.as_ref());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn draft() -> Draft {
        Draft {
            agent: None,
            prompt: String::new(),
            sections: vec![seed(
                "tests",
                "Test suites",
                true,
                vec![("unit".into(), json!({"adapter": "cargo"}))],
                vec![
                    (
                        "unit".into(),
                        json!({"adapter": "nextest"}),
                        "Cargo.toml".into(),
                    ),
                    (
                        "web".into(),
                        json!({"adapter": "vitest"}),
                        "vitest.config.ts".into(),
                    ),
                ],
            )],
            progress: Progress::Exploring,
            summary: None,
            started_ms: 0,
        }
    }

    fn item<'a>(draft: &'a Draft, name: &str) -> &'a DraftItem {
        draft.sections[0]
            .items
            .iter()
            .find(|it| it.name == name)
            .unwrap()
    }

    #[test]
    fn seed_keeps_saved_and_adds_new_detections() {
        let draft = draft();
        assert_eq!(draft.sections[0].items.len(), 2);
        assert_eq!(item(&draft, "unit").origin, Origin::Saved);
        assert_eq!(item(&draft, "unit").change, Change::Unchanged);
        assert_eq!(item(&draft, "web").origin, Origin::Detected);
        assert_eq!(item(&draft, "web").change, Change::New);
        assert_eq!(item(&draft, "web").decision, Decision::Accepted);
    }

    #[test]
    fn propose_adds_then_replaces() {
        let mut draft = draft();
        propose(
            &mut draft,
            "tests",
            "e2e",
            json!({"adapter": "jest"}),
            Origin::Agent,
            "a".into(),
        )
        .unwrap();
        assert_eq!(item(&draft, "e2e").change, Change::New);
        assert_eq!(draft.progress, Progress::Proposing);
        item_mut(&mut draft, "tests", "e2e").unwrap().decision = Decision::Rejected;
        item_mut(&mut draft, "tests", "e2e").unwrap().trial = Trial::Tried {
            result: "3 tests".into(),
        };
        propose(
            &mut draft,
            "tests",
            "e2e",
            json!({"adapter": "vitest"}),
            Origin::Agent,
            "b".into(),
        )
        .unwrap();
        let e2e = item(&draft, "e2e");
        assert_eq!(e2e.payload, json!({"adapter": "vitest"}));
        assert_eq!(e2e.decision, Decision::Rejected);
        assert_eq!(e2e.trial, Trial::Proposed);
        assert_eq!(draft.sections[0].items.len(), 3);
        assert!(
            propose(
                &mut draft,
                "tools",
                "x",
                json!({}),
                Origin::Agent,
                String::new()
            )
            .is_err()
        );
    }

    #[test]
    fn change_follows_the_saved_payload() {
        let mut draft = draft();
        propose(
            &mut draft,
            "tests",
            "unit",
            json!({"adapter": "nextest"}),
            Origin::Agent,
            String::new(),
        )
        .unwrap();
        let unit = item(&draft, "unit");
        assert_eq!(unit.change, Change::Changed);
        assert_eq!(unit.saved, Some(json!({"adapter": "cargo"})));
        propose(
            &mut draft,
            "tests",
            "unit",
            json!({"adapter": "cargo"}),
            Origin::Agent,
            String::new(),
        )
        .unwrap();
        assert_eq!(item(&draft, "unit").change, Change::Unchanged);
        edit(
            &mut draft,
            "tests",
            "unit",
            "rust",
            json!({"adapter": "cargo"}),
        )
        .unwrap();
        assert_eq!(item(&draft, "rust").change, Change::New);
        assert!(edit(&mut draft, "tests", "rust", "web", json!({})).is_err());
    }

    #[test]
    fn remove_withdraws_only_unsaved_items() {
        let mut draft = draft();
        assert!(remove(&mut draft, "tests", "unit").is_err());
        remove(&mut draft, "tests", "web").unwrap();
        assert_eq!(draft.sections[0].items.len(), 1);
        assert!(remove(&mut draft, "tests", "web").is_err());
    }

    #[test]
    fn save_writes_only_accepted_items_and_rebase_compares_again() {
        let mut draft = draft();
        item_mut(&mut draft, "tests", "unit").unwrap().decision = Decision::Rejected;
        let written = accepted(&draft.sections[0]);
        assert_eq!(
            written,
            vec![("web".to_string(), json!({"adapter": "vitest"}))]
        );
        rebase(&mut draft.sections[0], &written);
        assert_eq!(item(&draft, "web").change, Change::Unchanged);
        assert_eq!(item(&draft, "unit").change, Change::New);
        assert_eq!(item(&draft, "unit").saved, None);
    }

    #[test]
    fn a_question_waits_for_the_person() {
        let mut draft = draft();
        note(&mut draft, "tests", NoteKind::Finding, "two builds".into()).unwrap();
        assert_eq!(draft.progress, Progress::Exploring);
        note(&mut draft, "tests", NoteKind::Question, "which one?".into()).unwrap();
        assert_eq!(draft.progress, Progress::Waiting);
        assert_eq!(draft.sections[0].notes.len(), 2);
    }
}
