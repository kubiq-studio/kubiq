//! The runbook family on the window's side: sending a request about a `*.runbook.md`, applying what
//! the host says about one, and the run gate's human half — every Run here is a person's click
//! (or key) on the command they were shown.

use std::collections::BTreeMap;

use gpui::{AppContext as _, Context, Entity, Window};
use gpui_component::input::{EditorState, InputState};
use kubiq_proto::messages::{Message, Secret};
use kubiq_proto::runbook::{Approval, OutputQuery, RunOptions, RunbookEvent, RunbookRequest};
use kubiq_runbook::edit;
use kubiq_runbook::model::Front;

use super::AppState;
use crate::state::editor::ViewerKind;
use crate::state::runbook::{
    Confirm, ConnRow, EnvRow, Key, SecretRow, SettingsForm, runbooks, secret_field,
    settings_problem,
};

impl AppState {
    /// Whether the drone serving this runbook's project is too old to run runbooks (it does not
    /// advertise `CAP_RUNBOOK`): the viewer says so instead of waiting for an answer.
    pub fn runbook_unsupported(&self, key: &Key) -> bool {
        self.bus
            .serving_drone_lacks(key.0, kubiq_proto::carrier::CAP_RUNBOOK)
    }

    /// Ask the host something about a runbook.
    pub fn runbook_send(&self, key: &Key, request: RunbookRequest) {
        self.bus.send(Message::Runbook {
            project_id: key.0,
            rel: key.1.clone(),
            request,
        });
    }

