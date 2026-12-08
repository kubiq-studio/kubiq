//! The runbook family on the window's side: sending a request about a `*.runbook.md`, applying what
//! the host says about one, and the run gate's human half — every Run here is a person's click
//! (or key) on the command they were shown.

use gpui::Context;
use kubiq_proto::messages::Message;
use kubiq_proto::runbook::{Approval, OutputQuery, RunOptions, RunbookEvent, RunbookRequest};

use super::AppState;
use crate::state::editor::ViewerKind;
use crate::state::runbook::{Confirm, Key, runbooks};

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
        {
            let Some(tab) = runbooks(cx).tabs.get_mut(&key) else {
                return None;
            };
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
                RunbookEvent::Refused { reason } => {
                    // A refused request may be an excerpt read: no box waits on it for ever.
                    tab.excerpts.retain(|_, text| text.is_some());
                    tab.notice = Some((reason, true));
                }
            }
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
