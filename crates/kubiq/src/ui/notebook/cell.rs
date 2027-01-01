//! A cell's row: a code or raw cell as one box — its header line, its source, its results — and a
//! markdown cell as a prose section, as the runbook draws both.

use kubiq_md::Document;

use super::*;
use crate::ui::cells::find::{Spot, find_marks};
use crate::ui::mdview::blocks::Metrics;

/// How far the pointer may move between press and release for a click in the source to open the
/// editor: a longer way is a text selection.
const STILL: f32 = 4.;

#[allow(clippy::too_many_arguments)]
pub(super) fn cell_row(
    app: &AppState,
    key: &Key,
    n: usize,
    cell: &Rc<Held>,
    doc: Option<Rc<Document>>,
    metrics: &Metrics,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    match doc {
        Some(doc) => markdown_row(key, n, cell, doc, metrics, cx),
        None => code_row(app, key, n, cell, window, cx),
    }
}

/// What the row reads from the window's view.
struct Shows {
    selected: bool,
    result: Option<usize>,
    shut: bool,
    hidden: bool,
    editing: bool,
    menu: bool,
}

fn shows(key: &Key, cell: &str, cx: &mut Context<AppState>) -> Shows {
    let v = view(cx, key);
    let selected = v.selected.as_deref() == Some(cell);
    Shows {
        selected,
        result: v.result.filter(|_| selected),
        shut: v.is_shut(cell),
        hidden: v.outputs_shut.contains(cell),
        editing: v.edit.as_ref().is_some_and(|e| e.cell == cell),
        menu: matches!(&v.menu, Some((Menu::Cell(c), _)) if c == cell),
    }
}

/// The `⋯` of a cell: selects it and opens its menu where the pointer went down.
fn more(key: &Key, cell: &str, cx: &mut Context<AppState>) -> AnyElement {
    let (k, c) = (key.clone(), cell.to_string());
    frame::more_button(eid2("nb-more", &key.1, cell), cx, move |at, cx| {
        let v = view(cx, &k);
        v.select(&c);
        v.menu = Some((Menu::Cell(c.clone()), at));
    })
}

fn edit_button(key: &Key, cell: &str, tip: &'static str, cx: &mut Context<AppState>) -> AnyElement {
    let (k, c) = (key.clone(), cell.to_string());
    button(
        eid2("nb-edit", &key.1, cell),
        kit::KubiqIcon::ActionEdit,
        tip,
        true,
        cx,
        move |this, window, cx| editing::open(this, &k, &c, None, window, cx),
    )
}

fn chevron(key: &Key, cell: &str, shut: bool, cx: &mut Context<AppState>) -> AnyElement {
    let (k, c) = (key.clone(), cell.to_string());
    frame::chevron(eid2("nb-chevron", &key.1, cell), shut, cx, move |cx| {
        let v = view(cx, &k);
        View::flip(&mut v.shut, c.clone());
        v.serial += 1;
    })
}

/// `#4`, the cell's place, with its id in the tooltip.
fn place(key: &Key, n: usize, cell: &str) -> AnyElement {
    let tip = format!("Cell {cell}");
    div()
        .id(eid2("nb-place", &key.1, cell))
        .flex_none()
        .font_family(theme::MONO_FONT)
        .text_color(theme::text_muted())
        .child(format!("#{}", n + 1))
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
        .into_any_element()
}

/// A faint one-line summary of a cell that is collapsed.
fn summary(key: &Key, cell: &str, text: String) -> AnyElement {
    div()
        .flex_1()
        .min_w(px(0.))
        .child(
            kit::elided(
                eid2("nb-summary", &key.1, cell),
                text,
                theme::text_muted(),
                theme::font(Family::Chrome, Role::Label),
            )
            .font_family(theme::MONO_FONT),
        )
        .into_any_element()
}