    /// Run `cells` as the human approved them, at the hashes the snapshot showed. A step that
    /// waits on its prerequisites, or a cell with `confirm=`, asks first: the confirmation bar
    /// sends the run with the flags it names. `request` is the agent request this answers.
    pub fn runbook_run(
        &mut self,
        key: &Key,
        cells: &[String],
        request: Option<u64>,
        confirm_text: &dyn Fn(&str) -> Option<String>,
        cx: &mut Context<Self>,
    ) {
        let defaults = self.cells_settings().runbook.clone();
        // The approval binds the host's command, which is the saved file's: a tab that holds
        // something else (unsaved edits, an open editor, a reload the host has not answered yet)
        // runs nothing. One check here covers every button and key.
        let rev = runbooks(cx)
            .tabs
            .get(key)
            .and_then(|t| t.snapshot.as_ref())
            .map(|s| s.rev.clone());
        let edit_open = runbooks(cx).tabs.get(key).is_some_and(|t| t.edit.is_some());
        let stale = self.projects.get(&key.0).is_some_and(|p| {
            p.editor.open.iter().filter(|f| f.path == key.1).any(|f| {
                f.dirty()
                    || f.buffer().is_some_and(|b| {
                        let text = b.read(cx).value().to_string();
                        rev.as_deref()
                            != Some(kubiq_runbook::params::short_hash(text.as_bytes()).as_str())
                    })
            })
        });
        let Some(tab) = runbooks(cx).tabs.get_mut(key) else {
            return;
        };
        if stale || edit_open {
            tab.notice = Some((
                if edit_open {
                    "Run refused: an editor is open. Save or cancel it, then save the tab".into()
                } else {
                    "Run refused: unsaved changes. Save the tab first".into()
                },
                true,
            ));
            cx.notify();
            return;
        }
        let Some(snap) = tab.snapshot.as_ref() else {
            return;
        };
        let approvals: Vec<Approval> = cells
            .iter()
            .filter_map(|c| {
                snap.commands.get(c).map(|cmd| Approval {
                    cell: c.clone(),
                    hash: cmd.hash.clone(),
                })
            })
            .collect();
        let mut reasons = Vec::new();
        let mut skip_prereqs = false;
        for c in cells {
            if let Some(step) = snap.states.step(c)
                && !step.waits_on.is_empty()
            {
                skip_prereqs = true;
                reasons.push(format!(
                    "#{c} waits on {} — run it without its prerequisites?",
                    step.waits_on
                        .iter()
                        .map(|w| format!("#{w}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            if let Some(text) = confirm_text(c) {
                reasons.push(format!("#{c}: {text}"));
            }
        }
        let options = RunOptions {
            request,
            default_timeout_secs: defaults.timeout_secs,
            log_cap_mib: defaults.log_cap_mib,
            ..RunOptions::default()
        };
        if reasons.is_empty() {
            self.runbook_send(key, RunbookRequest::Run { approvals, options });
        } else {
            tab.confirm = Some(Confirm {
                approvals,
                options: RunOptions {
                    skip_prereqs,
                    confirmed: true,
                    ..options
                },
                message: reasons.join("\n"),
            });
        }
        cx.notify();
    }

    /// Delete a cell's recorded runs: `attempt`, or every run of the cell (`None`). The host
    /// removes them with their logs and rewrites the `output` blocks; it refuses while the cell
    /// runs, and says why with `Refused`.
    pub fn runbook_delete_runs(
        &mut self,
        key: &Key,
        cell: &str,
        attempt: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        self.runbook_send(
            key,
            RunbookRequest::DeleteRuns {
                cell: cell.to_string(),
                attempt,
            },
        );
        cx.notify();
    }

    /// Rename a cell, its references and its evidence. The host rewrites the saved file, so a tab
    /// with unsaved changes or an open editor refuses with a note: save it first.
    pub fn runbook_rename_cell(&mut self, key: &Key, from: &str, to: &str, cx: &mut Context<Self>) {
        let edit_open = runbooks(cx).tabs.get(key).is_some_and(|t| t.edit.is_some());
        let dirty = self
            .projects
            .get(&key.0)
            .is_some_and(|p| p.editor.open.iter().any(|f| f.path == key.1 && f.dirty()));
        if dirty || edit_open {
            if let Some(tab) = runbooks(cx).tabs.get_mut(key) {
                tab.notice = Some((
                    "Rename refused: unsaved changes. Save the tab first".into(),
                    true,
                ));
            }
            cx.notify();
            return;
        }
        self.runbook_send(
            key,
            RunbookRequest::RenameCell {
                from: from.to_string(),
                to: to.to_string(),
            },
        );
        cx.notify();
    }

    /// Open an attempt's retained log in the zoom dialog: the host answers `Output`.
    pub fn runbook_full_output(&self, key: &Key, cell: &str, attempt: u64) {
        self.runbook_send(
            key,
            RunbookRequest::ReadOutput {
                cell: cell.to_string(),
                attempt,
                query: OutputQuery::All,
            },
        );
    }

    /// Open an earlier run's excerpt in its run box: mark it pending in `Tab::excerpts` and ask the
    /// host. The answer (`Output` with `query: Excerpt`) fills the mark, an error clears it. A
    /// drone too old for the query (no `CAP_RUNBOOK_EXCERPT`) is not asked: the box keeps its
    /// summary and a note says why.
    pub fn runbook_open_excerpt(
        &mut self,
        key: &Key,
        cell: &str,
        attempt: u64,
        cx: &mut Context<Self>,
    ) {
        let old = self
            .bus
            .serving_drone_lacks(key.0, kubiq_proto::carrier::CAP_RUNBOOK_EXCERPT);
        if let Some(tab) = runbooks(cx).tabs.get_mut(key) {
            if old {
                tab.excerpts.remove(&(cell.to_string(), attempt));
                tab.notice = Some((
                    "This drone is too old to show an earlier run here: open the full output"
                        .into(),
                    true,
                ));
            } else {
                tab.excerpts.insert((cell.to_string(), attempt), None);
            }
        }
        if !old {
            self.runbook_read_excerpt(key, cell, attempt);
        }
        cx.notify();
    }

    /// Ask for an attempt's recorded excerpt, raw (an earlier run, whose block in the file is one
    /// line). The host answers `Output` with it; `excerpt::lines` numbers it. Prefer
    /// [`AppState::runbook_open_excerpt`], which also keeps the run box's pending mark.
    pub fn runbook_read_excerpt(&self, key: &Key, cell: &str, attempt: u64) {
        self.runbook_send(
            key,
            RunbookRequest::ReadOutput {
                cell: cell.to_string(),
                attempt,
                query: OutputQuery::Excerpt,
            },
        );
    }

    /// Send the bound agent its news as it happens (`on`), or queue it. The next snapshot says
    /// `auto_notify` and `pending_notify`.
    pub fn runbook_set_auto_notify(&mut self, key: &Key, on: bool, cx: &mut Context<Self>) {
        self.runbook_send(key, RunbookRequest::AutoNotify { on });
        cx.notify();
    }

    /// Send the queued news to the bound agent now, in one message. The host refuses, with a
    /// note, when no agent is bound or nothing is queued.
    pub fn runbook_notify_agent(&mut self, key: &Key, cx: &mut Context<Self>) {
        self.runbook_send(key, RunbookRequest::NotifyAgent);
        cx.notify();
    }

    /// Open the settings dialog with the buffer's `env:`, `secrets:` and `connections:`, and ask
    /// the host what it keeps for them (`Settings`). Secret value fields start empty.
    pub fn runbook_open_settings(
        &mut self,
        key: &Key,
        front: &Front,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let field = |text: &str, hint: &str, window: &mut Window, cx: &mut Context<Self>| {
            let (text, hint) = (text.to_string(), hint.to_string());
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .default_value(text)
            })
        };
        let filed = runbooks(cx)
            .tabs
            .get(key)
            .and_then(|t| t.filed.clone())
            .unwrap_or_default();
        let env = front
            .env
            .iter()
            .map(|(k, v)| EnvRow {
                key: field(k, "NAME", window, cx),
                value: field(v, "value", window, cx),
            })
            .collect();
        let secrets = front
            .secrets
            .iter()
            .map(|name| SecretRow {
                name: field(name, "NAME", window, cx),
                value: secret_field(window, cx),
                forget: false,
            })
            .collect();
        let connections = front
            .connections
            .iter()
            .map(|name| ConnRow {
                name: field(name, "name", window, cx),
                profile: filed.connections.get(name).copied(),
                touched: false,
            })
            .collect();
        let search = field("", "Filter", window, cx);
        if let Some(tab) = runbooks(cx).tabs.get_mut(key) {
            tab.settings = Some(SettingsForm {
                env,
                secrets,
                connections,
                open: None,
                search,
                error: None,
            });
        }
        self.runbook_send(key, RunbookRequest::ReadSettings);
        cx.notify();
    }

    /// Save the settings dialog. The names and the environment go into the buffer's frontmatter
    /// (they apply when the tab is saved). A typed secret value, a forgotten one and each changed
    /// connection binding go to the host at once. Nothing is written when a name is not valid.
    pub fn runbook_save_settings(
        &mut self,
        key: &Key,
        buffer: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = runbooks(cx).tabs.get(key) else {
            return;
        };
        let Some(form) = tab.settings.as_ref() else {
            return;
        };
        let filed = tab.filed.clone().unwrap_or_default();
        let (env_rows, secret_rows, conn_rows) = (
            form.env.clone(),
            form.secrets.clone(),
            form.connections.clone(),
        );
        let read = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let mut env = BTreeMap::new();
        let mut env_names = Vec::new();
        for row in &env_rows {
            let name = read(&row.key);
            if !name.is_empty() {
                env_names.push(name.clone());
                env.insert(name, row.value.read(cx).value().to_string());
            }
        }
        let mut secrets = Vec::new();
        let mut secret_values = Vec::new();
        for row in &secret_rows {
            let name = read(&row.name);
            if name.is_empty() {
                continue;
            }
            let value = row.value.read(cx).value().to_string();
            if !value.is_empty() {
                secret_values.push((name.clone(), Some(Secret::new(value))));
            } else if row.forget {
                secret_values.push((name.clone(), None));
            }
            secrets.push(name);
        }
        let mut connections = Vec::new();
        let mut bindings = Vec::new();
        for row in &conn_rows {
            let name = read(&row.name);
            if name.is_empty() {
                continue;
            }
            if filed.connections.get(&name).copied() != row.profile {
                bindings.push((name.clone(), row.profile));
            }
            connections.push(name);
        }
        if let Some(problem) = settings_problem(&env_names, &secrets, &connections) {
            if let Some(form) = runbooks(cx)
                .tabs
                .get_mut(key)
                .and_then(|t| t.settings.as_mut())
            {
                form.error = Some(problem);
            }
            cx.notify();
            return;
        }
        // A name taken out of the list takes what the host keeps for it.
        for name in &filed.secrets {
            if !secrets.contains(name) {
                secret_values.push((name.clone(), None));
            }
        }
        for name in filed.connections.keys() {
            if !connections.contains(name) {
                bindings.push((name.clone(), None));
            }
        }
        let text = buffer.read(cx).value().to_string();
        let new = edit::set_front_settings(&text, &env, &secrets, &connections);
        if new != text {
            buffer.update(cx, |s, cx| s.replace_all(new, window, cx));
        }
        for (name, value) in secret_values {
            self.runbook_send(key, RunbookRequest::SetSecret { name, value });
        }
        for (name, profile) in bindings {
            self.runbook_send(key, RunbookRequest::SetConnection { name, profile });
        }
        if let Some(tab) = runbooks(cx).tabs.get_mut(key) {
            tab.settings = None;
        }
        cx.notify();
    }

    /// The window was told something about a runbook. Answers with the message when it is not
    /// this family's.
    pub(super) fn receive_runbook(
        &mut self,
        message: Message,
        cx: &mut Context<Self>,
    ) -> Option<Message> {
        let Message::RunbookEvent {
            project_id,
            rel,
            event,
        } = message
        else {
            return Some(message);
        };
        let key = (project_id, rel);
        let mut open = None;
        let mut zoom = None;
        let mut refiled = false;
        {
            let tab = runbooks(cx).tabs.get_mut(&key)?;
            match *event {
                RunbookEvent::State { snapshot, bound } => {
                    // A tail whose attempt is no longer running is done; the excerpt replaces it.
                    let running: Vec<u64> = snapshot
                        .attempts
                        .iter()
                        .filter(|a| a.status == "running")
                        .map(|a| a.attempt)
                        .collect();
                    tab.tails.retain(|_, ring| running.contains(&ring.attempt));
                    tab.snapshot = Some(std::rc::Rc::new(snapshot));
                    tab.bound = bound;
                }
                RunbookEvent::Tail(tail) => {
                    tab.tails.entry(tail.cell.clone()).or_default().push(tail);
                }
                RunbookEvent::Finished { cell, label, .. } => {
                    let text = format!("#{cell} finished: {label}");
                    tab.notice_cell = Some((text.clone(), cell));
                    tab.notice = Some((text, false));
                }
                RunbookEvent::Ran(report) => {
                    if !report.refused.is_empty() {
                        let text = report
                            .refused
                            .iter()
                            .map(|(_, why)| why.clone())
                            .collect::<Vec<_>>()
                            .join("\n");
                        // One refused cell: the banner links to it.
                        if let [(cell, _)] = report.refused.as_slice() {
                            tab.notice_cell = Some((text.clone(), cell.clone()));
                        }
                        tab.notice = Some((text, true));
                    }
                }
                RunbookEvent::Output {
                    cell,
                    attempt,
                    slice,
                    error,
                    query,
                } => match (slice, error) {
                    // An excerpt goes into the run box that asked for it, never the zoom. A
                    // failed one clears the box's pending mark: it shows its summary again and
                    // a click asks once more. Only an excerpt answer touches that cache.
                    (Some(slice), _) if query == Some(OutputQuery::Excerpt) => {
                        tab.excerpts.insert((cell, attempt), Some(slice.text));
                    }
                    (_, error) if query == Some(OutputQuery::Excerpt) => {
                        if matches!(tab.excerpts.get(&(cell.clone(), attempt)), Some(None)) {
                            tab.excerpts.remove(&(cell, attempt));
                        }
                        if let Some(error) = error {
                            tab.notice = Some((error, true));
                        }
                    }
                    (Some(slice), _) => {
                        let mut facts = format!(
                            "#{cell} · attempt {attempt} · {} lines · {} bytes",
                            slice.total_lines, slice.total_bytes
                        );
                        if slice.truncated {
                            facts.push_str(" · the log was capped");
                        }
                        if slice.capped {
                            facts.push_str(" · showing the first 2 MB");
                        }
                        // The zoom's editor numbers the lines: the log's own `n | ` goes.
                        let text = kubiq_runbook::excerpt::unnumbered(&slice.text);
                        zoom = Some((format!("#{cell} — output"), facts, text));
                    }
                    (None, Some(error)) => tab.notice = Some((error, true)),
                    _ => {}
                },
                RunbookEvent::ActionDone {
                    action,
                    outcome,
                    error,
                } => match (outcome, error) {
                    (Some(outcome), _) => {
                        tab.notice = Some((outcome.message.clone(), false));
                        if let Some(report) = outcome.report {
                            tab.report = Some((action, report));
                        }
                        open = outcome.open;
                        tab.form = None;
                        tab.form_inputs.clear();
                    }
                    (None, Some(error)) => tab.notice = Some((error, true)),
                    _ => {}
                },
                RunbookEvent::Settings(settings) => {
                    tab.filed = Some(settings);
                    refiled = true;
                }
                RunbookEvent::Refused { reason } => {
                    // A refused request may be an excerpt read: no box waits on it for ever.
                    tab.excerpts.retain(|_, text| text.is_some());
                    tab.notice = Some((reason, true));
                }
            }
        }
        if refiled {
            take_bindings(&key, cx);
        }
        if let Some((title, facts, text)) = zoom {
            crate::ui::cells::zoom::open_text(cx, title, facts, text, None);
        }
        if let Some(rel) = open {
            self.open_file_with(
                rel,
                ViewerKind::Contributed(crate::ext::ids::RUNBOOK_VIEWER),
                cx,
            );
        }
        cx.notify();
        None
    }
}

/// The host's bindings into the open settings dialog, for the rows the person did not change.
fn take_bindings(key: &Key, cx: &mut Context<AppState>) {
    let Some(tab) = runbooks(cx).tabs.get(key) else {
        return;
    };
    let (Some(form), Some(filed)) = (tab.settings.as_ref(), tab.filed.clone()) else {
        return;
    };
    let rows: Vec<(usize, Entity<InputState>)> = form
        .connections
        .iter()
        .enumerate()
        .filter(|(_, r)| !r.touched)
        .map(|(n, r)| (n, r.name.clone()))
        .collect();
    let picks: Vec<(usize, Option<kubiq_proto::ids::SshProfileId>)> = rows
        .into_iter()
        .map(|(n, name)| {
            let name = name.read(cx).value().trim().to_string();
            (n, filed.connections.get(&name).copied())
        })
        .collect();
    if let Some(form) = runbooks(cx)
        .tabs
        .get_mut(key)
        .and_then(|t| t.settings.as_mut())
    {
        for (n, profile) in picks {
            if let Some(row) = form.connections.get_mut(n) {
                row.profile = profile;
            }
        }
    }
}
