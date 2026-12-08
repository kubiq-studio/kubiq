//! The runbook viewer: a `*.runbook.md` drawn as prose and runnable cells (`D204` viewer seam,
//! registered by the base, claimed over the Markdown view with `Claim::Specific`).
//!
//! **The tab's buffer is the document.** The editor reads, saves and (with `live_reload`) re-reads
//! it when the host writes a run's output into it; Source is the buffer itself. This view parses
//! the buffer (pure, `kubiq_runbook`) and draws, per cell: its id, kind and derived state, what it
//! needs, the command after substitution (secrets as `•••`, selectable, zoomable), its controls,
//! an agent's pending request as a Run · Edit · Skip bar, a fixed-height live tail while it runs,
//! and the output blocks the host wrote, each selectable with a zoom and a full-output view. The
//! header carries the role, Run ready (n), the provider's actions, the parameters and the bound
//! agent. Keys: `ui::cells::keys` (Shift/Ctrl-Enter = approve and run, `I I` = Stop, F = zoom).
//!
//! Every run is a person's click on the command shown: the approval carries the command's hash,
//! and an edit (or an unsaved buffer) refuses it.
//!
//! **Preview edits the buffer in place** (`kubiq_runbook::edit`, `kubiq_runbook::structure`).
//! Every section carries a toolbar: a cell its Edit, Run, Stop, Skip, shell and `⋯`; a prose
//! section Edit and `⋯`, shown while the pointer is on it. Edit swaps the section for a text
//! field; `⋯` adds a block after it, moves it, renames a cell, deletes it or its runs. Save (⌘⏎,
//! or leaving the field) writes the buffer, which turns the tab dirty; Escape writes nothing. The
//! field keeps its own text until then, so a live reload never clobbers it: the save finds its
//! block again by that block's text, and refuses when the block changed. Deleting runs and
//! renaming a cell are the host's (`AppState::runbook_delete_runs`, `runbook_rename_cell`): the
//! runs are its evidence. The header's gate switch rewrites the frontmatter's `gate:` line. A run
//! box and a code cell open and shut — view state, never written.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::SharedString;
use kubiq_md::Document;

use gpui::Entity;
use gpui::{
    AnyElement, AppContext as _, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{EditorState, Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::{Icon, IconName, Sizable as _, Size};
use kubiq_proto::runbook::{CheckState, RunbookRequest, StepState};
use kubiq_runbook::edit::{self, Anchor, Place, Target};
use kubiq_runbook::format::BlockKind;
use kubiq_runbook::gate::{EVERY_CELL, READONLY_AUTO};
use kubiq_runbook::model::{CellKind, OUTPUT, Runbook};
use kubiq_runbook::structure;

use crate::app::AppState;
use crate::ext::viewer::{self, Claim, ViewerCtx, ViewerSpec};
use crate::ext::{Registry, ids};
use crate::state::editor::{FileLanguage, ViewLayout};
use crate::state::runbook::{Ask, Delete, Edit, Key, Saved, Section, Tab, runbooks};
use crate::theme::{self, Family, Role};
use crate::ui::cells::{self, keys, output};
use crate::ui::mdview::{
    self,
    blocks::Metrics,
    selection::Selection,
    zoom::{Action as MdAction, BlockUi, ToolHandler, Zoom},
};
use crate::ui::{self, eid, eid2, handler, kit};

const LAYOUTS: &[ViewLayout] = &[ViewLayout::Preview, ViewLayout::Source];

pub fn register(reg: &mut Registry<ViewerSpec>) {
    viewer::register(
        reg,
        ViewerSpec {
            id: ids::RUNBOOK_VIEWER,
            label: "Runbook",
            claims,
            layouts: LAYOUTS,
            default_layout: ViewLayout::Preview,
            language: Some(FileLanguage::Markdown),
            live_reload: true,
            render,
            menu: None,
            header_left: None,
            header_right: None,
        },
    );
}

/// `*.runbook.md` opens here, over the Markdown view.
pub fn claims(path: &str, _head: Option<&str>) -> Claim {
    if kubiq_runbook::is_runbook(path) {
        Claim::Specific
    } else {
        Claim::No
    }
}

fn tab_shut(key: &Key, cell: &str, cx: &mut gpui::App) -> bool {
    runbooks(cx)
        .tabs
        .get(key)
        .is_some_and(|t| t.shut.contains(cell))
}

fn with_tab<R>(cx: &mut gpui::App, key: &Key, f: impl FnOnce(&mut Tab) -> R) -> Option<R> {
    runbooks(cx).tabs.get_mut(key).map(f)
}

/// A step state's colour and word. Status by colour and word together.
pub fn state_chip(state: StepState) -> (gpui::Rgba, &'static str) {
    let colour = match state {
        StepState::Waiting => theme::text_faint(),
        StepState::Ready | StepState::Running => theme::info(),
        StepState::Done => theme::success(),
        StepState::Failed | StepState::Invalid => theme::danger(),
        StepState::Skipped => theme::text_muted(),
        StepState::Checking
        | StepState::Overridden
        | StepState::Cancelled
        | StepState::TimedOut
        | StepState::Interrupted
        | StepState::Stale => theme::warning(),
    };
    (colour, state.label())
}

fn check_chip(state: CheckState) -> (gpui::Rgba, &'static str) {
    match state {
        CheckState::Waiting => (theme::text_faint(), "waiting"),
        CheckState::Pending => (theme::warning(), "pending"),
        CheckState::Running => (theme::info(), "running"),
        CheckState::Passed => (theme::success(), "passed"),
        CheckState::Failed => (theme::danger(), "failed"),
    }
}

fn render(ctx: &ViewerCtx<'_>, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(project) = ctx.app.project(cx) else {
        return div().into_any_element();
    };
    let key: Key = (project, ctx.file.path.clone());
    let text = ctx.buffer.read(cx).value().to_string();
    let rev = kubiq_runbook::params::short_hash(text.as_bytes());
    let dirty = ctx.file.dirty();
    // First draw, and every time the saved file moved past the host's last word: (re)open.
    let (first, behind) = {
        let tab = runbooks(cx).tabs.entry(key.clone()).or_default();
        let behind = tab.snapshot.as_ref().is_some_and(|s| s.rev != rev);
        (!tab.opened, behind)
    };
    if first {
        let focus = cx.focus_handle();
        with_tab(cx, &key, |t| {
            t.opened = true;
            t.focus = Some(focus);
        });
    }
    if ctx.app.runbook_unsupported(&key) {
        return kit::slab(theme::warning())
            .m_2()
            .px_2()
            .py_1()
            .bg(theme::warning_soft())
            .child("The drone serving this project is too old to run runbooks: update it.")
            .into_any_element();
    }
    if first || (behind && !dirty) {
        ctx.app.runbook_send(&key, RunbookRequest::Open);
    }
    let book = Runbook::parse(&text);
    let file_key = ctx.file.key();
    // What the host runs until the buffer is saved: taken while the buffer is the file.
    if !dirty
        && !behind
        && runbooks(cx)
            .tabs
            .get(&key)
            .is_some_and(|t| t.snapshot.is_some())
    {
        let saved = Saved {
            gate: book.front.gate.clone(),
            bodies: book
                .cells
                .iter()
                .map(|c| (c.id.clone(), c.body.clone()))
                .collect(),
        };
        with_tab(cx, &key, |t| t.saved = Some(saved));
    }

    let header = header(
        ctx.app,
        &key,
        &book,
        ctx.buffer,
        dirty || behind,
        window,
        cx,
    );
    let page = md_page(ctx.app, &key, window, cx);
    let body = body(
        &key,
        &text,
        &book,
        &file_key,
        ctx.app,
        &page,
        ctx.buffer,
        dirty || behind,
        window,
        cx,
    );
    let focus = runbooks(cx).tabs.get(&key).and_then(|t| t.focus.clone());
    // An open editor is edit mode: the letter keys type instead of acting on cells.
    let mode = if editing(&key, cx) { "edit" } else { "command" };
    let mut root = div()
        .id(eid("rb", &key.1))
        .key_context(format!("{} mode={mode}", keys::CONTEXT).as_str())
        .size_full()
        .flex()
        .flex_col()
        .bg(theme::pane_bg())
        .child(header)
        .child(body);
    if let Some(focus) = &focus {
        root = root.track_focus(focus);
    }
    let root = actions(root, &key, &book, ctx.buffer, &file_key, cx);
    let mut layers = div().size_full().relative().child(root);
    if let Some(zoom) = cells::zoom::overlay(window, cx) {
        layers = layers.child(zoom);
    }
    if let Some(menu) = section_menu(&key, &book, ctx.buffer, cx) {
        layers = layers.child(menu);
    }
    if let Some(menu) = shell_menu(&key, ctx.buffer, cx) {
        layers = layers.child(menu);
    }
    if let Some(dialog) = dialogs(&key, ctx.buffer, window, cx) {
        layers = layers.child(dialog);
    }
    if let Some(zoom) = md_zoom(&key, &page, window, cx) {
        layers = layers.child(zoom);
    }
    layers.into_any_element()
}

fn button(
    id: gpui::ElementId,
    icon: impl Into<Icon>,
    tip: &'static str,
    enabled: bool,
    cx: &mut Context<AppState>,
    f: impl Fn(&mut AppState, &mut Window, &mut Context<AppState>) + 'static,
) -> AnyElement {
    let entity = cx.entity();
    let f = Rc::new(f);
    let icon: Icon = icon.into();
    kit::icon_button_tip(id, icon, tip, enabled, move |_, window, cx| {
        // A button on a clickable header (a run's) acts alone.
        cx.stop_propagation();
        let f = f.clone();
        handler(&entity, move |this, window, cx| f(this, window, cx))(window, cx)
    })
    .into_any_element()
}

// ── header ─────────────────────────────────────────────────────────────────────────────────

fn header(
    app: &AppState,
    key: &Key,
    book: &Runbook,
    buffer: &Entity<EditorState>,
    unsaved: bool,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(tab) = runbooks(cx).tabs.get(key) else {
        return div().into_any_element();
    };
    let snap = tab.snapshot.clone();
    let (bound, agents_open) = (tab.bound, tab.agents_open);
    let notice = tab.notice.clone();
    let confirm = tab.confirm.clone();
    let report = tab.report.clone();
    let form = tab.form.clone();
    let edit_open = tab.edit.is_some();
    let status = snap.as_ref().map(|s| s.status.clone()).unwrap_or_default();
    let locked = status.no_runs().cloned();
    let ready = snap.as_ref().map(|s| s.states.ready()).unwrap_or_default();
    let running: Vec<String> = snap
        .as_ref()
        .map(|s| {
            s.attempts
                .iter()
                .filter(|a| a.status == "running")
                .map(|a| a.cell.clone())
                .collect()
        })
        .unwrap_or_default();
    // An open editor may save into the buffer on the click itself (blur saves): no run then.
    let can_run = locked.is_none() && !unsaved && !edit_open;

    let mut bar: Vec<AnyElement> = Vec::new();
    if let Some(role) = &status.role {
        bar.push(kit::state_chip(role.clone(), theme::accent(), 0.8).into_any_element());
    }
    bar.push(gate_control(key, book, buffer, cx));
    {
        // One toggle: collapse every code cell, or expand them all when every one is collapsed.
        let ids: Vec<String> = book
            .cells
            .iter()
            .filter(|c| c.kind != CellKind::Manual)
            .map(|c| c.id.clone())
            .collect();
        let all_shut = !ids.is_empty() && ids.iter().all(|c| tab_shut(key, c, cx));
        let (entity, k) = (cx.entity(), key.clone());
        bar.push(
            kit::ghost_button(
                eid("rb-collapse-all", &key.1),
                Some(if all_shut {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronUp
                }),
                if all_shut {
                    "Expand all"
                } else {
                    "Collapse all"
                },
                move |_, window, cx| {
                    let (k, ids) = (k.clone(), ids.clone());
                    handler(&entity, move |_this, _w, cx| {
                        with_tab(cx, &k, |t| {
                            if all_shut {
                                t.shut.clear();
                            } else {
                                t.shut.extend(ids.iter().cloned());
                            }
                        });
                        cx.notify();
                    })(window, cx)
                },
            )
            .into_any_element(),
        );
    }
    {
        let (entity, k, cells) = (cx.entity(), key.clone(), ready.clone());
        let label = format!("Run ready ({})", ready.len());
        let confirmed: Vec<(String, Option<String>)> = ready
            .iter()
            .map(|c| (c.clone(), book.cell(c).and_then(|x| x.confirm.clone())))
            .collect();
        let mut run_ready = kit::primary_button(
            eid("rb-ready", &key.1),
            Some(IconName::Play),
            label,
            move |_, window, cx| {
                let (k, cells, confirmed) = (k.clone(), cells.clone(), confirmed.clone());
                handler(&entity, move |this, _w, cx| {
                    let lookup = |c: &str| {
                        confirmed
                            .iter()
                            .find(|(x, _)| x == c)
                            .and_then(|(_, t)| t.clone())
                    };
                    this.runbook_run(&k, &cells, None, &lookup, cx);
                })(window, cx)
            },
        );
        if !can_run || ready.is_empty() {
            run_ready = run_ready.opacity(0.5);
        }
        bar.push(run_ready.into_any_element());
    }
    if !running.is_empty() {
        let k = key.clone();
        bar.push(button(
            eid("rb-stop-all", &key.1),
            IconName::CircleX,
            "Stop every running cell (I, I)",
            true,
            cx,
            move |this, _w, _cx| {
                for cell in &running {
                    this.runbook_send(&k, RunbookRequest::Stop { cell: cell.clone() });
                }
            },
        ));
    }
    for action in &status.actions {
        let (entity, k, a) = (cx.entity(), key.clone(), action.clone());
        let mut b = kit::ghost_button(
            eid2("rb-act", &key.1, &action.id),
            None,
            action.label.clone(),
            move |_, window, cx| {
                let (k, a) = (k.clone(), a.clone());
                handler(&entity, move |this, _w, cx| {
                    if a.fields.is_empty() && !a.danger {
                        this.runbook_send(
                            &k,
                            RunbookRequest::Action {
                                action: a.id.clone(),
                                fields: Default::default(),
                            },
                        );
                    } else {
                        let values = a
                            .fields
                            .iter()
                            .filter_map(|f| f.default.clone().map(|d| (f.name.clone(), d)))
                            .collect();
                        with_tab(cx, &k, |t| {
                            t.form = Some((a.clone(), values));
                            t.form_inputs.clear();
                        });
                    }
                    cx.notify();
                })(window, cx)
            },
        );
        if action.danger {
            b = b.text_color(theme::danger());
        }
        bar.push(b.into_any_element());
    }
    let (k1, k2) = (key.clone(), key.clone());
    bar.push(cells::agent::bound_agent(
        app,
        &format!("rb-agent-{}", key.1),
        bound,
        agents_open,
        Rc::new(move |_this, _w, cx| {
            with_tab(cx, &k1, |t| t.agents_open = !t.agents_open);
            cx.notify();
        }),
        Rc::new(move |this, agent, cx| {
            this.runbook_send(&k2, RunbookRequest::Bind { agent });
            with_tab(cx, &k2, |t| t.agents_open = false);
            cx.notify();
        }),
        cx,
    ));

    let mut col = div()
        .flex()
        .flex_col()
        .w_full()
        .border_b_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .children(bar),
        );

    // Parameters and the provider's facts, one line.
    if let Some(snap) = &snap {
        let mut facts: Vec<String> = status
            .facts
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect();
        facts.extend(snap.params.iter().map(|(k, v)| format!("{k} = {v}")));
        let errors = snap.lints.errors();
        if errors > 0 {
            facts.push(format!("{errors} lint errors"));
        }
        if !facts.is_empty() {
            col = col.child(
                div()
                    .px_2()
                    .pb_1()
                    .text_size(theme::font(Family::Chrome, Role::Meta))
                    .text_color(theme::text_muted())
                    .font_family(theme::MONO_FONT)
                    .child(facts.join("  ·  ")),
            );
        }
    }
    let banner = |text: String, colour: gpui::Rgba, soft: gpui::Rgba| {
        kit::slab(colour)
            .w_full()
            .px_2()
            .py_1()
            .bg(soft)
            .text_size(theme::font(Family::Chrome, Role::Body))
            .child(text)
    };
    if let Some(why) = &locked {
        col = col.child(banner(
            format!("Runs nothing: {why}"),
            theme::info(),
            theme::info_soft(),
        ));
    } else if unsaved {
        col = col.child(banner(
            "Unsaved changes: save to run — a run binds the saved command".into(),
            theme::warning(),
            theme::warning_soft(),
        ));
    }
    if let Some((text, error)) = notice {
        let k = key.clone();
        let (edge, soft) = if error {
            (theme::danger(), theme::danger_soft())
        } else {
            (theme::success(), theme::success_soft())
        };
        col = col.child(
            kit::slab(edge)
                .w_full()
                .flex_row()
                .items_center()
                .gap_2()
                .pl_2()
                .bg(soft)
                .text_size(theme::font(Family::Chrome, Role::Body))
                .child(div().flex_1().min_w(px(0.)).child(text))
                .child(button(
                    eid("rb-notice-x", &key.1),
                    IconName::Close,
                    "Dismiss",
                    true,
                    cx,
                    move |_this, _w, cx| {
                        with_tab(cx, &k, |t| t.notice = None);
                    },
                )),
        );
    }
    if let Some(c) = confirm {
        let (entity, k, k2) = (cx.entity(), key.clone(), key.clone());
        let c2 = c.clone();
        col = col.child(
            banner(c.message.clone(), theme::warning(), theme::warning_soft())
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(kit::primary_button(
                            eid("rb-confirm", &key.1),
                            None,
                            "Run anyway",
                            move |_, window, cx| {
                                let (k, c2) = (k.clone(), c2.clone());
                                handler(&entity, move |this, _w, cx| {
                                    this.runbook_send(
                                        &k,
                                        RunbookRequest::Run {
                                            approvals: c2.approvals.clone(),
                                            options: c2.options.clone(),
                                        },
                                    );
                                    with_tab(cx, &k, |t| t.confirm = None);
                                    cx.notify();
                                })(window, cx)
                            },
                        ))
                        .child(button(
                            eid("rb-confirm-x", &key.1),
                            IconName::Close,
                            "Cancel",
                            true,
                            cx,
                            move |_this, _w, cx| {
                                with_tab(cx, &k2, |t| t.confirm = None);
                            },
                        )),
                ),
        );
    }
    if let Some((action, values)) = form {
        col = col.child(action_form(key, &action, &values, window, cx));
    }
    if let Some((title, report)) = report {
        let k = key.clone();
        col = col.child(
            kit::slab(theme::accent())
                .w_full()
                .px_2()
                .py_1()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(kit::section_label(&title))
                        .child(div().flex_1())
                        .child(button(
                            eid("rb-report-x", &key.1),
                            IconName::Close,
                            "Close the report",
                            true,
                            cx,
                            move |_this, _w, cx| {
                                with_tab(cx, &k, |t| t.report = None);
                            },
                        )),
                )
                .child(
                    div()
                        .id(eid("rb-report", &key.1))
                        .max_h(px(260.))
                        .overflow_y_scroll()
                        .child(output::markdown_block(
                            format!("rb-report-md-{}", key.1),
                            report,
                        )),
                ),
        );
    }
    col.into_any_element()
}