fn markdown_row(
    key: &Key,
    n: usize,
    cell: &Rc<Held>,
    doc: Rc<Document>,
    metrics: &Metrics,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let id = cell.id.clone();
    let s = shows(key, &id, cx);
    if s.editing {
        let title = frame::title_row()
            .child(div().text_color(theme::text_muted()).child("Markdown"))
            .child(place(key, n, &id))
            .child(div().flex_1())
            .child(more(key, &id, cx));
        let body = div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(title)
            .child(editing::editor_view(key, cx))
            .into_any_element();
        return select_box(key, &id, s.selected, false, body, cx);
    }
    if s.shut {
        let first = cell
            .source
            .lines()
            .map(|l| l.trim_start_matches('#').trim())
            .find(|l| !l.is_empty())
            .unwrap_or("Empty markdown cell")
            .to_string();
        let title = frame::title_row()
            .child(chevron(key, &id, true, cx))
            .child(place(key, n, &id))
            .child(summary(key, &id, first))
            .child(more(key, &id, cx));
        return select_box(
            key,
            &id,
            s.selected,
            s.selected,
            title.into_any_element(),
            cx,
        );
    }
    let rendered = if cell.source.trim().is_empty() {
        div()
            .py_1()
            .text_color(theme::text_faint())
            .text_size(theme::font(Family::Content, Role::Body))
            .child("Empty markdown cell: double-click to edit")
            .into_any_element()
    } else {
        cells::page::section(key, section_of(&id), doc, metrics, cx)
    };
    let edit = edit_button(key, &id, "Edit this section (Enter)", cx);
    let more = more(key, &id, cx);
    let edge = s.selected.then(theme::accent);
    let (k1, c1, k2, c2) = (key.clone(), id.clone(), key.clone(), id.clone());
    let (e1, e2) = (cx.entity(), cx.entity());
    frame::prose_row(
        eid2("nb-prose", &key.1, &id),
        edge,
        s.menu || s.selected,
        rendered,
        vec![edit, more],
    )
    .when(s.selected, |d| d.bg(theme::hover()))
    .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
        let (k, c) = (k1.clone(), c1.clone());
        handler(&e1, move |_this, _w, cx| {
            view(cx, &k).select(&c);
            cx.notify();
        })(window, cx)
    })
    .on_click(move |event, window, cx| {
        if event.click_count() < 2 {
            return;
        }
        let (k, c) = (k2.clone(), c2.clone());
        handler(&e2, move |this, window, cx| {
            editing::open(this, &k, &c, None, window, cx)
        })(window, cx)
    })
    .into_any_element()
}

/// [`frame::cell_box`], selecting the cell on a press.
fn select_box(
    key: &Key,
    id: &str,
    selected: bool,
    on_cell: bool,
    body: AnyElement,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let (k, c) = (key.clone(), id.to_string());
    frame::cell_box(
        eid2("nb-row", &key.1, id),
        selected,
        on_cell,
        body,
        cx,
        move |cx| view(cx, &k).select(&c),
    )
}

