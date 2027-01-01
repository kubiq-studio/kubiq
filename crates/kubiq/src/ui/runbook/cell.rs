//! A cell: its title row, controls, command, request bars, note field, live tail and runs.

use super::*;

use gpui::Focusable as _;

/// Whether the buffer's command is not the one the host runs: the tab is not saved and the cell's
/// script differs from the saved one — its body, or a prelude above it added, edited or removed.
pub(super) fn not_saved(tab: &Tab, cell: &kubiq_runbook::model::Cell, unsaved: bool) -> bool {
    unsaved
        && tab
            .saved
            .as_ref()
            .zip(tab.parsed.as_ref())
            .is_some_and(|(s, p)| s.differs(p, &cell.id))
}

/// The words of an agent's request: who requires a permission, which one, and the agent's own
/// text as a field.
struct RequestWords {
    title: String,
    permission: String,
    reason: Option<String>,
}

fn request_words(p: &kubiq_proto::runbook::Pending) -> RequestWords {
    use kubiq_proto::runbook::PendingKind;
    let places = p.cells.iter().map(|c| format!("#{c}"));
    let places = places.collect::<Vec<_>>().join(", ");
    let cells = match p.cells.len() {
        1 => format!("cell {places}"),
        n => format!("{n} cells: {places}"),
    };
    RequestWords {
        title: format!("{} requires permission:", p.by),
        permission: match p.kind {
            PendingKind::Run => format!("Run {cells}"),
            PendingKind::Check => format!("Judge {cells}"),
        },
        reason: Some(p.why.trim().to_string()).filter(|why| !why.is_empty()),
    }
}

/// The command a cell's row shows: what will run, secrets masked. An edit not yet saved shows the
/// buffer's text, because the host's still has the saved one. The host's display carries the
/// preludes' text first: the row shows the cell's own part. The find searches this same text.
pub(super) fn shown_command(
    cell: &kubiq_runbook::model::Cell,
    snap: Option<&kubiq_proto::runbook::Snapshot>,
    not_saved: bool,
) -> String {
    match snap.and_then(|s| s.commands.get(&cell.id)) {
        Some(c) if !not_saved => own_display(c, snap).unwrap_or_else(|| cell.body.clone()),
        _ => cell.body.clone(),
    }
}

