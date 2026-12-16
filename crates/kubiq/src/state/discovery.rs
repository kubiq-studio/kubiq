//! A project's discovery, as the window holds it: the host's draft, the chat tab the discovery view
//! draws its agent in, and the start dialog's form.
//!
//! **The draft is the host's** (`kubiq_proto::discovery`). The window keeps the last copy it was
//! sent and asks the host for every change. Only a person's Save writes the configuration.

use std::collections::{HashMap, HashSet};

use kubiq_proto::discovery::{Change, Decision, Draft, Progress, Trial};
use kubiq_proto::ids::ProjectId;

use crate::state::dock::ChatId;
use crate::state::settings::Status;

/// The sections the base knows before any draft exists, as `(id, label)`. A draft's own sections
/// are added to these in the start dialog.
pub const SECTIONS: &[(&str, &str)] = &[("tests", "Test suites")];

/// The start dialog.
#[derive(Debug, Clone)]
pub struct StartForm {
    pub project: ProjectId,
    /// The harness id picked. `None` until one is picked.
    pub agent: Option<String>,
    /// `(id, label, ticked)` for each section.
    pub sections: Vec<(String, String, bool)>,
    /// Why the start was refused, shown in the dialog.
    pub error: Option<String>,
}

impl StartForm {
    /// A form with every section ticked, or only `only` when it is given (a stale signal).
    pub fn new(project: ProjectId, draft: Option<&Draft>, only: Option<&str>) -> Self {
        let mut sections: Vec<(String, String, bool)> = SECTIONS
            .iter()
            .map(|(id, label)| (id.to_string(), label.to_string(), true))
            .collect();
        for section in draft.map(|d| d.sections.as_slice()).unwrap_or_default() {
            if !sections.iter().any(|(id, _, _)| *id == section.id) {
                sections.push((section.id.clone(), section.label.clone(), true));
            }
        }
        if let Some(only) = only {
            for (id, _, ticked) in &mut sections {
                *ticked = id == only;
            }
        }
        StartForm {
            project,
            agent: None,
            sections,
            error: None,
        }
    }

    /// The section ids to send: empty when every one is ticked.
    pub fn picked(&self) -> Vec<String> {
        if self.sections.iter().all(|(_, _, ticked)| *ticked) {
            return Vec::new();
        }
        self.sections
            .iter()
            .filter(|(_, _, ticked)| *ticked)
            .map(|(id, _, _)| id.clone())
            .collect()
    }

    /// Why Start is off, or `None` when the form can start.
    pub fn blocked(&self) -> Option<&'static str> {
        if self.agent.is_none() {
            return Some("Choose an agent.");
        }
        if !self.sections.iter().any(|(_, _, ticked)| *ticked) {
            return Some("Choose at least one section.");
        }
        None
    }
}

/// The window's discovery state.
#[derive(Debug, Default)]
pub struct DiscoveryState {
    /// The last draft of each project the host told of. A project with no entry has no draft.
    pub drafts: HashMap<ProjectId, Draft>,
    /// The chat tab the discovery view draws its agent in, per project. Not docked.
    pub chats: HashMap<ProjectId, ChatId>,
    /// The last result to show under the progress line: a save, a refusal.
    pub notice: HashMap<ProjectId, (Status, String)>,
    pub form: Option<StartForm>,
    /// The projects the window asked for their draft, so a panel draw asks only once.
    pub asked: std::cell::RefCell<HashSet<ProjectId>>,
}

/// The progress line's words.
pub fn progress_label(progress: Progress) -> &'static str {
    match progress {
        Progress::Exploring => "The agent explores the project.",
        Progress::Proposing => "The agent proposes items.",
        Progress::Waiting => "The agent waits for your answer.",
        Progress::Done => "The agent is done.",
    }
}

/// An item's state, as a word and its status colour group.
pub fn item_state(decision: Decision, trial: &Trial) -> (&'static str, Status) {
    if decision == Decision::Rejected {
        return ("Rejected", Status::Warning);
    }
    match trial {
        Trial::Proposed => ("Proposed", Status::Pending),
        Trial::Trying => ("Trying", Status::Pending),
        Trial::Tried { .. } => ("Tried", Status::Ok),
        Trial::Failed { .. } => ("Failed", Status::Error),
    }
}

/// An item's change against the saved configuration, as a word.
pub fn change_label(change: Change) -> &'static str {
    match change {
        Change::New => "New",
        Change::Changed => "Changed",
        Change::Unchanged => "Unchanged",
    }
}

/// The key fields of an item's payload, for a reader: each top-level scalar as `key: value`. A
/// map or a list is summarised by its size.
pub fn key_fields(payload: &serde_json::Value) -> Vec<(String, String)> {
    let Some(map) = payload.as_object() else {
        return vec![(String::new(), payload.to_string())];
    };
    map.iter()
        .filter_map(|(key, value)| {
            let text = match value {
                serde_json::Value::Null => return None,
                serde_json::Value::String(s) if s.is_empty() => return None,
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Object(m) if m.is_empty() => return None,
                serde_json::Value::Array(a) if a.is_empty() => return None,
                serde_json::Value::Object(m) => format!("{} entries", m.len()),
                serde_json::Value::Array(a) => format!("{} items", a.len()),
                other => other.to_string(),
            };
            Some((key.clone(), text))
        })
        .collect()
}

/// The fields of a changed item that differ from its saved copy, as `(key, saved, proposed)`.
pub fn diff_fields(
    saved: &serde_json::Value,
    payload: &serde_json::Value,
) -> Vec<(String, String, String)> {
    let (Some(old), Some(new)) = (saved.as_object(), payload.as_object()) else {
        return Vec::new();
    };
    let mut keys: Vec<&String> = old.keys().chain(new.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter_map(|key| {
            let (a, b) = (old.get(key), new.get(key));
            if a == b {
                return None;
            }
            let show = |v: Option<&serde_json::Value>| match v {
                None | Some(serde_json::Value::Null) => "\u{2014}".to_string(),
                Some(serde_json::Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
            };
            Some((key.clone(), show(a), show(b)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_ticked_section_sends_an_empty_list() {
        let mut form = StartForm::new(ProjectId::generate(), None, None);
        assert!(form.picked().is_empty());
        assert_eq!(form.blocked(), Some("Choose an agent."));
        form.agent = Some("claude-code".into());
        assert_eq!(form.blocked(), None);
    }

    #[test]
    fn a_stale_start_ticks_only_its_section() {
        let mut form = StartForm::new(ProjectId::generate(), None, Some("tests"));
        form.sections.push(("other".into(), "Other".into(), false));
        assert_eq!(form.picked(), ["tests"]);
    }

    #[test]
    fn a_diff_names_the_changed_fields() {
        let saved = serde_json::json!({"root": "a", "adapter": "pytest"});
        let new = serde_json::json!({"root": "b", "adapter": "pytest"});
        assert_eq!(
            diff_fields(&saved, &new),
            [("root".to_string(), "a".to_string(), "b".to_string())]
        );
    }
}