fn code_row(
    app: &AppState,
    key: &Key,
    n: usize,
    cell: &Rc<Held>,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let id = cell.id.clone();
    let s = shows(key, &id, cx);
    let Some((state, agent)) = with_tab(cx, key, |t| {
        let agent = t.runs.get(&id).and_then(|r| r.agent.clone());
        (t.run_state(cell), agent)
    }) else {
        return div().into_any_element();
    };
    let code = cell.kind == CellKind::Code;
    let on_cell = s.selected && s.result.is_none() && !s.editing;

    let mut title = frame::title_row().child(chevron(key, &id, s.shut, cx));
    if code {
        let count = match (cell.execution_count, state) {
            (_, RunState::Queued | RunState::Running) => "[*]".to_string(),
            (Some(n), _) => format!("[{n}]"),
            (None, _) => "[ ]".to_string(),
        };
        title = title.child(
            div()
                .flex_none()
                .font_family(theme::MONO_FONT)
                .text_color(theme::text())
                .child(count),
        );
        if state != RunState::Idle {
            let (colour, word) = cells::run_chip(state);
            title = title.child(kit::state_chip(word, colour, 0.8));
        }
    } else {
        title = title.child(div().text_color(theme::text()).child("Raw"));
    }
    title = title.child(place(key, n, &id));
    if let Some(agent) = agent {
        let name = cells::agent::named(app, &agent, cx);
        title = title.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .text_color(theme::agent_controlled())
                .child(
                    gpui_component::Sizable::with_size(
                        gpui_component::Icon::new(IconName::Bot),
                        gpui_component::Size::XSmall,
                    )
                    .text_color(theme::agent_controlled()),
                )
                .child(name),
        );
    }
    if s.shut {
        let first = cell.source.lines().find(|l| !l.trim().is_empty());
        let mut text = first.unwrap_or("empty").trim().to_string();
        match cell.outputs.len() {
            0 => {}
            1 => text.push_str("  \u{b7}  1 output"),
            n => text.push_str(&format!("  \u{b7}  {n} outputs")),
        }
        title = title.child(summary(key, &id, text));
    } else {
        title = title.child(div().flex_1());
    }
    if !s.editing {
        title = title.child(edit_button(key, &id, "Edit the cell (Enter)", cx));
    }
    if code {
        title = title.child(run_button(key, &id, state, cx));
    }
    title = title.child(more(key, &id, cx));
    if s.shut {
        return select_box(key, &id, s.selected, on_cell, title.into_any_element(), cx);
    }

    let mut body = div().flex().flex_col().gap_1().w_full().child(title);
    body = body.child(if s.editing {
        editing::editor_view(key, cx)
    } else {
        source(key, cell, n, cx)
    });
    if !cell.outputs.is_empty() {
        if s.hidden {
            body = body.child(hidden(key, &id, cell.outputs.len(), cx));
        } else {
            for i in 0..cell.outputs.len() {
                body = body.child(result(key, cell, n, i, s.result == Some(i), cx));
            }
        }
    }
    if let Some(field) = stdin(key, &id, window, cx) {
        body = body.child(field);
    }
    if let Some(field) = question(app, key, &id, window, cx) {
        body = body.child(field);
    }
    select_box(key, &id, s.selected, on_cell, body.into_any_element(), cx)
}

/// Run, or Stop for the cell on the kernel.
fn run_button(key: &Key, id: &str, state: RunState, cx: &mut Context<AppState>) -> AnyElement {
    let (k, c) = (key.clone(), id.to_string());
    if state == RunState::Running {
        return button(
            eid2("nb-stop", &key.1, id),
            IconName::CircleX,
            "Stop: interrupt the kernel (I, I)",
            true,
            cx,
            move |this, _w, _cx| this.notebook_send(&k, NotebookRequest::Interrupt),
        );
    }
    button(
        eid2("nb-run", &key.1, id),
        IconName::Play,
        "Run (Ctrl-Enter)",
        state != RunState::Queued,
        cx,
        move |this, _w, cx| this.notebook_run(&k, &c, cx),
    )
}

/// The cell's source as highlighted, selectable code. A click that does not select opens the
/// editor there.
fn source(key: &Key, cell: &Rc<Held>, n: usize, cx: &mut Context<AppState>) -> AnyElement {
    let id = cell.id.clone();
    let language = output::language_name(editing::language(key, cell.kind, cx));
    let marks = find_marks(key, Spot::Source(section_of(&id)), cx);
    let (entity, k, c) = (cx.entity(), key.clone(), id.clone());
    let lines = cell.source.lines().count();
    div()
        .id(eid2("nb-source", &key.1, &id))
        .w_full()
        .child(output::code_block(
            format!("nb-code-{}-{id}", key.1),
            format!("Cell #{}", n + 1),
            format!("source \u{b7} {lines} lines"),
            cell.source.clone(),
            language,
            marks.as_ref(),
        ))
        .on_click(move |event, window, cx| {
            let gpui::ClickEvent::Mouse(click) = event else {
                return;
            };
            let way = click.up.position - click.down.position;
            if f32::from(way.x).abs() > STILL || f32::from(way.y).abs() > STILL {
                return;
            }
            let at = click.up.position;
            let (k, c) = (k.clone(), c.clone());
            handler(&entity, move |this, window, cx| {
                editing::open(this, &k, &c, Some(at), window, cx)
            })(window, cx)
        })
        .into_any_element()
}

