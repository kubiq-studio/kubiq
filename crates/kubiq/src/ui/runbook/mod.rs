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
//! **Preview edits the buffer in place** (`kubiq_runbook::edit`): a prose section or a cell's
//! command swaps for a text field (double click, or the edit icon), and `+ Markdown` / `+ Code`
//! after a section opens one for a new block. Save (⌘⏎, or leaving the field) writes the buffer,
//! which turns the tab dirty; Escape writes nothing. The field keeps its own text until then, so a
//! live reload never clobbers it: the save finds its block again by that block's text, and refuses
//! when the block changed. The header's gate switch rewrites the frontmatter's `gate:` line. An
//! output block opens and shuts like a chat tool box — view state, never written.

use std::rc::Rc;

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

use crate::app::AppState;
use crate::ext::viewer::{self, Claim, ViewerCtx, ViewerSpec};
use crate::ext::{Registry, ids};
use crate::state::editor::{FileLanguage, ViewLayout};
use crate::state::runbook::{Ask, Edit, Key, Saved, Tab, runbooks};
use crate::theme::{self, Family, Role};
use crate::ui::cells::{self, keys, output};
use crate::ui::{eid, eid2, handler, kit};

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
    let body = body(
        &key,
        &text,
        &book,
        &file_key,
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
    buffer: &Entity<EditorState>,
    unsaved: bool,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let can_edit = editable_doc(key, cx);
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
                        rows.push(prose_row(key, i, piece, can_edit, buffer, cx));
                    }
                }
                BlockKind::Fence(f) if f.lang == OUTPUT => {
                    let open_default = latest
                        .get(f.attrs.as_ref().and_then(|a| a.get("cell")).unwrap_or(""))
                        .is_none_or(|l| *l == i);
                    rows.push(output_block(key, i, f, open_default, cx));
                }
                BlockKind::Fence(_) => match book.cells.iter().find(|c| c.block == i) {
                    Some(cell) => {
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
                    None => rows.push(prose_row(key, i, piece, can_edit, buffer, cx)),
                },
            }
        }
        // The end of a section: the next block that is not blank is not one of its outputs.
        let next = blocks[i + 1..].iter().find(|b| !is_blank(text, b));
        let ends = !is_blank(text, block) && next.is_none_or(|b| !is_output(b));
        if let (true, Some(h)) = (ends, head) {
            if place == Some(Place::After(h)) {
                rows.push(editor_view(key, buffer, None, cx));
            } else if can_edit {
                rows.push(inserter(key, i, Some(h), next.is_none(), buffer, cx));
            }
        }
    }
    if place == Some(Place::End) {
        rows.push(editor_view(key, buffer, None, cx));
    } else if can_edit && head.is_none() {
        rows.push(inserter(key, usize::MAX, None, true, buffer, cx));
    }
    div()
        .id(eid("rb-body", &key.1))
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .px_3()
        .py_2()
        .flex()
        .flex_col()
        .gap_2()
        .children(rows)
        .into_any_element()
}

/// A prose block (or an example fence) drawn as markdown. The edit icon (shown on hover) swaps it
/// for an editor of its text. A double click stays the markdown's own: it selects a word.
fn prose_row(
    key: &Key,
    i: usize,
    piece: &str,
    can_edit: bool,
    buffer: &Entity<EditorState>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let rendered = output::markdown_block(format!("rb-prose-{}-{i}", key.1), piece.to_string());
    if !can_edit {
        return rendered;
    }
    let open = {
        let (k, b) = (key.clone(), buffer.clone());
        move |_this: &mut AppState, window: &mut Window, cx: &mut Context<AppState>| {
            let text = b.read(cx).value().to_string();
            if let Some(anchor) = Anchor::new(&text, i) {
                let seed = edit::editable(&anchor.original).to_string();
                open_edit(&k, &b, Target::Block(anchor), seed, window, cx);
            }
        }
    };
    let pencil = button(
        eid2("rb-prose-edit", &key.1, i),
        kit::KubiqIcon::ActionEdit,
        "Edit this section",
        true,
        cx,
        open,
    );
    div()
        .id(eid2("rb-prose", &key.1, i))
        .w_full()
        .flex()
        .items_start()
        .gap_1()
        .child(div().flex_1().min_w(px(0.)).child(rendered))
        .child(div().opacity(0.).hover(|s| s.opacity(1.)).child(pencil))
        .into_any_element()
}