/// A cell and, inside it under its command, the runs of its section (`runs`, block indices):
/// collapsing the cell hides them with the command.
#[allow(clippy::too_many_arguments)]
pub(super) fn cell_row(
    key: &Key,
    book: &Runbook,
    cell: &kubiq_runbook::model::Cell,
    runs: &[usize],
    latest: &HashMap<String, usize>,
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
    let not_saved = not_saved(tab, cell, unsaved);
    let snap = tab.snapshot.clone();
    // The preludes the row names: the buffer's when the cell is not saved, else the host's.
    let preludes: Vec<String> = if not_saved {
        tab.parsed
            .as_ref()
            .and_then(|p| p.preludes.get(&cell.id).cloned())
            .unwrap_or_default()
    } else {
        snap.as_ref()
            .and_then(|s| s.commands.get(&cell.id))
            .map(|c| c.prelude.clone())
            .unwrap_or_default()
    };
    let selected = tab.selected.as_deref() == Some(cell.id.as_str());
    let result = tab.result;
    // The live tail is copied only for a cell that draws it: running and not collapsed.
    let draws_tail = !shut
        && snap.as_ref().is_some_and(|s| {
            s.attempts
                .iter()
                .any(|a| a.cell == cell.id && a.status == "running")
        });
    let ring = draws_tail
        .then(|| tab.tails.get(&cell.id).cloned())
        .flatten();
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
        CellKind::Step => cell.lang.clone(),
        CellKind::Check => format!("check · {}", cell.lang),
        CellKind::Manual => format!("manual check · {}", cell.lang),
    };
    let code_shut = tab_code_shut(key, &id, cx);
    let chevron = {
        let (k, c) = (key.clone(), id.clone());
        cells::frame::chevron(eid2("rb-cell-chevron", &key.1, &id), shut, cx, move |cx| {
            with_tab(cx, &k, |t| {
                if !t.shut.remove(&c) {
                    t.shut.insert(c.clone());
                }
            });
        })
    };
    // The status: a prelude's chip, a step's state, or a check's.
    let status = if cell.prelude {
        // Not a step: it runs only inside the cells of its shell family.
        Some(kit::state_chip("prelude", theme::accent(), 0.8).into_any_element())
    } else if let Some(step) = &step {
        let (c, w) = state_chip(step.state);
        Some(kit::state_chip(w, c, 0.8).into_any_element())
    } else {
        check.as_ref().map(|check| {
            let (c, w) = check_chip(check.state);
            kit::state_chip(w, c, 0.8).into_any_element()
        })
    };
    let mut title = cells::frame::title_row()
        .child(chevron)
        .child(
            div()
                .font_family(theme::MONO_FONT)
                .text_color(theme::text())
                .child(format!("#{id}")),
        )
        .children(status);
    // A collapsed container is its first line: the id and the status.
    // It keeps the controls that need no body: run, stop and the `⋯` menu (move, rename, delete).
    if shut {
        title = title.child(div().flex_1());
        title = run_stop(title, key, cell, can_act, running, cx);
        if can_edit {
            title = title.child(more_button(
                key,
                Section::Cell(id.clone()),
                eid2("rb-cell-more", &key.1, &id),
                cx,
            ));
        }
        return container(key, &id, selected, selected, title.into_any_element(), cx);
    }
    title = title.child(div().text_color(theme::text_muted()).child(kind));
    // The latest run's place among the document's runs, as its run box names it.
    if let Some(n) = snap
        .as_ref()
        .and_then(|s| s.latest_run(&id))
        .map(|a| a.ordinal)
        .filter(|n| *n > 0)
    {
        title = title.child(kit::badge(&format!("#{n}"), theme::text_muted()));
    }
    if cell.prelude {
        // A prelude has no requirements and no checks: its chip says what it is.
    } else if let Some(step) = &step {
        if !step.needs.is_empty() {
            title = title.child(required_label(key, &id, step, cx));
        }
    } else if check.is_some()
        && let Some(of) = &cell.check_of
    {
        title = title.child(
            div()
                .text_color(theme::text_muted())
                .child(format!("checks {of}")),
        );
    }
    if !preludes.is_empty() {
        title = title.child(after_label(key, &id, preludes.len(), cx));
    }
    if not_saved {
        title = title.child(kit::badge("not saved", theme::warning()));
    }
    if cell.readonly {
        title = title.child(kit::badge("readonly", theme::text_muted()));
    }
    if let Some(c) = &cell.confirm {
        let tip = format!("confirm: {c}");
        title = title.child(
            div()
                .id(eid2("rb-confirm-icon", &key.1, &id))
                .flex_none()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .with_size(Size::XSmall)
                        .text_color(theme::warning()),
                )
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                }),
        );
    }
    title = title.child(div().flex_1());

    // Controls.
    if !editing_code && first_lines(&shown_command(cell, snap.as_deref(), not_saved)).is_some() {
        let (k, c) = (key.clone(), id.clone());
        title = title.child(button(
            eid2("rb-code-fold", &key.1, &id),
            if code_shut {
                IconName::ChevronDown
            } else {
                IconName::ChevronUp
            },
            if code_shut {
                "Show all the code"
            } else {
                "Show only the first lines of the code"
            },
            true,
            cx,
            move |_this, _w, cx| {
                with_tab(cx, &k, |t| {
                    if !t.code_shut.remove(&c) {
                        t.code_shut.insert(c.clone());
                    }
                });
                cx.notify();
            },
        ));
    }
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
    title = run_stop(title, key, cell, can_act, running, cx);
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
        title = title.child(target_control(
            key, book, cell, buffer, can_edit, window, cx,
        ));
    }
    if can_edit {
        title = title.child(more_button(
            key,
            Section::Cell(id.clone()),
            eid2("rb-cell-more", &key.1, &id),
            cx,
        ));
    }

    let shown = shown_command(cell, snap.as_deref(), not_saved);
    let marks = find_marks(key, Spot::Source(cell.block as u64), cx);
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
    body =
        if editing_code {
            body.child(editor_view(key, buffer, Some("Command"), cx))
        } else {
            // A collapsed code block shows its first lines. Find does not mark in it.
            let (shown, marks) = match code_shut.then(|| first_lines(&shown)).flatten() {
                Some(head) => (head, None),
                None => (shown, marks),
            };
            body.child(div().w_full().font_family(theme::MONO_FONT).child(
                output::text_block_marked(
                    format!("rb-cmd-{}-{id}", key.1),
                    format!("#{id}"),
                    facts,
                    shown,
                    theme::text(),
                    true,
                    marks.as_ref(),
                ),
            ))
        };

    // An agent's request, as a bar.
    for p in pending {
        let changed = p.cells.iter().any(|c| {
            snap.as_ref()
                .and_then(|s| s.commands.get(c))
                .is_some_and(|cmd| p.hashes.get(c) != Some(&cmd.hash))
        });
        let words = request_words(&p);
        let quiet = |text: String| div().text_color(theme::text_muted()).child(text);
        let text = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .child(words.title)
            .child(quiet(words.permission))
            .children(words.reason.map(|reason| {
                div()
                    .flex()
                    .gap_2()
                    .child(quiet("Reason".into()).flex_none())
                    .child(div().flex_1().min_w(px(0.)).child(reason))
            }))
            .children(changed.then(|| {
                div()
                    .text_color(theme::warning())
                    .child("The command changed after the request. Review it.")
            }));
        let (k1, cells, req) = (key.clone(), p.cells.clone(), p.id);
        let (k2, fk) = (key.clone(), file_key.to_string());
        let (k3, req3, cells3, kind3) = (key.clone(), p.id, p.cells.clone(), p.kind);
        let confirms: Vec<(String, Option<String>)> = p
            .cells
            .iter()
            .map(|c| (c.clone(), book.cell(c).and_then(|x| x.confirm.clone())))
            .collect();
        let mut bar = div().flex().items_center().gap_2().child(text);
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
    if let Some(ring) = ring.filter(|_| running) {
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

    // The runs, inside the container. A collapsed container returned before this.
    for (n, &i) in runs.iter().enumerate() {
        if let Some(BlockKind::Fence(f)) = book.source.blocks.get(i).map(|b| &b.kind) {
            let open = open_by_default(latest, &id, i);
            let picked = selected && result == Some(n);
            body = body.child(output_block(key, i, f, open, can_edit, false, picked, cx));
        }
    }

    container(
        key,
        &id,
        selected,
        selected && result.is_none(),
        body.into_any_element(),
        cx,
    )
}

/// The run button of a cell, and its stop button while it runs.
fn run_stop(
    mut title: gpui::Div,
    key: &Key,
    cell: &kubiq_runbook::model::Cell,
    can_act: bool,
    running: bool,
    cx: &mut Context<AppState>,
) -> gpui::Div {
    let id = cell.id.clone();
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
    title
}

/// A cell's container: one framed box with the cell's id, holding its code block and its runs.
fn container(
    key: &Key,
    id: &str,
    selected: bool,
    on_cell: bool,
    body: AnyElement,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let (k1, c1) = (key.clone(), id.to_string());
    cells::frame::cell_box(
        eid2("rb-row", &key.1, id),
        selected,
        on_cell,
        body,
        cx,
        move |cx| {
            with_tab(cx, &k1, |t| {
                if t.selected.as_deref() != Some(c1.as_str()) {
                    t.result = None;
                }
                t.selected = Some(c1.clone())
            });
        },
    )
}

/// The first two lines of a command, and a line that says how many more there are. `None` when
/// the command has no more than three lines: collapsing it would hide nothing.
pub(super) fn first_lines(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= 3 {
        return None;
    }
    Some(format!(
        "{}\n{}\n… {} more lines",
        lines[0],
        lines[1],
        lines.len() - 2
    ))
}

/// The cell's requirements as one label, `required N`: warning coloured while the cell waits on
/// one. A click opens the popover that lists them.
fn required_label(
    key: &Key,
    id: &str,
    step: &kubiq_proto::runbook::StepView,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let colour = if step.waits_on.is_empty() {
        theme::text_muted()
    } else {
        theme::warning()
    };
    let (entity, k, c) = (cx.entity(), key.clone(), id.to_string());
    div()
        .id(eid2("rb-required", &key.1, id))
        .flex_none()
        .text_color(colour)
        .cursor_pointer()
        .hover(|s| s.underline())
        .child(format!("required {}", step.needs.len()))
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            let at = event.position();
            let at: (f32, f32) = (at.x.into(), at.y.into());
            let (k, c) = (k.clone(), c.clone());
            handler(&entity, move |_this, _w, cx| {
                with_tab(cx, &k, |t| t.required = Some((c.clone(), at)));
                cx.notify();
            })(window, cx)
        })
        .into_any_element()
}