/// A provider action's fields: choice pills for a closed set, a text field otherwise.
fn action_form(
    key: &Key,
    action: &kubiq_proto::runbook::ActionSpec,
    values: &std::collections::BTreeMap<String, String>,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let mut rows: Vec<AnyElement> = Vec::new();
    for field in &action.fields {
        let mut row = div().flex().flex_wrap().items_center().gap_2().child(
            div()
                .w(px(120.))
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(theme::text_muted())
                .child(if field.required {
                    format!("{} *", field.label)
                } else {
                    field.label.clone()
                }),
        );
        if field.choices.is_empty() {
            let input = runbooks(cx)
                .tabs
                .get(key)
                .and_then(|t| t.form_inputs.get(&field.name).cloned());
            let input = input.unwrap_or_else(|| {
                let default = values.get(&field.name).cloned().unwrap_or_default();
                let f = cx.new(|cx| InputState::new(window, cx).default_value(default));
                let name = field.name.clone();
                with_tab(cx, key, |t| t.form_inputs.insert(name, f.clone()));
                f
            });
            row = row.child(div().w(px(260.)).child(Input::new(&input)));
        } else {
            for choice in &field.choices {
                let (entity, k, name, value) =
                    (cx.entity(), key.clone(), field.name.clone(), choice.clone());
                let active = values.get(&field.name) == Some(choice);
                row = row.child(kit::choice_pill(
                    eid2("rb-choice", &field.name, choice),
                    choice.clone(),
                    active,
                    move |_, window, cx| {
                        let (k, name, value) = (k.clone(), name.clone(), value.clone());
                        handler(&entity, move |_this, _w, cx| {
                            with_tab(cx, &k, |t| {
                                if let Some((_, v)) = t.form.as_mut() {
                                    v.insert(name.clone(), value.clone());
                                }
                            });
                            cx.notify();
                        })(window, cx)
                    },
                ));
            }
        }
        rows.push(row.into_any_element());
    }
    let (entity, k, id) = (cx.entity(), key.clone(), action.id.clone());
    let k2 = key.clone();
    let go = kit::primary_button(
        eid("rb-form-go", &action.id),
        None,
        action.label.clone(),
        move |_, window, cx| {
            let (k, id) = (k.clone(), id.clone());
            handler(&entity, move |this, _w, cx| {
                let Some(tab) = runbooks(cx).tabs.get(&k) else {
                    return;
                };
                let mut fields = tab.form.as_ref().map(|f| f.1.clone()).unwrap_or_default();
                let inputs: Vec<(String, gpui::Entity<InputState>)> = tab
                    .form_inputs
                    .iter()
                    .map(|(n, f)| (n.clone(), f.clone()))
                    .collect();
                let typed: Vec<(String, String)> = inputs
                    .into_iter()
                    .map(|(n, f)| (n, f.read(cx).value().to_string()))
                    .collect();
                fields.extend(typed);
                this.runbook_send(
                    &k,
                    RunbookRequest::Action {
                        action: id.clone(),
                        fields,
                    },
                );
            })(window, cx)
        },
    );
    let edge = if action.danger {
        theme::danger()
    } else {
        theme::accent()
    };
    kit::slab(edge)
        .w_full()
        .px_2()
        .py_1()
        .flex()
        .flex_col()
        .gap_1()
        .children(rows)
        .child(div().flex().gap_2().child(go).child(button(
            eid("rb-form-x", &action.id),
            IconName::Close,
            "Cancel",
            true,
            cx,
            move |_this, _w, cx| {
                with_tab(cx, &k2, |t| {
                    t.form = None;
                    t.form_inputs.clear();
                });
            },
        )))
        .into_any_element()
}

