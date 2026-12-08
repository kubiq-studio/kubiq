//! A cell: its title row, controls, command, request bars, note field, live tail and runs.

use super::*;

/// Whether the buffer's command is not the one the host runs: the tab is not saved and the cell's
/// body differs from the saved one.
pub(super) fn not_saved(tab: &Tab, cell: &kubiq_runbook::model::Cell, unsaved: bool) -> bool {
    unsaved
        && tab
            .saved
            .as_ref()
            .is_some_and(|s| s.bodies.get(&cell.id) != Some(&cell.body))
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
    let selected = tab.selected.as_deref() == Some(cell.id.as_str());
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

    let shown = shown_command(cell, snap.as_deref(), not_saved);
    let marks = find_marks(key, Spot::Command(cell.block), cx);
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
        } else if shut {
            body
        } else {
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

    // The runs, inside the cell: a collapsed cell hides them.
    if !shut {
        for &i in runs {
            if let Some(BlockKind::Fence(f)) = book.source.blocks.get(i).map(|b| &b.kind) {
                let open = open_by_default(latest, &id, i);
                body = body.child(output_block(key, i, f, open, can_edit, false, cx));
            }
        }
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