/// The cell's preludes as one label, `after N`. A click opens the popover that lists them.
fn after_label(key: &Key, id: &str, n: usize, cx: &mut Context<AppState>) -> AnyElement {
    let (entity, k, c) = (cx.entity(), key.clone(), id.to_string());
    div()
        .id(eid2("rb-after", &key.1, id))
        .flex_none()
        .text_color(theme::text_muted())
        .cursor_pointer()
        .hover(|s| s.underline())
        .child(format!("after {n}"))
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            let at = event.position();
            let at: (f32, f32) = (at.x.into(), at.y.into());
            let (k, c) = (k.clone(), c.clone());
            handler(&entity, move |_this, _w, cx| {
                with_tab(cx, &k, |t| t.after = Some((c.clone(), at)));
                cx.notify();
            })(window, cx)
        })
        .into_any_element()
}

/// The open preludes popover, if any: each prelude as a link to its cell.
pub(super) fn after_popover(key: &Key, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let tab = runbooks(cx).tabs.get(key)?;
    let (cell, at) = tab.after.clone()?;
    let preludes: Vec<String> = tab
        .parsed
        .as_ref()
        .and_then(|p| p.preludes.get(&cell).cloned())
        .or_else(|| {
            tab.snapshot
                .as_ref()
                .and_then(|s| s.commands.get(&cell))
                .map(|c| c.prelude.clone())
        })
        .unwrap_or_default();
    let entity = cx.entity();
    let rows: Vec<AnyElement> = preludes
        .iter()
        .map(|n| {
            let (k, t, entity) = (key.clone(), n.clone(), entity.clone());
            div()
                .id(eid2("rb-after-row", &key.1, format!("{cell}-{n}")))
                .px_2()
                .py_0p5()
                .cursor_pointer()
                .hover(|s| s.bg(theme::hover()))
                .text_size(theme::font(Family::Chrome, Role::Label))
                .font_family(theme::MONO_FONT)
                .text_color(theme::text_muted())
                .child(format!("#{n}"))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let (k, t) = (k.clone(), t.clone());
                    handler(&entity, move |_this, _w, cx| {
                        with_tab(cx, &k, |tab| tab.after = None);
                        page(cx, &k).jump = Some(t.clone());
                        cx.notify();
                    })(window, cx)
                })
                .into_any_element()
        })
        .collect();
    let (entity, k) = (cx.entity(), key.clone());
    Some(kit::popover_at(
        gpui::point(px(at.0), px(at.1)),
        eid("rb-after-pop", &key.1),
        px(120.),
        px(360.),
        Some(std::rc::Rc::new(handler(&entity, move |_this, _w, cx| {
            with_tab(cx, &k, |t| t.after = None);
            cx.notify();
        }))),
        rows,
    ))
}