// ── body ───────────────────────────────────────────────────────────────────────────────────

/// Whether the document may be edited here: a provider's `locked` says it may not.
fn editable_doc(key: &Key, cx: &mut Context<AppState>) -> bool {
    runbooks(cx)
        .tabs
        .get(key)
        .and_then(|t| t.snapshot.as_ref())
        .is_none_or(|s| s.status.locked.is_none())
}

fn is_blank(text: &str, block: &kubiq_runbook::format::Block) -> bool {
    matches!(block.kind, BlockKind::Prose) && text[block.span.clone()].trim().is_empty()
}

fn is_output(block: &kubiq_runbook::format::Block) -> bool {
    matches!(&block.kind, BlockKind::Fence(f) if f.lang == OUTPUT)
}

#[allow(clippy::too_many_arguments)]
fn body(
    key: &Key,
    text: &str,
    book: &Runbook,
    file_key: &str,
    app: &AppState,
    page: &Metrics,
    buffer: &Entity<EditorState>,
    unsaved: bool,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let can_edit = editable_doc(key, cx);
    let shut = runbooks(cx)
        .tabs
        .get(key)
        .map(|t| t.shut.clone())
        .unwrap_or_default();
    let (place, code_edit) = runbooks(cx)
        .tabs
        .get(key)
        .and_then(|t| t.edit.as_ref())
        .map(|e| {
            (
                Some(edit::place(text, &e.target)),
                matches!(e.target, Target::Code { .. }),
            )
        })
        .unwrap_or((None, false));
    let blocks = &book.source.blocks;
    // The latest run of each cell opens by default; an earlier one stays shut.
    let latest: std::collections::HashMap<String, usize> = blocks
        .iter()
        .enumerate()
        .filter_map(|(i, b)| match &b.kind {
            BlockKind::Fence(f) if f.lang == OUTPUT => {
                let a = f.attrs.as_ref()?;
                a.get("attempt")?;
                Some((a.get("cell")?.to_string(), i))
            }
            _ => None,
        })
        .collect();

    let mut rows: Vec<AnyElement> = Vec::new();
    // Where each cell id and heading slug is drawn, for an in-document link.
    let mut anchors: HashMap<String, usize> = HashMap::new();
    if place == Some(Place::Lost) {
        rows.push(editor_view(key, buffer, None, cx));
    }
    // The block that heads the current section: prose, a cell, an example fence.
    let mut head: Option<usize> = None;
    for (i, block) in blocks.iter().enumerate() {
        let piece = &text[block.span.clone()];
        if !is_blank(text, block) && !is_output(block) {
            head = Some(i);
        }
        if place == Some(Place::Block(i))
            && !matches!(&block.kind, BlockKind::Fence(f) if f.lang != OUTPUT && book.cells.iter().any(|c| c.block == i))
        {
            rows.push(editor_view(key, buffer, None, cx));
        } else {
            match &block.kind {
                BlockKind::Prose => {
                    if !piece.trim().is_empty() {
                        let doc = prose_doc(app, piece, page, &mut anchors, rows.len());
                        rows.push(prose_row(key, i, doc, page, can_edit, buffer, cx));
                    }
                }
                // A collapsed cell hides its runs.
                BlockKind::Fence(f)
                    if f.lang == OUTPUT
                        && f.attrs
                            .as_ref()
                            .and_then(|a| a.get("cell"))
                            .is_some_and(|c| shut.contains(c)) => {}
                BlockKind::Fence(f) if f.lang == OUTPUT => {
                    let open_default = latest
                        .get(f.attrs.as_ref().and_then(|a| a.get("cell")).unwrap_or(""))
                        .is_none_or(|l| *l == i);
                    rows.push(output_block(key, i, f, open_default, can_edit, cx));
                }
                BlockKind::Fence(_) => match book.cells.iter().find(|c| c.block == i) {
                    Some(cell) => {
                        anchors.insert(cell.id.clone(), rows.len());
                        let editing_code = code_edit && place == Some(Place::Block(i));
                        rows.push(cell_row(
                            key,
                            book,
                            cell,
                            file_key,
                            buffer,
                            can_edit,
                            editing_code,
                            unsaved,
                            window,
                            cx,
                        ))
                    }
                    None => {
                        let doc = prose_doc(app, piece, page, &mut anchors, rows.len());
                        rows.push(prose_row(key, i, doc, page, can_edit, buffer, cx))
                    }
                },
            }
        }
        // A new block opened from a section's `⋯` stands where the section ends: after the
        // section's own output blocks.
        let next = blocks[i + 1..].iter().find(|b| !is_blank(text, b));
        let ends = !is_blank(text, block) && next.is_none_or(|b| !is_output(b));
        if ends && head.is_some() && place == head.map(Place::After) {
            rows.push(editor_view(key, buffer, None, cx));
        }
    }
    if place == Some(Place::End) {
        rows.push(editor_view(key, buffer, None, cx));
    } else if can_edit && head.is_none() {
        // An empty document has no section to hang a menu on.
        rows.push(first_section(key, buffer, cx));
    }
    let (scroll, width, selections) = {
        let tab = md_tab(cx, key);
        (
            tab.scroll.clone(),
            tab.width.clone(),
            tab.selections.values().cloned().collect::<Vec<_>>(),
        )
    };
    // A link's jump, answered now that the rows are numbered.
    if let Some(target) = md_tab(cx, key).jump.take() {
        match anchors.get(&target) {
            Some(row) => {
                scroll.scroll_to_item(*row);
                if book.cell(&target).is_some() {
                    with_tab(cx, key, |t| t.selected = Some(target.clone()));
                }
            }
            None => {
                with_tab(cx, key, |t| {
                    t.notice = Some((format!("No cell or heading #{target}"), true))
                });
            }
        }
    }
    div()
        .id(eid("rb-body", &key.1))
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .relative()
        .px_3()
        .py_2()
        .flex()
        .flex_col()
        .gap_1p5()
        .children(rows)
        .child(page_canvas(width, selections))
        .into_any_element()
}

// ── prose: the Markdown view's renderer ───────────────────────────────────────────────────

/// The Markdown view's per-tab state the prose sections share: each section's text selection and
/// block toolbar settings, the zoom dialog, the body's width and scroll, a link's pending jump.
/// View state of `ui::mdview` types, so it lives here rather than in `state/runbook.rs`.
#[derive(Default)]
struct MdTab {
    selections: HashMap<usize, Selection>,
    ui: HashMap<usize, HashMap<usize, BlockUi>>,
    zoom: Option<Zoom>,
    width: Rc<std::cell::Cell<f32>>,
    scroll: gpui::ScrollHandle,
    jump: Option<String>,
}

#[derive(Default)]
struct MdTabs(HashMap<Key, MdTab>);

impl gpui::Global for MdTabs {}

fn md_tab<'a>(cx: &'a mut gpui::App, key: &Key) -> &'a mut MdTab {
    cx.default_global::<MdTabs>()
        .0
        .entry(key.clone())
        .or_default()
}

/// The page's metrics, as the Markdown view measures them, for a column as wide as the runbook's
/// body and with no page margins of its own: the body pads, a section only sets type.
fn md_page(app: &AppState, key: &Key, window: &mut Window, cx: &mut Context<AppState>) -> Metrics {
    let viewport = window.viewport_size();
    let width = match md_tab(cx, key).width.get() {
        w if w > 0.0 => w,
        _ => f32::from(viewport.width) * 0.6,
    };
    let mut m = Metrics::measure(
        window,
        &app.md_view_config(),
        width,
        f32::from(viewport.height),
        0.0,
    );
    m.inset = 0.0;
    m.margin = 0.0;
    m.tail = 0.0;
    m.breakout = width.max(m.column);
    let (entity, k) = (cx.entity(), key.clone());
    m.with_link_handler(Rc::new(move |dest: &SharedString, _window, cx| {
        let (dest, k) = (dest.to_string(), k.clone());
        entity.update(cx, |this, cx| match dest.strip_prefix('#') {
            // In this runbook: a cell id or a heading's slug.
            Some(target) => {
                md_tab(cx, &k).jump = Some(target.to_string());
                cx.notify();
            }
            None => this.follow_link(&k.1, &dest, cx),
        });
    }))
}

/// A prose section parsed by the Markdown engine; its mermaid fences asked for, its heading slugs
/// recorded as anchors at `row`.
fn prose_doc(
    app: &AppState,
    piece: &str,
    page: &Metrics,
    anchors: &mut HashMap<String, usize>,
    row: usize,
) -> Rc<Document> {
    let doc = kubiq_md::parse(piece);
    mdview::fences::publish(app, &doc, Some(page.column));
    for block in &doc.blocks {
        if let kubiq_md::BlockKind::Heading { slug, .. } = &block.kind {
            anchors.entry(slug.clone()).or_insert(row);
        }
    }
    Rc::new(doc)
}

/// One prose section, drawn block by block by the Markdown view (`mdview::blocks::row`): tables,
/// code with its toolbar, mermaid, images, lists, links, the text selection and the zoom.
fn md_section(
    key: &Key,
    i: usize,
    doc: Rc<Document>,
    page: &Metrics,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let entity = cx.entity();
    let (selection, ui) = {
        let tab = md_tab(cx, key);
        let fresh = !tab.selections.contains_key(&i);
        let selection = tab.selections.entry(i).or_default().clone();
        if fresh {
            let weak = entity.downgrade();
            selection.set_notify(Rc::new(move |cx| {
                weak.update(cx, |_, cx| cx.notify()).ok();
            }));
        }
        (selection, tab.ui.get(&i).cloned().unwrap_or_default())
    };
    let tools: ToolHandler = {
        let (k, doc) = (key.clone(), doc.clone());
        Rc::new(move |at, action, _window, cx| {
            let (k, doc) = (k.clone(), doc.clone());
            entity.update(cx, |_this, cx| {
                let tab = md_tab(cx, &k);
                match action {
                    MdAction::Expand => {
                        let ui = tab.ui.get(&i).cloned().unwrap_or_default();
                        tab.zoom = Zoom::find(&doc, at, &ui);
                    }
                    MdAction::Source => {
                        let b = tab.ui.entry(i).or_default().entry(at).or_default();
                        b.source = !b.source;
                    }
                    MdAction::Width => {
                        let b = tab.ui.entry(i).or_default().entry(at).or_default();
                        b.width = b.width.next();
                    }
                }
                cx.notify();
            });
        })
    };
    let m = page
        .clone()
        .with_selection(selection)
        .with_tools(tools, Rc::new(ui));
    div()
        .w_full()
        .flex()
        .flex_col()
        .children((0..doc.blocks.len()).map(|ix| mdview::blocks::row(&doc, ix, &m, None, None)))
        .into_any_element()
}