/// The line that stands for a cell's outputs while they are hidden.
fn hidden(key: &Key, id: &str, n: usize, cx: &mut Context<AppState>) -> AnyElement {
    let (entity, k, c) = (cx.entity(), key.clone(), id.to_string());
    let text = if n == 1 {
        "1 output hidden (O)".to_string()
    } else {
        format!("{n} outputs hidden (O)")
    };
    div()
        .id(eid2("nb-hidden", &key.1, id))
        .ml_3()
        .px_2()
        .min_h_6()
        .flex()
        .items_center()
        .cursor_pointer()
        .hover(|s| s.bg(theme::hover()))
        .text_size(theme::font(Family::Chrome, Role::Label))
        .text_color(theme::text_faint())
        .child(text)
        .on_click(move |_, window, cx| {
            let (k, c) = (k.clone(), c.clone());
            handler(&entity, move |_this, _w, cx| {
                let v = view(cx, &k);
                v.outputs_shut.remove(&c);
                v.serial += 1;
                cx.notify();
            })(window, cx)
        })
        .into_any_element()
}

/// One output in its box: what it is, how long, and its content while it is open. *Clear* is on
/// the first one and clears them all, because the host holds a cell's outputs as one.
fn result(
    key: &Key,
    cell: &Rc<Held>,
    n: usize,
    i: usize,
    picked: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let id = &cell.id;
    let all = body::facts_of(key, cell, cx);
    let Some(facts) = all.get(i) else {
        return div().into_any_element();
    };
    let open = view(cx, key).result_open(id, i);
    let tone = match facts.tone {
        body::Tone::Plain => theme::text_muted(),
        body::Tone::Warning => theme::warning(),
        body::Tone::Error => theme::danger(),
    };
    let (k, c) = (key.clone(), id.clone());
    let at = format!("{id}-{i}");
    let mut head = frame::result_head(
        eid2("nb-result", &key.1, &at),
        open,
        div().text_color(tone).child(facts.label).into_any_element(),
        (eid2("nb-result-facts", &key.1, &at), facts.facts.clone()),
        cx,
        move |_this, cx| {
            let v = view(cx, &k);
            View::flip(&mut v.results_shut, (c.clone(), i));
            v.serial += 1;
        },
    );
    if i == 0 {
        let (k, c) = (key.clone(), id.clone());
        head = head.child(button(
            eid2("nb-clear", &key.1, id),
            kit::KubiqIcon::ActionDelete,
            "Clear this cell's outputs",
            true,
            cx,
            move |this, _w, cx| {
                this.notebook_edit(
                    &k,
                    vec![CellOp::ClearOutputs {
                        id: Some(c.clone()),
                    }],
                    cx,
                )
            },
        ));
    }
    let mut block = frame::result_box(tone, picked, head);
    if open && let Some(o) = cell.outputs.get(i) {
        let marks = find_marks(key, Spot::Output(section_of(id), i), cx);
        block = block.child(match (marks, &facts.text) {
            // While the find is open, its hits are painted here. The output's own view knows
            // nothing of them.
            (Some(marks), Some(text)) if marks.count(text) > 0 => output::text_block_marked(
                format!("nb-out-{id}-{i}"),
                format!("Cell #{} \u{b7} output {}", n + 1, i + 1),
                facts.facts.clone(),
                text.trim_end_matches('\n').to_string(),
                if facts.tone == body::Tone::Plain {
                    theme::text()
                } else {
                    theme::danger()
                },
                true,
                Some(&marks),
            ),
            _ => outputs::output_view(key, id, i, o, cx),
        });
    }
    block.into_any_element()
}