/// A requirement's colour and word: run (success), ignored (muted) or waiting (warning).
fn requirement(
    need: &str,
    step: &kubiq_proto::runbook::StepView,
    snap: Option<&kubiq_proto::runbook::Snapshot>,
) -> (gpui::Rgba, &'static str) {
    let state = snap.and_then(|s| s.states.step(need)).map(|s| s.state);
    match state {
        _ if step.waits_on.iter().any(|w| w == need) => (theme::warning(), "waiting"),
        Some(StepState::Skipped) => (theme::text_muted(), "ignored"),
        Some(s) if s.satisfies() => (theme::success(), "run"),
        _ => (theme::warning(), "waiting"),
    }
}

/// The open requirements popover, if any: each requirement as a link to its cell, coloured by its
/// state.
pub(super) fn required_popover(key: &Key, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let tab = runbooks(cx).tabs.get(key)?;
    let (cell, at) = tab.required.clone()?;
    let snap = tab.snapshot.clone()?;
    let step = snap.states.step(&cell)?.clone();
    let entity = cx.entity();
    let mut rows: Vec<AnyElement> = Vec::new();
    for n in &step.needs {
        let (colour, word) = requirement(n, &step, Some(&snap));
        let (k, t, entity) = (key.clone(), n.clone(), entity.clone());
        rows.push(
            div()
                .id(eid2("rb-required-row", &key.1, format!("{cell}-{n}")))
                .px_2()
                .py_0p5()
                .flex()
                .gap_2()
                .cursor_pointer()
                .hover(|s| s.bg(theme::hover()))
                .text_size(theme::font(Family::Chrome, Role::Label))
                .child(
                    div()
                        .font_family(theme::MONO_FONT)
                        .text_color(colour)
                        .child(format!("#{n}")),
                )
                .child(div().text_color(colour).child(word))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let (k, t) = (k.clone(), t.clone());
                    handler(&entity, move |_this, _w, cx| {
                        with_tab(cx, &k, |tab| tab.required = None);
                        page(cx, &k).jump = Some(t.clone());
                        cx.notify();
                    })(window, cx)
                })
                .into_any_element(),
        );
    }
    let (entity, k) = (cx.entity(), key.clone());
    Some(kit::popover_at(
        gpui::point(px(at.0), px(at.1)),
        eid("rb-required-pop", &key.1),
        px(160.),
        px(360.),
        Some(std::rc::Rc::new(handler(&entity, move |_this, _w, cx| {
            with_tab(cx, &k, |t| t.required = None);
            cx.notify();
        }))),
        rows,
    ))
}