/// Under the body: records its width for the next frame's measure, and follows a text-selection
/// drag on the window, as the Markdown view does — a drag leaves the block it started in.
fn page_canvas(width: Rc<std::cell::Cell<f32>>, selections: Vec<Selection>) -> AnyElement {
    let drag = selections.clone();
    gpui::canvas(
        move |bounds, window, cx| {
            let w = f32::from(bounds.size.width);
            if (width.get() - w).abs() > 0.5 {
                width.set(w);
                // Past the draw: a refresh asked for during prepaint is dropped.
                window.defer(cx, |window, _| window.refresh());
            }
        },
        move |_, _, window, _| {
            let moving = drag.clone();
            window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    for s in &moving {
                        if event.pressed_button == Some(gpui::MouseButton::Left) {
                            s.drag(event.position, cx);
                        } else {
                            s.release();
                        }
                    }
                }
            });
            let up = drag.clone();
            window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, _, _| {
                if phase == gpui::DispatchPhase::Capture {
                    for s in &up {
                        s.release();
                    }
                }
            });
        },
    )
    .absolute()
    .size_full()
    .into_any_element()
}

/// The Markdown view's zoom dialog on a prose block, when one is open.
fn md_zoom(
    key: &Key,
    page: &Metrics,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let open = md_tab(cx, key).zoom.clone()?;
    let width = f32::from(window.viewport_size().width) * 0.94 - 40.0;
    let body = mdview::blocks::zoom_body(&open, page, width);
    let all = open.plain();
    let (entity, k) = (cx.entity(), key.clone());
    Some(mdview::zoom::overlay(
        &open,
        body,
        move |_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(all.clone())),
        move |_, cx| {
            let k = k.clone();
            entity.update(cx, |_this, cx| {
                md_tab(cx, &k).zoom = None;
                cx.notify();
            });
        },
        window,
    ))
}

/// A `#id` that jumps to the cell it names.
fn jump_label(
    key: &Key,
    id: gpui::ElementId,
    target: &str,
    text: String,
    colour: gpui::Rgba,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let (entity, k, t) = (cx.entity(), key.clone(), target.to_string());
    div()
        .id(id)
        .flex_none()
        .text_color(colour)
        .cursor_pointer()
        .hover(|s| s.underline())
        .child(text)
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            let (k, t) = (k.clone(), t.clone());
            handler(&entity, move |_this, _w, cx| {
                md_tab(cx, &k).jump = Some(t.clone());
                cx.notify();
            })(window, cx)
        })
        .into_any_element()
}

/// The group every section's toolbar is shown by: hovering anywhere on the section shows it.
const SECTION: &str = "rb-section";

/// A prose block (or an example fence) drawn as markdown, with the section toolbar at its right:
/// Edit and `⋯`, shown while the pointer is on the section or its menu is open. Edit swaps the
/// block for an editor of its text.
fn prose_row(
    key: &Key,
    i: usize,
    doc: Rc<Document>,
    page: &Metrics,
    can_edit: bool,
    buffer: &Entity<EditorState>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let rendered = md_section(key, i, doc, page, cx);
    if !can_edit {
        return rendered;
    }
    let section = Section::Prose(i);
    let menu_open = runbooks(cx)
        .tabs
        .get(key)
        .is_some_and(|t| t.menu.as_ref().is_some_and(|(s, _)| *s == section));
    let (k, b) = (key.clone(), buffer.clone());
    let edit = button(
        eid2("rb-prose-edit", &key.1, i),
        kit::KubiqIcon::ActionEdit,
        "Edit this section",
        true,
        cx,
        move |_this, window, cx| open_block_edit(&k, &b, i, window, cx),
    );
    let more = more_button(key, section, eid2("rb-prose-more", &key.1, i), cx);
    div()
        .id(eid2("rb-prose", &key.1, i))
        .group(SECTION)
        .w_full()
        .pl_2()
        .flex()
        .items_start()
        .gap_1()
        .border_l_2()
        .border_color(theme::pane_bg())
        .hover(|s| s.border_color(theme::border()))
        .child(div().flex_1().min_w(px(0.)).child(rendered))
        .child(
            div()
                .flex()
                .flex_none()
                .when(!menu_open, |d| {
                    d.opacity(0.).group_hover(SECTION, |s| s.opacity(1.))
                })
                .child(edit)
                .child(more),
        )
        .into_any_element()
}

/// Open an editor on block `i` of the buffer as it reads now.
fn open_block_edit(
    key: &Key,
    buffer: &Entity<EditorState>,
    i: usize,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    let text = buffer.read(cx).value().to_string();
    if let Some(anchor) = Anchor::new(&text, i) {
        let seed = edit::editable(&anchor.original).to_string();
        open_edit(key, buffer, Target::Block(anchor), seed, window, cx);
    }
}

/// `+ Markdown` and `+ Code` for a document with no section yet.
fn first_section(
    key: &Key,
    buffer: &Entity<EditorState>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let add = |what: &'static str, code: bool, cx: &mut Context<AppState>| {
        let (entity, k, b) = (cx.entity(), key.clone(), buffer.clone());
        kit::ghost_button(
            eid2("rb-add", &key.1, what),
            Some(IconName::Plus),
            what,
            move |_, window, cx| {
                let (k, b) = (k.clone(), b.clone());
                handler(&entity, move |_this, window, cx| {
                    open_new(&k, &b, None, code, window, cx)
                })(window, cx)
            },
        )
        .into_any_element()
    };
    let md = add("Markdown", false, cx);
    let code = add("Code", true, cx);
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(md)
        .child(code)
        .into_any_element()
}

/// Open an editor for a new block after the section block `head` heads (`None`: the end). A new
/// cell is a bare fence: the target's default shell, on any OS.
fn open_new(
    key: &Key,
    buffer: &Entity<EditorState>,
    head: Option<usize>,
    code: bool,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    let text = buffer.read(cx).value().to_string();
    let after = head.and_then(|h| Anchor::new(&text, h));
    let target = if code {
        Target::NewCode {
            after,
            lang: String::new(),
        }
    } else {
        Target::NewProse { after }
    };
    open_edit(key, buffer, target, String::new(), window, cx);
}

// ── section menu, shell menu, confirmations ────────────────────────────────────────────────

/// The `⋯` of a section: opens its menu where the pointer went down.
fn more_button(
    key: &Key,
    section: Section,
    id: gpui::ElementId,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let (entity, k) = (cx.entity(), key.clone());
    kit::icon_button_tip(
        id,
        IconName::Ellipsis,
        "More",
        true,
        move |event, window, cx| {
            let at = event.position();
            let at: (f32, f32) = (at.x.into(), at.y.into());
            let (k, section) = (k.clone(), section.clone());
            handler(&entity, move |_this, _w, cx| {
                with_tab(cx, &k, |t| t.menu = Some((section.clone(), at)));
                cx.notify();
            })(window, cx)
        },
    )
    .into_any_element()
}

/// What a section menu row does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Verb {
    AddCode,
    AddMarkdown,
    MoveUp,
    MoveDown,
    Rename,
    DeleteRuns,
    Delete,
}

/// The open `⋯` menu of a section, if any.
fn section_menu(
    key: &Key,
    book: &Runbook,
    buffer: &Entity<EditorState>,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let (section, at) = runbooks(cx).tabs.get(key)?.menu.clone()?;
    let cell = matches!(section, Section::Cell(_));
    let mut rows: Vec<(kit::ContextItem, Option<Verb>)> = vec![
        (
            kit::ContextItem::new("Code after").icon(IconName::Plus),
            Some(Verb::AddCode),
        ),
        (
            kit::ContextItem::new("Markdown after").icon(IconName::Plus),
            Some(Verb::AddMarkdown),
        ),
        (kit::ContextItem::separator(), None),
        (
            kit::ContextItem::new("Move up").icon(IconName::ArrowUp),
            Some(Verb::MoveUp),
        ),
        (
            kit::ContextItem::new("Move down").icon(IconName::ArrowDown),
            Some(Verb::MoveDown),
        ),
    ];
    if cell {
        rows.push((
            kit::ContextItem::new("Rename…").icon(kit::KubiqIcon::ActionEdit),
            Some(Verb::Rename),
        ));
    }
    rows.push((kit::ContextItem::separator(), None));
    if cell {
        rows.push((
            kit::ContextItem::new("Delete all runs").icon(kit::KubiqIcon::ActionDelete),
            Some(Verb::DeleteRuns),
        ));
    }
    rows.push((
        kit::ContextItem::new("Delete").icon(kit::KubiqIcon::ActionDelete),
        Some(Verb::Delete),
    ));
    let verbs: Vec<Option<Verb>> = rows.iter().map(|(_, v)| *v).collect();
    let items: Vec<kit::ContextItem> = rows.into_iter().map(|(i, _)| i).collect();
    let head = match &section {
        Section::Prose(i) => Some(*i),
        Section::Cell(id) => book.cell(id).map(|c| c.block),
    };
    let entity = cx.entity();
    let (k1, k2, b) = (key.clone(), key.clone(), buffer.clone());
    Some(
        kit::context_menu(
            eid("rb-menu", &key.1),
            gpui::point(px(at.0), px(at.1)),
            items,
            ui::indexed(&entity, move |this, index, window, cx| {
                with_tab(cx, &k1, |t| t.menu = None);
                if let Some(Some(verb)) = verbs.get(index) {
                    section_verb(this, &k1, &b, &section, head, *verb, window, cx);
                }
                cx.notify();
            }),
            handler(&entity, move |_this, _w, cx| {
                with_tab(cx, &k2, |t| t.menu = None);
                cx.notify();
            }),
        )
        .into_any_element(),
    )
}

#[allow(clippy::too_many_arguments)]
fn section_verb(
    _this: &mut AppState,
    key: &Key,
    buffer: &Entity<EditorState>,
    section: &Section,
    head: Option<usize>,
    verb: Verb,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    match verb {
        Verb::AddCode | Verb::AddMarkdown => {
            open_new(key, buffer, head, verb == Verb::AddCode, window, cx)
        }
        Verb::Delete => {
            with_tab(cx, key, |t| {
                t.delete = Some(Delete::Section(section.clone()))
            });
        }
        Verb::DeleteRuns => {
            if let Section::Cell(id) = section {
                with_tab(cx, key, |t| {
                    t.delete = Some(Delete::Runs { cell: id.clone() })
                });
            }
        }
        Verb::Rename => {
            if let Section::Cell(id) = section {
                let field = cx.new(|cx| InputState::new(window, cx).default_value(id.clone()));
                field.update(cx, |s, cx| s.focus(window, cx));
                with_tab(cx, key, |t| t.rename = Some((id.clone(), field)));
            }
        }
        Verb::MoveUp | Verb::MoveDown => {
            move_section(key, buffer, section, verb == Verb::MoveUp, window, cx);
        }
    }
}

