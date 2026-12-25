//! The runbook header: role, gate switch, Run ready, Stop, the provider's actions, parameters, the bound agent, the notice, the confirmation bar, an action form, a provider report.

use super::*;

pub(super) fn header(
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
    let shut = tab.header_shut;
    let notice = tab.notice.clone();
    let notice_cell = tab.notice_cell.clone();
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
    bar.push(settings_button(key, book, cx));
    {
        // Collapsed: the first row only. The provider's actions, the bound agent, the facts and
        // the info banners hide. The notice, the confirmation, a form and a report stay.
        let k = key.clone();
        bar.push(button(
            eid("rb-header-fold", &key.1),
            if shut {
                IconName::ChevronDown
            } else {
                IconName::ChevronUp
            },
            if shut {
                "Show the whole header"
            } else {
                "Collapse the header"
            },
            true,
            cx,
            move |_this, _w, cx| {
                with_tab(cx, &k, |t| t.header_shut = !t.header_shut);
            },
        ));
    }
    {
        // One toggle: collapse the code block of every code cell, or expand them all when every
        // one is collapsed. The cells and their runs stay open.
        let ids: Vec<String> = book
            .cells
            .iter()
            .filter(|c| c.kind != CellKind::Manual)
            .map(|c| c.id.clone())
            .collect();
        let all_shut = !ids.is_empty()
            && runbooks(cx)
                .tabs
                .get(key)
                .is_some_and(|t| ids.iter().all(|c| t.code_shut.contains(c)));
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
                    "Expand code"
                } else {
                    "Collapse code"
                },
                move |_, window, cx| {
                    let (k, ids) = (k.clone(), ids.clone());
                    handler(&entity, move |_this, _w, cx| {
                        with_tab(cx, &k, |t| {
                            if all_shut {
                                t.code_shut.clear();
                            } else {
                                t.code_shut.extend(ids.iter().cloned());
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
        bar.push(running_indicator(key, snap.as_deref(), cx));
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
    for action in status.actions.iter().filter(|_| !shut) {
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
    if !shut {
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
        if let Some(agent) = bound {
            bar.push(notify_controls(app, key, agent, snap.as_deref(), cx));
        }
    }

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
    if let Some(snap) = snap.as_ref().filter(|_| !shut) {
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
    if shut {
    } else if let Some(why) = &locked {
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
                .child(notice_text(key, text, notice_cell, cx))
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
                    kit::scroll_area(
                        eid("rb-report-bar", &key.1),
                        div()
                            .id(eid("rb-report", &key.1))
                            .max_h(px(260.))
                            .overflow_y_scroll()
                            .child(output::markdown_block(
                                format!("rb-report-md-{}", key.1),
                                report,
                            )),
                    )
                    .max_height(px(260.)),
                ),
        );
    }
    col.into_any_element()
}

/// The notice's words. When it names a cell (`Tab::notice_cell`, for this same text), its `#id`
/// is a link that scrolls to the cell and selects it, as the running indicator does.
fn notice_text(
    key: &Key,
    text: String,
    cell: Option<(String, String)>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let row = div().flex_1().min_w(px(0.)).flex().flex_wrap().gap_1();
    let Some((_, cell)) = cell.filter(|(t, _)| *t == text) else {
        return row.child(text).into_any_element();
    };
    let tag = format!("#{cell}");
    let rest = text
        .strip_prefix(tag.as_str())
        .unwrap_or(&text)
        .trim_start();
    row.child(div().underline().child(jump_label(
        key,
        eid("rb-notice-cell", &key.1),
        &cell,
        tag.clone(),
        theme::link_underline(),
        cx,
    )))
    .child(rest.to_string())
    .into_any_element()
}

/// While cells run: a dot in the running colour, `#id` (or `3 running`) and how long the oldest
/// has run. A click jumps to a running cell and selects it, the next one on each click. A timer
/// draws the header again each second, so the time moves while a cell prints nothing.
fn running_indicator(
    key: &Key,
    snap: Option<&kubiq_proto::runbook::Snapshot>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let running: Vec<(String, String)> = snap
        .map(|s| {
            s.attempts
                .iter()
                .filter(|a| a.status == "running")
                .map(|a| (a.cell.clone(), a.at.clone()))
                .collect()
        })
        .unwrap_or_default();
    let elapsed = running
        .iter()
        .filter_map(|(_, at)| chrono::DateTime::parse_from_rfc3339(at).ok())
        .min()
        .map(|start| {
            let secs = (chrono::Utc::now() - start.with_timezone(&chrono::Utc))
                .num_seconds()
                .max(0);
            if secs >= 3600 {
                format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
            } else {
                format!("{}:{:02}", secs / 60, secs % 60)
            }
        });
    let label = match running.as_slice() {
        [(cell, _)] => format!("#{cell}"),
        many => format!("{} running", many.len()),
    };
    // One tick at a time: the timer redraws, and the next draw starts the next.
    if elapsed.is_some() && !std::mem::replace(&mut md_tab(cx, key).ticking, true) {
        let k = key.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(1))
                .await;
            this.update(cx, |_this, cx| {
                md_tab(cx, &k).ticking = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
    let cells: Vec<String> = running.into_iter().map(|(c, _)| c).collect();
    let tip = if cells.len() == 1 {
        "Go to the running cell".to_string()
    } else {
        format!(
            "Go to the next running cell: {}",
            cells
                .iter()
                .map(|c| format!("#{c}"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let (entity, k) = (cx.entity(), key.clone());
    div()
        .id(eid("rb-running", &key.1))
        .flex()
        .items_center()
        .gap_1p5()
        .px_1()
        .cursor_pointer()
        .hover(|s| s.bg(theme::hover()))
        .text_size(theme::font(Family::Chrome, Role::Label))
        .text_color(theme::info())
        .child(
            div()
                .size(px(7.))
                .flex_none()
                .rounded_full()
                .bg(theme::info()),
        )
        .child(div().font_family(theme::MONO_FONT).child(label))
        .children(elapsed.map(|e| {
            div()
                .font_family(theme::MONO_FONT)
                .text_color(theme::text_muted())
                .child(e)
        }))
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
        .on_click(move |_, window, cx| {
            let (k, cells) = (k.clone(), cells.clone());
            handler(&entity, move |_this, _w, cx| {
                // The link jump: scrolls the list to the cell's row and selects it.
                let tab = md_tab(cx, &k);
                let at = tab.running_at % cells.len().max(1);
                tab.running_at = at + 1;
                tab.jump = cells.get(at).cloned();
                cx.notify();
            })(window, cx)
        })
        .into_any_element()
}

/// Beside the bound agent: the auto-send switch, and while it is off the Notify button with the
/// count of queued events as a badge. Icon buttons, the words in their tooltips.
fn notify_controls(
    app: &AppState,
    key: &Key,
    agent: kubiq_proto::work::AgentId,
    snap: Option<&kubiq_proto::runbook::Snapshot>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let name = app
        .open_project(cx)
        .and_then(|open| {
            open.work
                .agents
                .iter()
                .find(|a| a.id == agent)
                .map(|a| a.title_or_handle().to_string())
        })
        .unwrap_or_else(|| "the agent".into());
    let auto = snap.is_some_and(|s| s.auto_notify);
    let pending = snap.map_or(0, |s| s.pending_notify);
    let (entity, k) = (cx.entity(), key.clone());
    let switch_tip = if auto {
        format!("Stop notifying {name} automatically")
    } else {
        format!("Notify {name} automatically")
    };
    let switch = kit::icon_button(
        eid("rb-auto-notify", &key.1),
        IconName::RefreshCw,
        switch_tip,
        auto,
        move |_, window, cx| {
            let k = k.clone();
            handler(&entity, move |this, _w, cx| {
                this.runbook_set_auto_notify(&k, !auto, cx)
            })(window, cx)
        },
    );
    let mut row = div().flex().items_center().child(switch);
    if !auto {
        let (entity, k) = (cx.entity(), key.clone());
        let tip = match pending {
            0 => format!("Nothing to notify {name} of"),
            1 => format!("Notify {name} of 1 event"),
            n => format!("Notify {name} of {n} events"),
        };
        let button = kit::icon_button_if(
            eid("rb-notify", &key.1),
            IconName::Bell,
            tip,
            pending > 0,
            move |_, window, cx| {
                let k = k.clone();
                handler(&entity, move |this, _w, cx| {
                    this.runbook_notify_agent(&k, cx)
                })(window, cx)
            },
        );
        row = row.child(div().relative().child(button).when(pending > 0, |d| {
            d.child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .px_0p5()
                    .bg(theme::accent())
                    .text_color(theme::on_accent())
                    .text_size(theme::font(Family::Chrome, Role::Micro))
                    .child(pending.to_string()),
            )
        }));
    }
    row.into_any_element()
}

/// A provider action's fields: choice pills for a closed set, a text field otherwise.
pub(super) fn action_form(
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

/// The gate as a two-state switch: what an agent's run request does. A click rewrites the
/// frontmatter's `gate:` line in the buffer.
pub(super) fn gate_control(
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