/// The control naming a cell's interpreter: the fence language's, `shell=`'s, or the target's
/// default as the host resolved it. A click opens the shell menu.
pub(super) fn shell_control(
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

/// Where the cell runs: "Local" or one of the front's `connections`, in a filterable picker. A
/// pick writes the fence's `target=` in the buffer, so the command needs a new approval.
#[allow(clippy::too_many_arguments)]
pub(super) fn target_control(
    key: &Key,
    book: &Runbook,
    cell: &kubiq_runbook::model::Cell,
    buffer: &Entity<EditorState>,
    can_edit: bool,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let menu = runbooks(cx)
        .tabs
        .get(key)
        .and_then(|t| t.target_menu.clone())
        .filter(|(c, _)| *c == cell.id);
    let front_target = book.front.target.clone().filter(|t| t != "local");
    let current = cell
        .target
        .clone()
        .or_else(|| front_target.clone())
        .unwrap_or_else(|| "local".into());
    let all: Vec<String> = std::iter::once("local".to_string())
        .chain(book.front.connections.iter().cloned())
        .collect();
    let (needle, focused) = match &menu {
        Some((_, search)) => (
            search.read(cx).value().trim().to_lowercase(),
            search.read(cx).focus_handle(cx).is_focused(window),
        ),
        None => (String::new(), false),
    };
    let shown: Vec<String> = all
        .into_iter()
        .filter(|n| {
            needle.is_empty() || crate::state::navigator::subsequence(&needle, &n.to_lowercase())
        })
        .collect();
    let show = |n: &str| {
        if n == "local" {
            "Local".to_string()
        } else {
            n.to_string()
        }
    };
    let entity = cx.entity();
    let mut picker = kit::Picker::new(eid2("rb-target", &key.1, &cell.id), show(&current))
        .icon(IconName::Globe)
        .items(shown.iter().map(|n| show(n)))
        .open(menu.is_some())
        .style(kit::PickerStyle::Plain)
        .tooltip(
            "Where the cell runs: this machine, or a connection from the runbook settings. A \
             change edits the buffer, so the command needs a new approval.",
        );
    if let Some(sel) = shown.iter().position(|n| *n == current) {
        picker = picker.selected(sel);
    }
    if let Some((_, search)) = &menu {
        picker = picker.search(search, focused);
    }
    if can_edit {
        let (k1, k2, k3, id) = (key.clone(), key.clone(), key.clone(), cell.id.clone());
        let (b, cell_id) = (buffer.clone(), cell.id.clone());
        picker = picker
            .on_toggle(ui::handler(&entity, move |_this, window, cx| {
                let open = runbooks(cx)
                    .tabs
                    .get(&k1)
                    .and_then(|t| t.target_menu.as_ref())
                    .is_some_and(|(c, _)| *c == id);
                let menu = (!open).then(|| {
                    let search = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
                    search.update(cx, |s, cx| s.focus(window, cx));
                    (id.clone(), search)
                });
                with_tab(cx, &k1, |t| t.target_menu = menu);
                cx.notify();
            }))
            .on_dismiss(ui::handler(&entity, move |_this, _w, cx| {
                with_tab(cx, &k2, |t| t.target_menu = None);
                cx.notify();
            }))
            .on_pick(ui::indexed(&entity, move |_this, index, window, cx| {
                with_tab(cx, &k3, |t| t.target_menu = None);
                let Some(name) = shown.get(index) else {
                    return;
                };
                // Local is no attribute, unless the front sends every cell elsewhere.
                let target = match (name.as_str(), &front_target) {
                    ("local", None) => None,
                    (name, _) => Some(name),
                };
                let text = b.read(cx).value().to_string();
                if let Some(new) = edit::set_cell_target(&text, &cell_id, target)
                    && new != text
                {
                    b.update(cx, |s, cx| s.replace_all(new, window, cx));
                }
                cx.notify();
            }));
    }
    div()
        .flex_none()
        .max_w(px(180.))
        .when(!can_edit, |d| d.opacity(0.5))
        .child(picker)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_names_the_permission_and_keeps_the_agents_text_apart() {
        let mut p = kubiq_proto::runbook::Pending {
            id: 1,
            kind: kubiq_proto::runbook::PendingKind::Run,
            cells: vec!["build".into(), "ship".into()],
            why: "the fix is in".into(),
            by: "Ada".into(),
            at: String::new(),
            hashes: Default::default(),
        };
        let words = request_words(&p);
        assert_eq!(words.title, "Ada requires permission:");
        assert_eq!(words.permission, "Run 2 cells: #build, #ship");
        assert_eq!(words.reason.as_deref(), Some("the fix is in"));
        p.kind = kubiq_proto::runbook::PendingKind::Check;
        p.cells.pop();
        p.why = " ".into();
        let words = request_words(&p);
        assert_eq!(words.permission, "Judge cell #build");
        assert!(words.reason.is_none());
    }
}