/// The open shell menu, if any: the interpreters a cell's fence may name.
fn shell_menu(
    key: &Key,
    buffer: &Entity<EditorState>,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let (cell, at) = runbooks(cx).tabs.get(key)?.shell_menu.clone()?;
    let items = edit::SHELLS
        .iter()
        .map(|(label, _)| kit::ContextItem::new(*label))
        .collect();
    let entity = cx.entity();
    let (k1, k2, b) = (key.clone(), key.clone(), buffer.clone());
    Some(
        kit::context_menu(
            eid("rb-shell-menu", &key.1),
            gpui::point(px(at.0), px(at.1)),
            items,
            ui::indexed(&entity, move |_this, index, window, cx| {
                with_tab(cx, &k1, |t| t.shell_menu = None);
                if let Some((_, lang)) = edit::SHELLS.get(index) {
                    let text = b.read(cx).value().to_string();
                    if let Some(new) = edit::set_cell_lang(&text, &cell, lang)
                        && new != text
                    {
                        b.update(cx, |s, cx| s.replace_all(new, window, cx));
                    }
                }
                cx.notify();
            }),
            handler(&entity, move |_this, _w, cx| {
                with_tab(cx, &k2, |t| t.shell_menu = None);
                cx.notify();
            }),
        )
        .into_any_element(),
    )
}

/// The control naming a cell's interpreter: the fence language's, `shell=`'s, or the target's
/// default as the host resolved it. A click opens the shell menu.
fn shell_control(
    key: &Key,
    cell: &kubiq_runbook::model::Cell,
    resolved: Option<&str>,
    can_edit: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let label = match (
        &cell.shell,
        kubiq_runbook::shell::names_interpreter(&cell.lang),
    ) {
        (Some(shell), _) => format!("{shell} (shell=)"),
        (None, true) => edit::SHELLS
            .iter()
            .find(|(_, l)| *l == cell.lang)
            .map_or_else(|| cell.lang.clone(), |(label, _)| label.to_string()),
        (None, false) => format!("default ({})", resolved.unwrap_or("sh")),
    };
    let (entity, k, id) = (cx.entity(), key.clone(), cell.id.clone());
    kit::ghost_button(
        eid2("rb-shell", &key.1, &cell.id),
        Some(IconName::SquareTerminal),
        label,
        move |event, window, cx| {
            if !can_edit {
                return;
            }
            let at = event.position();
            let at: (f32, f32) = (at.x.into(), at.y.into());
            let (k, id) = (k.clone(), id.clone());
            handler(&entity, move |_this, _w, cx| {
                with_tab(cx, &k, |t| t.shell_menu = Some((id.clone(), at)));
                cx.notify();
            })(window, cx)
        },
    )
    .when(!can_edit, |b| b.opacity(0.5).cursor_default())
    .tooltip(|window, cx| {
        gpui_component::tooltip::Tooltip::new(
            "The interpreter: the fence language. A change edits the buffer, so the command \
             needs a new approval.",
        )
        .build(window, cx)
    })
    .into_any_element()
}

/// The open delete confirmation or rename prompt, if any.
fn dialogs(
    key: &Key,
    buffer: &Entity<EditorState>,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let (delete, rename) = {
        let tab = runbooks(cx).tabs.get(key)?;
        (tab.delete.clone(), tab.rename.clone())
    };
    let entity = cx.entity();
    if let Some(delete) = delete {
        let (title, message) = match &delete {
            Delete::Section(Section::Cell(id)) => (
                "Delete cell",
                format!("Delete #{id} from the document? Its runs stay in the evidence."),
            ),
            Delete::Section(Section::Prose(_)) => (
                "Delete section",
                "Delete this markdown section from the document?".to_string(),
            ),
            Delete::Run { cell, attempt } => (
                "Delete run",
                format!("Delete run {attempt} of #{cell}, its output and its log?"),
            ),
            Delete::Runs { cell } => (
                "Delete all runs",
                format!("Delete every run of #{cell}, their outputs and their logs?"),
            ),
        };
        let (k1, k2, b) = (key.clone(), key.clone(), buffer.clone());
        return Some(kit::confirm_modal(
            "rb-delete",
            title,
            &message,
            "Delete",
            true,
            handler(&entity, move |this, window, cx| {
                with_tab(cx, &k1, |t| t.delete = None);
                confirm_delete(this, &k1, &b, &delete, window, cx);
                cx.notify();
            }),
            handler(&entity, move |_this, _w, cx| {
                with_tab(cx, &k2, |t| t.delete = None);
                cx.notify();
            }),
            window,
        ));
    }
    let (from, field) = rename?;
    let to = field.read(cx).value().trim().to_string();
    let valid = to != from && structure::valid_id(&to);
    let (k1, k2, f) = (key.clone(), key.clone(), field.clone());
    Some(kit::prompt_modal(
        "rb-rename",
        "Rename cell",
        Some(
            "A new id for the cell. Its runs, and every needs= and check-of= that names it, follow.",
        ),
        "Id",
        &field,
        "Rename",
        valid,
        handler(&entity, move |this, _w, cx| {
            let to = f.read(cx).value().trim().to_string();
            with_tab(cx, &k1, |t| t.rename = None);
            rename_cell(this, &k1, &from, &to, cx);
            cx.notify();
        }),
        handler(&entity, move |_this, _w, cx| {
            with_tab(cx, &k2, |t| t.rename = None);
            cx.notify();
        }),
        window,
        cx,
    ))
}

// ── structural verbs ───────────────────────────────────────────────────────────────────────

/// A command's own part: its display less the displays of the preludes it runs after. `None` when
/// the display does not start with them.
fn own_display(
    command: &kubiq_runbook::graph::Command,
    snap: Option<&kubiq_proto::runbook::Snapshot>,
) -> Option<String> {
    let mut rest = command.display.as_str();
    for id in &command.prelude {
        let mut part = snap?.commands.get(id)?.display.clone();
        if !part.ends_with('\n') {
            part.push('\n');
        }
        rest = rest.strip_prefix(part.as_str())?;
    }
    Some(rest.to_string())
}

/// A section's head block in the buffer as it reads now.
fn head_of(text: &str, section: &Section) -> Option<usize> {
    match section {
        Section::Prose(i) => Some(*i),
        Section::Cell(id) => Runbook::parse(text).cell(id).map(|c| c.block),
    }
}

/// Write a structural edit of the buffer. An open editor saves first, so the block indices hold.
fn restructure(
    key: &Key,
    buffer: &Entity<EditorState>,
    section: &Section,
    what: &str,
    f: impl Fn(&str, usize) -> Option<String>,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    if !commit_edit(key, buffer, window, cx) {
        return;
    }
    let text = buffer.read(cx).value().to_string();
    match head_of(&text, section).and_then(|h| f(&text, h)) {
        Some(new) if new != text => buffer.update(cx, |s, cx| s.replace_all(new, window, cx)),
        Some(_) => {}
        None => {
            with_tab(cx, key, |t| {
                t.notice = Some((format!("{what}: not possible here"), true))
            });
        }
    }
}

fn move_section(
    key: &Key,
    buffer: &Entity<EditorState>,
    section: &Section,
    up: bool,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    let dir = if up {
        structure::Direction::Up
    } else {
        structure::Direction::Down
    };
    restructure(
        key,
        buffer,
        section,
        if up { "Move up" } else { "Move down" },
        |text, head| structure::move_section(text, head, dir),
        window,
        cx,
    );
}

fn confirm_delete(
    this: &mut AppState,
    key: &Key,
    buffer: &Entity<EditorState>,
    delete: &Delete,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    match delete {
        Delete::Section(section) => restructure(
            key,
            buffer,
            section,
            "Delete",
            structure::delete_section,
            window,
            cx,
        ),
        // Runs are the host's evidence: an output block deleted in the text comes back.
        Delete::Run { cell, attempt } => this.runbook_delete_runs(key, cell, Some(*attempt), cx),
        Delete::Runs { cell } => this.runbook_delete_runs(key, cell, None, cx),
    }
}

/// A rename moves the cell's evidence too, so the host does it on the saved file.
fn rename_cell(this: &mut AppState, key: &Key, from: &str, to: &str, cx: &mut Context<AppState>) {
    this.runbook_rename_cell(key, from, to, cx);
}

// ── in-place editing ───────────────────────────────────────────────────────────────────────

fn editing(key: &Key, cx: &mut Context<AppState>) -> bool {
    runbooks(cx).tabs.get(key).is_some_and(|t| t.edit.is_some())
}

/// Open an editor on `target`, seeded with `seed`. An editor already open commits first; one that
/// refuses keeps its place and no new one opens.
fn open_edit(
    key: &Key,
    buffer: &Entity<EditorState>,
    target: Target,
    seed: String,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    if editing(key, cx) && !commit_edit(key, buffer, window, cx) {
        return;
    }
    let rows = seed.lines().count().clamp(3, 24);
    let height = rows as f32 * f32::from(window.rem_size()) * 1.25 + 10.;
    let input = cx.new(|cx| {
        TextareaState::new(window, cx)
            .soft_wrap(true)
            .default_value(seed)
    });
    input.update(cx, |s, cx| s.focus(window, cx));
    let (k, b) = (key.clone(), buffer.clone());
    let blur = cx.subscribe_in(
        &input,
        window,
        move |_this: &mut AppState, _s, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Blur) {
                commit_edit(&k, &b, window, cx);
            }
        },
    );
    with_tab(cx, key, |t| {
        t.edit = Some(Edit {
            target,
            input,
            height,
            refused: None,
            _blur: blur,
        })
    });
    cx.notify();
}