/// The standard input a running cell waits for.
fn stdin(
    key: &Key,
    id: &str,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let (run, _, text, password) = notebooks(cx)
        .tabs
        .get(key)?
        .prompt
        .clone()
        .filter(|p| p.1 == id)?;
    let held = view(cx, key)
        .prompt_field
        .clone()
        .filter(|(r, _)| *r == run);
    let field = match held {
        Some((_, field)) => field,
        None => {
            let field = cx.new(|cx| {
                let s = InputState::new(window, cx).placeholder(if password {
                    "Password"
                } else {
                    "Input"
                });
                if password { s.masked(true) } else { s }
            });
            let k = key.clone();
            cx.subscribe_in(
                &field,
                window,
                move |this: &mut AppState, _f, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        reply(this, &k, window, cx);
                    }
                },
            )
            .detach();
            view(cx, key).prompt_field = Some((run, field.clone()));
            field
        }
    };
    let (entity, k) = (cx.entity(), key.clone());
    Some(
        frame::band(
            if text.trim().is_empty() {
                "The cell reads a line of input:".to_string()
            } else {
                text
            },
            theme::warning(),
            theme::warning_soft(),
        )
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(kit::text_field(
                    eid2("nb-stdin", &key.1, run),
                    &field,
                    kit::Width::Fixed(px(260.)),
                    window,
                    cx,
                ))
                .child(kit::primary_button(
                    eid2("nb-stdin-send", &key.1, run),
                    None,
                    "Send",
                    move |_, window, cx| {
                        let k = k.clone();
                        handler(&entity, move |this, window, cx| reply(this, &k, window, cx))(
                            window, cx,
                        )
                    },
                )),
        )
        .into_any_element(),
    )
}

fn reply(this: &mut AppState, key: &Key, window: &mut Window, cx: &mut Context<AppState>) {
    let Some((run, field)) = view(cx, key).prompt_field.take() else {
        return;
    };
    let value = field.read(cx).value().to_string();
    this.notebook_send(key, NotebookRequest::InputReply { run, value });
    with_tab(cx, key, |t| t.prompt = None);
    focus_list(key, window, cx);
    cx.notify();
}

/// The field of *Ask the bound agent…*, under the cell it is about.
fn question(
    app: &AppState,
    key: &Key,
    id: &str,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let (_, field) = view(cx, key).ask.clone().filter(|(c, _)| c == id)?;
    let bound = notebooks(cx).tabs.get(key).and_then(|t| t.bound)?;
    let name = cells::agent::agent_name(app, bound, cx).unwrap_or_else(|| "the agent".into());
    let (entity, k1, k2) = (cx.entity(), key.clone(), key.clone());
    Some(
        frame::band(
            format!("Ask {name} about this cell"),
            theme::agent_controlled(),
            theme::agent_controlled_soft(),
        )
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(kit::text_field(
                    eid2("nb-ask", &key.1, id),
                    &field,
                    kit::Width::Fill,
                    window,
                    cx,
                ))
                .child(kit::primary_button(
                    eid2("nb-ask-send", &key.1, id),
                    None,
                    "Send",
                    move |_, window, cx| {
                        let k = k1.clone();
                        handler(&entity, move |this, window, cx| ask(this, &k, window, cx))(
                            window, cx,
                        )
                    },
                ))
                .child(button(
                    eid2("nb-ask-x", &key.1, id),
                    IconName::Close,
                    "Cancel",
                    true,
                    cx,
                    move |_this, window, cx| {
                        view(cx, &k2).ask = None;
                        focus_list(&k2, window, cx);
                    },
                )),
        )
        .into_any_element(),
    )
}

/// Open the question field on `cell`.
pub(super) fn open_question(
    key: &Key,
    cell: &str,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    let field = cx.new(|cx| InputState::new(window, cx).placeholder("Question or remark"));
    field.update(cx, |s, cx| s.focus(window, cx));
    let k = key.clone();
    cx.subscribe_in(
        &field,
        window,
        move |this: &mut AppState, _f, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                ask(this, &k, window, cx);
            }
        },
    )
    .detach();
    let v = view(cx, key);
    v.shut.remove(cell);
    v.serial += 1;
    v.ask = Some((cell.to_string(), field));
    cx.notify();
}

fn ask(this: &mut AppState, key: &Key, window: &mut Window, cx: &mut Context<AppState>) {
    let Some((cell, field)) = view(cx, key).ask.take() else {
        return;
    };
    let text = field.read(cx).value().trim().to_string();
    if !text.is_empty() {
        this.notebook_request(key, NotebookRequest::Ask { cell, text }, cx);
    }
    focus_list(key, window, cx);
    cx.notify();
}