/// `+ Markdown` and `+ Code` after a section: each opens an editor for a new block there. Faint
/// until hovered, except at the end of the document.
fn inserter(
    key: &Key,
    i: usize,
    head: Option<usize>,
    last: bool,
    buffer: &Entity<EditorState>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let add = |what: &'static str, code: bool, cx: &mut Context<AppState>| {
        let (entity, k, b) = (cx.entity(), key.clone(), buffer.clone());
        kit::ghost_button(
            eid2("rb-add", &key.1, format!("{what}-{i}")),
            Some(IconName::Plus),
            what,
            move |_, window, cx| {
                let (k, b) = (k.clone(), b.clone());
                handler(&entity, move |_this, window, cx| {
                    // Anchored on the section's head as the buffer reads now.
                    let text = b.read(cx).value().to_string();
                    let after = head.and_then(|h| Anchor::new(&text, h));
                    let target = if code {
                        // A bare fence: the target's default shell, on any OS.
                        Target::NewCode {
                            after,
                            lang: String::new(),
                        }
                    } else {
                        Target::NewProse { after }
                    };
                    open_edit(&k, &b, target, String::new(), window, cx);
                })(window, cx)
            },
        )
        .into_any_element()
    };
    let md = add("Markdown", false, cx);
    let code = add("Code", true, cx);
    div()
        .id(eid2("rb-insert", &key.1, i))
        .flex()
        .items_center()
        .gap_1()
        .when(!last, |d| d.opacity(0.).hover(|s| s.opacity(1.)))
        .child(md)
        .child(code)
        .into_any_element()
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
        .min_h(px(24.))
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
                .text_size(theme::font(Family::Content, Role::Label))
                .text_color(tone)
                .child(format!("#{cell}")),
        )
        .child(
            div().flex_1().min_w(px(0.)).child(
                kit::elided(
                    eid2("rb-run-facts", &key.1, i),
                    facts.clone(),
                    theme::text_muted(),
                    theme::font(Family::Content, Role::Meta),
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
    }
    let mut block = div()
        .w_full()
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
        block = block.child(output::text_block(
            format!("rb-out-{}-{i}", key.1),
            format!("#{cell} — output"),
            facts.clone(),
            f.body.clone(),
            theme::text(),
        ));
    }
    block.into_any_element()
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
    let mut title = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .text_size(theme::font(Family::Content, Role::Label))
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
    if let Some(step) = &step {
        let (c, w) = state_chip(step.state);
        title = title.child(kit::state_chip(w, c, 0.8));
        if !step.needs.is_empty() {
            title = title.child(
                div()
                    .text_color(theme::text_muted())
                    .child(format!("needs {}", step.needs.join(", "))),
            );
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
    if cell.kind != CellKind::Manual {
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
        && book.front.gate.as_deref() == Some("readonly-auto")
    {
        title = title.child(ask_button(
            Ask::AcceptReadonly,
            IconName::Eye,
            "Accept as readonly: agents may run it under readonly-auto",
            cx,
        ));
    }

    // The command: what will run, secrets masked.
    // An edit not yet saved shows the buffer's text: the host's still has the saved one.
    let shown = match &command {
        Some(c) if !not_saved => c.display.clone(),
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
    } else {
        body.child(
            div()
                .w_full()
                .bg(theme::surface())
                .border_1()
                .border_color(theme::border())
                .px_2()
                .font_family(theme::MONO_FONT)
                .child(output::text_block(
                    format!("rb-cmd-{}-{id}", key.1),
                    format!("#{id}"),
                    facts,
                    shown,
                    theme::text(),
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
                .text_size(theme::font(Family::Content, Role::Body))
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
    if let Some(ring) = ring.filter(|_| running) {
        let mut tail = div()
            .w_full()
            .h(px(15. * 16.))
            .overflow_hidden()
            .bg(theme::app_bg())
            .px_2()
            .font_family(theme::MONO_FONT)
            .text_size(theme::font(Family::Content, Role::Dense))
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
    let run = {
        let (k, confirms) = (key.clone(), confirms.clone());
        move |this: &mut AppState, cx: &mut Context<AppState>| {
            let Some(cell) = runbooks(cx).tabs.get(&k).and_then(|t| t.selected.clone()) else {
                return;
            };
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
}