/// Write the open editor's text into the buffer. `true` when no editor is left open. A refused
/// write keeps the editor and what was typed.
fn commit_edit(
    key: &Key,
    buffer: &Entity<EditorState>,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> bool {
    let Some(mut open) = with_tab(cx, key, |t| t.edit.take()).flatten() else {
        return true;
    };
    let typed = open.input.read(cx).value().to_string();
    let text = buffer.read(cx).value().to_string();
    match edit::apply(&text, &open.target, &typed) {
        Ok(Some(new)) => buffer.update(cx, |s, cx| s.replace_all(new, window, cx)),
        Ok(None) => {}
        Err(why) => {
            open.refused = Some(why.to_string());
            with_tab(cx, key, |t| t.edit = Some(open));
            cx.notify();
            return false;
        }
    }
    if let Some(focus) = runbooks(cx).tabs.get(key).and_then(|t| t.focus.clone()) {
        window.focus(&focus, cx);
    }
    cx.notify();
    true
}

/// Close the open editor and write nothing.
fn cancel_edit(key: &Key, window: &mut Window, cx: &mut Context<AppState>) {
    with_tab(cx, key, |t| t.edit = None);
    if let Some(focus) = runbooks(cx).tabs.get(key).and_then(|t| t.focus.clone()) {
        window.focus(&focus, cx);
    }
    cx.notify();
}

/// The open editor: the text field, Save, Cancel, the keys, and why the last save wrote nothing.
/// `label` names what is edited when the row does not say it.
fn editor_view(
    key: &Key,
    buffer: &Entity<EditorState>,
    label: Option<&str>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(open) = runbooks(cx).tabs.get(key).and_then(|t| t.edit.as_ref()) else {
        return div().into_any_element();
    };
    let (input, height, refused) = (open.input.clone(), open.height, open.refused.clone());
    let what = label
        .map(str::to_string)
        .unwrap_or_else(|| match &open.target {
            Target::NewProse { .. } => "New markdown".into(),
            Target::NewCode { .. } => "New cell".into(),
            _ => "Section".into(),
        });
    let entity = cx.entity();
    let (k1, b1) = (key.clone(), buffer.clone());
    let (k2, b2) = (key.clone(), buffer.clone());
    let (k3, k4) = (key.clone(), key.clone());
    let (e1, e2) = (entity.clone(), entity.clone());
    let save = move |_this: &mut AppState, window: &mut Window, cx: &mut Context<AppState>| {
        commit_edit(&k1, &b1, window, cx);
    };
    kit::slab(theme::accent())
        .w_full()
        .pl_2()
        .py_1()
        .gap_1()
        // The cell keys bind over the field (`CellsView > Input`): ⌘⏎ saves here instead of
        // running, Shift-Enter types a newline, and Escape cancels.
        .on_action(cx.listener(move |_this, _: &keys::RunInPlace, window, cx| {
            commit_edit(&k2, &b2, window, cx);
        }))
        .on_action(cx.listener({
            let input = input.clone();
            move |_this, _: &keys::RunAdvance, window, cx| {
                input.update(cx, |s, cx| s.insert("\n", window, cx));
            }
        }))
        .on_action(
            cx.listener(move |_this, _: &keys::CommandMode, window, cx| {
                cancel_edit(&k3, window, cx);
            }),
        )
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(theme::text_muted())
                .child(what),
        )
        .child(
            Textarea::new(&input)
                .h(px(height))
                .appearance(true)
                .bordered(true)
                .font_family(theme::MONO_FONT)
                .text_size(theme::font(Family::Content, Role::Body)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_size(theme::font(Family::Chrome, Role::Label))
                .child(kit::primary_button(
                    eid("rb-edit-save", &key.1),
                    None,
                    "Save",
                    move |_, window, cx| handler(&e1, save.clone())(window, cx),
                ))
                .child(
                    kit::ghost_button(
                        eid("rb-edit-cancel", &key.1),
                        None,
                        "Cancel",
                        move |_, window, cx| {
                            let k = k4.clone();
                            handler(&e2, move |_this, window, cx| cancel_edit(&k, window, cx))(
                                window, cx,
                            )
                        },
                    )
                    // A mouse-down that reaches the tab's focus handle blurs the field, and blur
                    // saves: that would make Cancel a Save.
                    .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                        window.prevent_default()
                    }),
                )
                .child(
                    div()
                        .text_color(theme::text_faint())
                        .child("⌘⏎ save · esc cancel · the tab saves with ⌘S"),
                )
                .when_some(refused, |d, why| {
                    d.child(div().text_color(theme::warning()).child(why))
                }),
        )
        .into_any_element()
}

/// The gate as a two-state switch: what an agent's run request does. A click rewrites the
/// frontmatter's `gate:` line in the buffer.
fn gate_control(
    key: &Key,
    book: &Runbook,
    buffer: &Entity<EditorState>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    // The label says what the host applies: the saved gate. The buffer's, when it differs, is
    // marked not saved, and a click switches the buffer's.
    let pending = book.front.gate.as_deref() == Some(READONLY_AUTO);
    let saved = runbooks(cx)
        .tabs
        .get(key)
        .and_then(|t| t.saved.as_ref())
        .map(|s| s.gate.as_deref() == Some(READONLY_AUTO))
        .unwrap_or(pending);
    let auto = saved;
    let next = if pending { EVERY_CELL } else { READONLY_AUTO };
    let (label, tip) = if auto {
        (
            "Agent runs: read-only cells auto",
            "gate: readonly-auto. An agent's request runs at once only for ready readonly cells a \
             person accepted, with no confirm= and no production value. Every other request asks. \
             A click switches the gate: line in the buffer; it applies when the tab is saved.",
        )
    } else {
        (
            "Agent runs: ask every time",
            "gate: every-cell. Every run an agent asks for waits for a person. A click lets \
             accepted readonly cells run at once: it switches the gate: line in the buffer, and \
             applies when the tab is saved.",
        )
    };
    let label = if pending == saved {
        label.to_string()
    } else {
        format!("{label} · not saved")
    };
    let (entity, b) = (cx.entity(), buffer.clone());
    let enabled = editable_doc(key, cx);
    let control = kit::ghost_button(
        eid("rb-gate", &key.1),
        Some(if auto { IconName::Eye } else { IconName::Bot }),
        label,
        move |_, window, cx| {
            if !enabled {
                return;
            }
            let b = b.clone();
            handler(&entity, move |_this, window, cx| {
                let text = b.read(cx).value().to_string();
                let new = edit::set_gate(&text, next);
                b.update(cx, |s, cx| s.replace_all(new, window, cx));
                cx.notify();
            })(window, cx)
        },
    )
    .when(pending != saved, |b| b.text_color(theme::warning()))
    .when(!enabled, |b| b.opacity(0.5).cursor_default())
    .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(tip).build(window, cx));
    control.into_any_element()
}

/// A host-written `output` block as a box like the chat's tool calls: one header line (a chevron,
/// the cell, the run's facts, the full output) and the excerpt under it while open. The latest
/// run of a cell is open by default; a click on the header opens or shuts it, as view state only.
/// The format's own `collapsed` flag marks an earlier run the host wrote as one summary line.
fn output_block(
    key: &Key,
    i: usize,
    f: &kubiq_runbook::format::Fence,
    open_default: bool,
    can_edit: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let attrs = f.attrs.clone().unwrap_or_default();
    let cell = attrs.get("cell").unwrap_or("?").to_string();
    let mut facts: Vec<String> = attrs
        .pairs
        .iter()
        .filter(|(k, _)| k != "cell" && k != "log" && k != "hash")
        .map(|(k, v)| format!("{k} {v}"))
        .collect();
    facts.extend(attrs.flags.iter().filter(|f| *f != "collapsed").cloned());
    let facts = facts.join(" · ");
    let tone = match (
        attrs.get("exit"),
        attrs.get("verdict"),
        attrs.get("outcome"),
    ) {
        (Some("0"), _, _) | (_, Some("pass"), _) => theme::success(),
        (Some(_), _, _) | (_, Some("fail"), _) => theme::danger(),
        (_, _, Some(_)) => theme::warning(),
        _ => theme::text_muted(),
    };
    let attempt: Option<u64> = attrs.get("attempt").and_then(|a| a.parse().ok());
    let run_key = format!(
        "{cell}:{}",
        attrs
            .get("attempt")
            .or(attrs.get("at"))
            .map_or_else(|| i.to_string(), str::to_string)
    );
    let open = runbooks(cx)
        .tabs
        .get(key)
        .and_then(|t| t.runs_open.get(&run_key).copied())
        .unwrap_or(open_default);
    let has_body = !f.body.trim().is_empty();

    let (entity, k, rk) = (cx.entity(), key.clone(), run_key.clone());
    let mut head = div()
        .id(eid2("rb-run-head", &key.1, i))
        // The chat's tool-box header: one 24px row, Label text, an XSmall chevron.
        .min_h_6()
        .flex()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .hover(|s| s.bg(theme::hover()))
        .child(
            Icon::new(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .with_size(Size::XSmall)
            .text_color(theme::text_faint()),
        )
        .child(
            div()
                .flex_none()
                .font_family(theme::MONO_FONT)
                .text_size(theme::font(Family::Chrome, Role::Label))
                .child(jump_label(
                    key,
                    eid2("rb-run-cell", &key.1, i),
                    &cell,
                    format!("#{cell}"),
                    tone,
                    cx,
                )),
        )
        .child(
            div().flex_1().min_w(px(0.)).child(
                kit::elided(
                    eid2("rb-run-facts", &key.1, i),
                    facts.clone(),
                    theme::text_muted(),
                    theme::font(Family::Chrome, Role::Label),
                )
                .font_family(theme::MONO_FONT),
            ),
        )
        .on_click(move |_, window, cx| {
            let (k, rk) = (k.clone(), rk.clone());
            handler(&entity, move |_this, _w, cx| {
                with_tab(cx, &k, |t| t.runs_open.insert(rk.clone(), !open));
                cx.notify();
            })(window, cx)
        });
    if let Some(attempt) = attempt {
        let (k, c) = (key.clone(), cell.clone());
        head = head.child(button(
            eid2("rb-full", &key.1, i),
            IconName::FileText,
            "Open the full output",
            true,
            cx,
            move |this, _w, _cx| {
                this.runbook_full_output(&k, &c, attempt);
            },
        ));
        if can_edit {
            let (k, c) = (key.clone(), cell.clone());
            head = head.child(button(
                eid2("rb-run-delete", &key.1, i),
                kit::KubiqIcon::ActionDelete,
                "Delete this run",
                true,
                cx,
                move |_this, _w, cx| {
                    with_tab(cx, &k, |t| {
                        t.delete = Some(Delete::Run {
                            cell: c.clone(),
                            attempt,
                        })
                    });
                },
            ));
        }
    }
    // Indented one spacing step: a run belongs to the cell above it, apart from its code. The right
    // edge stays the cell's (a flex child stretches to what the margin leaves).
    let mut block = div()
        .ml_3()
        .pl_2()
        .pr_1()
        .py_1()
        .flex()
        .flex_col()
        .gap_1()
        .bg(theme::surface())
        .border_l_2()
        .border_color(theme::fade(tone, 0.5))
        .child(head);
    if open && has_body {
        block = block.child(output::text_block_with(
            format!("rb-out-{}-{i}", key.1),
            format!("#{cell} — output"),
            facts.clone(),
            f.body.clone(),
            theme::text(),
            true,
        ));
    }
    // The cell's own inset — its edge and its padding — so the box starts where the live tail,
    // drawn inside the cell, does. The edge takes the page's colour: it is spacing, not a mark.
    div()
        .border_l(px(theme::accent_edge()))
        .border_color(theme::pane_bg())
        .pl_2()
        .child(block)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn cell_row(
    key: &Key,
    book: &Runbook,
    cell: &kubiq_runbook::model::Cell,
    file_key: &str,
    buffer: &Entity<EditorState>,
    can_edit: bool,
    editing_code: bool,
    unsaved: bool,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(tab) = runbooks(cx).tabs.get(key) else {
        return div().into_any_element();
    };
    let edit_open = tab.edit.is_some();
    let shut = tab.shut.contains(&cell.id);
    // The buffer's command is not the one the host runs until the tab is saved.
    let not_saved = unsaved
        && tab
            .saved
            .as_ref()
            .is_some_and(|s| s.bodies.get(&cell.id) != Some(&cell.body));
    let snap = tab.snapshot.clone();
    let selected = tab.selected.as_deref() == Some(cell.id.as_str());
    let ring = tab.tails.get(&cell.id).cloned();
    let ask = tab.ask.clone().filter(|(c, _, _)| *c == cell.id);
    let locked = snap.as_ref().and_then(|s| s.status.no_runs().cloned());
    // An open editor may save into the buffer on the click itself (blur saves): no run then.
    let can_act = locked.is_none() && !unsaved && !edit_open;
    let id = cell.id.clone();

    let step = snap.as_ref().and_then(|s| s.states.step(&id)).cloned();
    let check = snap.as_ref().and_then(|s| {
        s.states
            .steps
            .iter()
            .flat_map(|st| st.checks.iter())
            .find(|c| c.cell == id)
            .cloned()
    });
    let command = snap.as_ref().and_then(|s| s.commands.get(&id)).cloned();
    let lints: Vec<String> = snap
        .as_ref()
        .map(|s| {
            s.lints
                .lints
                .iter()
                .filter(|l| l.cell.as_deref() == Some(id.as_str()))
                .map(|l| l.message.clone())
                .collect()
        })
        .unwrap_or_default();
    let running = snap.as_ref().is_some_and(|s| {
        s.attempts
            .iter()
            .any(|a| a.cell == id && a.status == "running")
    });
    let pending: Vec<kubiq_proto::runbook::Pending> = snap
        .as_ref()
        .map(|s| {
            s.pending
                .iter()
                .filter(|p| p.cells.first() == Some(&id))
                .cloned()
                .collect()
        })
        .unwrap_or_default();

    // Title row.
    let kind = match cell.kind {
        CellKind::Step => "step",
        CellKind::Check => "check",
        CellKind::Manual => "manual check",
    };
    let chevron = {
        let (entity, k, c) = (cx.entity(), key.clone(), id.clone());
        div()
            .id(eid2("rb-cell-chevron", &key.1, &id))
            .flex_none()
            .cursor_pointer()
            .child(
                Icon::new(if shut {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .with_size(Size::XSmall)
                .text_color(theme::text_faint()),
            )
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(if shut { "Expand" } else { "Collapse" })
                    .build(window, cx)
            })
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                let (k, c) = (k.clone(), c.clone());
                handler(&entity, move |_this, _w, cx| {
                    with_tab(cx, &k, |t| {
                        if !t.shut.remove(&c) {
                            t.shut.insert(c.clone());
                        }
                    });
                    cx.notify();
                })(window, cx)
            })
    };
    let mut title = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .text_size(theme::font(Family::Chrome, Role::Label))
        .child(chevron)
        .child(
            div()
                .font_family(theme::MONO_FONT)
                .text_color(theme::text())
                .child(format!("#{id}")),
        )
        .child(
            div()
                .text_color(theme::text_muted())
                .child(format!("{kind} · {}", cell.lang)),
        );
    if cell.prelude {
        // Not a step: it runs only inside the cells of its shell family.
        title = title.child(kit::state_chip("prelude", theme::accent(), 0.8));
    } else if let Some(step) = &step {
        let (c, w) = state_chip(step.state);
        title = title.child(kit::state_chip(w, c, 0.8));
        if !step.needs.is_empty() {
            let mut needs = div()
                .flex()
                .gap_1()
                .text_color(theme::text_muted())
                .child("needs");
            for n in &step.needs {
                needs = needs.child(jump_label(
                    key,
                    eid2("rb-needs", &key.1, format!("{id}-{n}")),
                    n,
                    format!("#{n}"),
                    theme::text_muted(),
                    cx,
                ));
            }
            title = title.child(needs);
        }
        if !step.waits_on.is_empty() {
            title = title.child(
                div()
                    .text_color(theme::warning())
                    .child(format!("waits on {}", step.waits_on.join(", "))),
            );
        }
        for c in &step.checks {
            let (col, w) = check_chip(c.state);
            title = title.child(kit::state_chip(format!("{} {w}", c.cell), col, 0.7));
        }
    } else if let Some(check) = &check {
        let (c, w) = check_chip(check.state);
        title = title.child(kit::state_chip(w, c, 0.8));
        if let Some(of) = &cell.check_of {
            title = title.child(
                div()
                    .text_color(theme::text_muted())
                    .child(format!("checks {of}")),
            );
        }
    }
    if let Some(c) = command.as_ref().filter(|c| !c.prelude.is_empty()) {
        let mut after = div()
            .flex()
            .gap_1()
            .text_color(theme::text_muted())
            .child("after");
        for p in &c.prelude {
            after = after.child(jump_label(
                key,
                eid2("rb-after", &key.1, format!("{id}-{p}")),
                p,
                format!("#{p}"),
                theme::text_muted(),
                cx,
            ));
        }
        title = title.child(after);
    }
    if not_saved {
        title = title.child(kit::badge("not saved", theme::warning()));
    }
    if cell.readonly {
        title = title.child(kit::badge("readonly", theme::text_muted()));
    }
    if let Some(c) = &cell.confirm {
        let label = format!("confirm: {c}");
        title = title.child(kit::badge(&label, theme::warning()));
    }
    title = title.child(div().flex_1());

    // Controls.
    let k = key.clone();
    if can_edit && !editing_code {
        let explicit = book
            .source
            .blocks
            .get(cell.block)
            .and_then(|b| match &b.kind {
                BlockKind::Fence(f) => f.attrs.as_ref().and_then(|a| a.id.clone()),
                BlockKind::Prose => None,
            });
        let target = Target::Code {
            block: cell.block,
            id: explicit,
            original: cell.body.clone(),
        };
        let seed = cell.body.trim_end_matches('\n').to_string();
        let b = buffer.clone();
        title = title.child(button(
            eid2("rb-edit", &key.1, &id),
            kit::KubiqIcon::ActionEdit,
            "Edit the command (a saved edit needs a new approval)",
            true,
            cx,
            move |_this, window, cx| {
                open_edit(&k, &b, target.clone(), seed.clone(), window, cx);
            },
        ));
    }
    let k = key.clone();
    if cell.kind != CellKind::Manual && !cell.prelude {
        let (k1, c1) = (k.clone(), id.clone());
        let confirm = cell.confirm.clone();
        title = title.child(button(
            eid2("rb-run", &key.1, &id),
            IconName::Play,
            "Run (Ctrl-Enter)",
            can_act && !running,
            cx,
            move |this, _w, cx| {
                let confirm = confirm.clone();
                this.runbook_run(
                    &k1,
                    std::slice::from_ref(&c1),
                    None,
                    &move |_| confirm.clone(),
                    cx,
                );
            },
        ));
        if running {
            let (k1, c1) = (k.clone(), id.clone());
            title = title.child(button(
                eid2("rb-stop", &key.1, &id),
                IconName::CircleX,
                "Stop (I, I)",
                true,
                cx,
                move |this, _w, _cx| {
                    this.runbook_send(&k1, RunbookRequest::Stop { cell: c1.clone() });
                },
            ));
        }
    }
    let ask_button = |what: Ask, icon: IconName, tip: &'static str, cx: &mut Context<AppState>| {
        let (k1, c1) = (k.clone(), id.clone());
        button(
            eid2("rb-ask", &key.1, format!("{id}-{what:?}")),
            icon,
            tip,
            can_act,
            cx,
            move |_this, window, cx| {
                let f = cx.new(|cx| {
                    InputState::new(window, cx).placeholder(match what {
                        Ask::Pass | Ask::Fail => "Note (optional)",
                        _ => "Why",
                    })
                });
                with_tab(cx, &k1, |t| t.ask = Some((c1.clone(), what, f)));
            },
        )
    };
    match cell.kind {
        CellKind::Step if cell.prelude => {}
        CellKind::Step => {
            title = title.child(ask_button(
                Ask::Skip,
                IconName::Ban,
                "Skip, with a reason",
                cx,
            ));
            if step
                .as_ref()
                .is_some_and(|s| !s.state.satisfies() && s.runs > 0)
            {
                title = title.child(ask_button(
                    Ask::Override,
                    IconName::TriangleAlert,
                    "Override: count it done, with a reason",
                    cx,
                ));
            }
        }
        CellKind::Manual => {
            let eligible = check
                .as_ref()
                .is_some_and(|c| c.state != CheckState::Waiting);
            if eligible {
                title = title.child(ask_button(
                    Ask::Pass,
                    IconName::Check,
                    "Pass, with a note",
                    cx,
                ));
                title = title.child(ask_button(
                    Ask::Fail,
                    IconName::Close,
                    "Fail, with a note",
                    cx,
                ));
            }
        }
        CellKind::Check => {}
    }
    if cell.readonly
        && cell.kind != CellKind::Manual
        && !cell.prelude
        && book.front.gate.as_deref() == Some("readonly-auto")
    {
        title = title.child(ask_button(
            Ask::AcceptReadonly,
            IconName::Eye,
            "Accept as readonly: agents may run it under readonly-auto",
            cx,
        ));
    }
    if cell.kind != CellKind::Manual {
        let resolved = command.as_ref().map(|c| c.shell.clone());
        title = title.child(shell_control(key, cell, resolved.as_deref(), can_edit, cx));
    }
    if can_edit {
        title = title.child(more_button(
            key,
            Section::Cell(id.clone()),
            eid2("rb-cell-more", &key.1, &id),
            cx,
        ));
    }

    // The command: what will run, secrets masked.
    // An edit not yet saved shows the buffer's text: the host's still has the saved one.
    // The host's display carries the preludes' text first: the row shows the cell's own part.
    let shown = match &command {
        Some(c) if !not_saved => own_display(c, snap.as_ref()).unwrap_or_else(|| cell.body.clone()),
        _ => cell.body.clone(),
    };
    let facts = match &command {
        _ if not_saved => "not saved: the host runs the saved command until ⌘S".to_string(),
        Some(c) => format!("{} · hash {}", c.shell, c.hash),
        None => String::new(),
    };
    let mut body = div().flex().flex_col().gap_1().w_full().child(title);
    for lint in lints {
        body = body.child(
            div()
                .text_color(theme::danger())
                .text_size(theme::font(Family::Content, Role::Meta))
                .child(lint),
        );
    }
    body = if editing_code {
        body.child(editor_view(key, buffer, Some("Command"), cx))
    } else if shut {
        body
    } else {
        body.child(
            div()
                .w_full()
                .font_family(theme::MONO_FONT)
                .child(output::text_block_with(
                    format!("rb-cmd-{}-{id}", key.1),
                    format!("#{id}"),
                    facts,
                    shown,
                    theme::text(),
                    true,
                )),
        )
    };

    // An agent's request, as a bar.
    for p in pending {
        let changed = p.cells.iter().any(|c| {
            snap.as_ref()
                .and_then(|s| s.commands.get(c))
                .is_some_and(|cmd| p.hashes.get(c) != Some(&cmd.hash))
        });
        let what = match p.kind {
            kubiq_proto::runbook::PendingKind::Run => "run",
            kubiq_proto::runbook::PendingKind::Check => "judge",
        };
        let mut text = format!(
            "{} asks to {what} {}: {}",
            p.by,
            p.cells
                .iter()
                .map(|c| format!("#{c}"))
                .collect::<Vec<_>>()
                .join(", "),
            p.why
        );
        if changed {
            text.push_str(" — the command changed since it was asked; review it");
        }
        let (k1, cells, req) = (key.clone(), p.cells.clone(), p.id);
        let (k2, fk) = (key.clone(), file_key.to_string());
        let (k3, req3, cells3, kind3) = (key.clone(), p.id, p.cells.clone(), p.kind);
        let confirms: Vec<(String, Option<String>)> = p
            .cells
            .iter()
            .map(|c| (c.clone(), book.cell(c).and_then(|x| x.confirm.clone())))
            .collect();
        let mut bar = div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_1().child(text));
        if p.kind == kubiq_proto::runbook::PendingKind::Run {
            bar = bar.child(button(
                eid2("rb-req-run", &key.1, p.id),
                IconName::Play,
                "Run what is shown",
                can_act,
                cx,
                move |this, _w, cx| {
                    let confirms = confirms.clone();
                    let lookup = move |c: &str| {
                        confirms
                            .iter()
                            .find(|(x, _)| x == c)
                            .and_then(|(_, t)| t.clone())
                    };
                    this.runbook_run(&k1, &cells, Some(req), &lookup, cx);
                },
            ));
        }
        bar = bar
            .child(button(
                eid2("rb-req-edit", &key.1, p.id),
                IconName::FileText,
                "Edit the cell first (Source)",
                true,
                cx,
                move |this, _w, cx| {
                    this.set_view_layout(&fk, ViewLayout::Source, cx);
                    let _ = &k2;
                },
            ))
            .child(button(
                eid2("rb-req-skip", &key.1, p.id),
                IconName::Ban,
                "Skip: set the request aside",
                true,
                cx,
                move |this, _w, _cx| {
                    if kind3 == kubiq_proto::runbook::PendingKind::Run && cells3.len() == 1 {
                        this.runbook_send(
                            &k3,
                            RunbookRequest::Skip {
                                cell: cells3[0].clone(),
                                reason: "skipped the agent's request".into(),
                            },
                        );
                    }
                    this.runbook_send(&k3, RunbookRequest::Dismiss { request: req3 });
                },
            ));
        body = body.child(
            kit::slab(theme::agent_controlled())
                .w_full()
                .px_2()
                .py_1()
                .bg(theme::agent_controlled_soft())
                .text_size(theme::font(Family::Chrome, Role::Body))
                .child(bar),
        );
    }

    // The reason or note field.
    if let Some((_, what, field)) = ask {
        let (entity, k1, c1, f1) = (cx.entity(), key.clone(), id.clone(), field.clone());
        let k2 = key.clone();
        let label = match what {
            Ask::Skip => "Skip",
            Ask::Override => "Override",
            Ask::Pass => "Pass",
            Ask::Fail => "Fail",
            Ask::AcceptReadonly => "Accept",
        };
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(320.)).child(Input::new(&field)))
                .child(kit::primary_button(
                    eid2("rb-ask-go", &key.1, &id),
                    None,
                    label,
                    move |_, window, cx| {
                        let (k1, c1, f1) = (k1.clone(), c1.clone(), f1.clone());
                        handler(&entity, move |this, _w, cx| {
                            let text = f1.read(cx).value().to_string();
                            let cell = c1.clone();
                            let request = match what {
                                Ask::Skip => RunbookRequest::Skip { cell, reason: text },
                                Ask::Override => RunbookRequest::Override { cell, reason: text },
                                Ask::Pass => RunbookRequest::Verdict {
                                    cell,
                                    pass: true,
                                    note: text,
                                },
                                Ask::Fail => RunbookRequest::Verdict {
                                    cell,
                                    pass: false,
                                    note: text,
                                },
                                // The hash of the command on screen: the host refuses if it moved.
                                Ask::AcceptReadonly => {
                                    let hash = runbooks(cx)
                                        .tabs
                                        .get(&k1)
                                        .and_then(|t| t.snapshot.as_ref())
                                        .and_then(|s| s.commands.get(&cell))
                                        .map(|c| c.hash.clone())
                                        .unwrap_or_default();
                                    RunbookRequest::AcceptReadonly {
                                        cell,
                                        reason: text,
                                        hash,
                                    }
                                }
                            };
                            this.runbook_send(&k1, request);
                            with_tab(cx, &k1, |t| t.ask = None);
                            cx.notify();
                        })(window, cx)
                    },
                ))
                .child(button(
                    eid2("rb-ask-x", &key.1, &id),
                    IconName::Close,
                    "Cancel",
                    true,
                    cx,
                    move |_this, _w, cx| {
                        with_tab(cx, &k2, |t| t.ask = None);
                    },
                )),
        );
        let _ = window;
    }

    // The live tail: fixed height, the newest lines, what was skipped.
    if let Some(ring) = ring.filter(|_| running && !shut) {
        // The editor's mono size and the code line height: TAIL_LINES lines exactly.
        let size = theme::font(Family::Content, Role::Body);
        let line = f32::from(size) * theme::MD_CODE_LINE_HEIGHT;
        let mut tail = div()
            .ml_3()
            .h(px(line * crate::state::runbook::TAIL_LINES as f32))
            .overflow_hidden()
            .bg(theme::app_bg())
            .px_2()
            .font_family(theme::MONO_FONT)
            .text_size(size)
            .line_height(px(line))
            .flex()
            .flex_col()
            .justify_end();
        if ring.skipped > 0 {
            tail = tail.child(
                div()
                    .text_color(theme::text_faint())
                    .child(format!("… {} lines skipped", ring.skipped)),
            );
        }
        for line in ring.lines {
            tail = tail.child(div().text_color(theme::text()).child(line));
        }
        body = body.child(tail);
    }

    let (entity, k1, c1) = (cx.entity(), key.clone(), id.clone());
    let edge = if selected {
        theme::accent()
    } else {
        theme::border()
    };
    kit::slab(edge)
        .id(eid2("rb-row", &key.1, &id))
        .w_full()
        .pl_2()
        .py_1()
        .when(selected, |d| d.bg(theme::hover()))
        .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
            let (k1, c1) = (k1.clone(), c1.clone());
            handler(&entity, move |_this, _w, cx| {
                with_tab(cx, &k1, |t| t.selected = Some(c1.clone()));
                cx.notify();
            })(window, cx)
        })
        .child(body)
        .into_any_element()
}

// ── keys ───────────────────────────────────────────────────────────────────────────────────

fn actions(
    root: gpui::Stateful<gpui::Div>,
    key: &Key,
    book: &Runbook,
    buffer: &Entity<EditorState>,
    file_key: &str,
    cx: &mut Context<AppState>,
) -> gpui::Stateful<gpui::Div> {
    // ⌘S: an open editor's text goes into the buffer first, then the tab saves.
    let (k_save, b_save, f_save) = (key.clone(), buffer.clone(), file_key.to_string());
    let ids: Vec<String> = book.cells.iter().map(|c| c.id.clone()).collect();
    let confirms: Vec<(String, Option<String>)> = book
        .cells
        .iter()
        .map(|c| (c.id.clone(), c.confirm.clone()))
        .collect();
    // A prelude never runs on its own: the run keys skip it, as its row has no Run.
    let preludes: Vec<String> = book
        .cells
        .iter()
        .filter(|c| c.prelude)
        .map(|c| c.id.clone())
        .collect();
    let run = {
        let (k, confirms) = (key.clone(), confirms.clone());
        move |this: &mut AppState, cx: &mut Context<AppState>| {
            let Some(cell) = runbooks(cx).tabs.get(&k).and_then(|t| t.selected.clone()) else {
                return;
            };
            if preludes.contains(&cell) {
                return;
            }
            // An agent's request on the cell is what this run answers.
            let request = runbooks(cx)
                .tabs
                .get(&k)
                .and_then(|t| t.snapshot.as_ref())
                .and_then(|s| {
                    s.pending
                        .iter()
                        .find(|p| p.cells.contains(&cell))
                        .map(|p| p.id)
                });
            let lookup = |c: &str| {
                confirms
                    .iter()
                    .find(|(x, _)| x == c)
                    .and_then(|(_, t)| t.clone())
            };
            this.runbook_run(&k, std::slice::from_ref(&cell), request, &lookup, cx);
        }
    };
    let run = Rc::new(run);
    let (r1, r2) = (run.clone(), run.clone());
    let move_sel = {
        let (k, ids) = (key.clone(), ids.clone());
        move |cx: &mut Context<AppState>, step: isize| {
            with_tab(cx, &k, |t| {
                let at = t
                    .selected
                    .as_ref()
                    .and_then(|s| ids.iter().position(|i| i == s));
                let next = match at {
                    Some(n) => {
                        (n as isize + step).clamp(0, ids.len().saturating_sub(1) as isize) as usize
                    }
                    None => 0,
                };
                t.selected = ids.get(next).cloned();
            });
            cx.notify();
        }
    };
    let move_sel = Rc::new(move_sel);
    let (m1, m2) = (move_sel.clone(), move_sel.clone());
    let (k_stop, k_zoom) = (key.clone(), key.clone());
    root.on_action(cx.listener(move |this, _: &keys::RunAdvance, _w, cx| {
        r1(this, cx);
        m1(cx, 1);
    }))
    .on_action(cx.listener(move |this, _: &keys::RunInPlace, _w, cx| r2(this, cx)))
    .on_action(cx.listener(move |_this, _: &keys::SelectNext, _w, cx| m2(cx, 1)))
    .on_action(cx.listener(move |_this, _: &keys::SelectPrev, _w, cx| move_sel(cx, -1)))
    .on_action(cx.listener(move |this, _: &keys::InterruptChord, _w, cx| {
        let second = with_tab(cx, &k_stop, |t| {
            let second = t.chord == Some('i');
            t.chord = if second { None } else { Some('i') };
            second
        });
        if second == Some(true)
            && let Some(cell) = runbooks(cx)
                .tabs
                .get(&k_stop)
                .and_then(|t| t.selected.clone())
        {
            this.runbook_send(&k_stop, RunbookRequest::Stop { cell });
        }
    }))
    .on_action(cx.listener(move |_this, _: &keys::ZoomCell, _w, cx| {
        let Some(tab) = runbooks(cx).tabs.get(&k_zoom) else {
            return;
        };
        let Some(cell) = tab.selected.clone() else {
            return;
        };
        let shown = tab
            .snapshot
            .as_ref()
            .and_then(|s| s.commands.get(&cell))
            .map(|c| (c.display.clone(), format!("{} · hash {}", c.shell, c.hash)));
        if let Some((text, facts)) = shown {
            cells::zoom::open_text(cx, format!("#{cell}"), facts, text, None);
        }
    }))
    .on_action(cx.listener(move |this, _: &keys::SaveCells, window, cx| {
        commit_edit(&k_save, &b_save, window, cx);
        this.save_file(&f_save, window, cx);
    }))
    // The prose's text selections, as in the Markdown view: a press drops them (before the block
    // under the pointer starts its own), ⌘C copies one, Escape closes the zoom.
    .capture_any_mouse_down({
        let k = key.clone();
        cx.listener(move |_this, _, _w, cx| {
            let cleared = md_tab(cx, &k)
                .selections
                .values()
                .fold(false, |any, s| s.clear() || any);
            if cleared {
                cx.notify();
            }
        })
    })
    .on_key_down({
        let k = key.clone();
        cx.listener(move |_this, event: &gpui::KeyDownEvent, _w, cx| {
            let key = event.keystroke.key.as_str();
            let tab = md_tab(cx, &k);
            if key == "escape" && tab.zoom.is_some() {
                tab.zoom = None;
                cx.stop_propagation();
                cx.notify();
            } else if key == "c" && event.keystroke.modifiers.secondary() {
                let selections: Vec<Selection> = tab.selections.values().cloned().collect();
                if selections.iter().any(|s| s.copy(cx)) {
                    cx.stop_propagation();
                }
            }
        })
    })
}
