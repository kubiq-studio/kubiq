//! The notebook header, in the runbook header's form: the kernel, the agent-run policy, the run
//! controls, the running indicator, the bound agent; then the rows that wait for the person — the
//! kernel choices, the server form, an agent's permission, the changed file — and the notice.

use super::*;
use kubiq_proto::messages::Secret;

fn kernel_colour(state: &KernelState) -> (gpui::Rgba, &'static str) {
    match state {
        KernelState::Off => (theme::text_faint(), "no kernel"),
        KernelState::Starting => (theme::info(), "starting"),
        KernelState::Idle => (theme::success(), "idle"),
        KernelState::Busy => (theme::warning(), "busy"),
        KernelState::Dead { .. } => (theme::danger(), "stopped"),
    }
}

/// A ghost button that runs `f`.
fn act(
    id: gpui::ElementId,
    icon: Option<IconName>,
    label: impl Into<gpui::SharedString>,
    cx: &mut Context<AppState>,
    f: impl Fn(&mut AppState, &mut Window, &mut Context<AppState>) + 'static,
) -> AnyElement {
    let entity = cx.entity();
    let f = Rc::new(f);
    kit::ghost_button(id, icon, label, move |_, window, cx| {
        let f = f.clone();
        handler(&entity, move |this, window, cx| f(this, window, cx))(window, cx)
    })
    .into_any_element()
}

/// A band's row of buttons.
fn choices(buttons: Vec<AnyElement>) -> gpui::Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .children(buttons)
}

pub(super) fn header(
    app: &AppState,
    key: &Key,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(tab) = notebooks(cx).tabs.get(key) else {
        return div().into_any_element();
    };
    let (dot, word) = kernel_colour(&tab.kernel);
    let label = tab
        .kernel_label
        .clone()
        .unwrap_or_else(|| "Pick a kernel".into());
    let busy = matches!(tab.kernel, KernelState::Busy);
    let (policy, bound) = (tab.policy, tab.bound);
    let (auto, pending) = (tab.auto_notify, tab.pending_notify);
    let (dirty, can_undo, can_redo) = (tab.dirty, tab.can_undo, tab.can_redo);
    let running = tab.running().cloned();
    let running_at = running.as_ref().and_then(|r| tab.index_of(&r.cell));
    let waiting = tab
        .active
        .len()
        .saturating_sub(usize::from(running.is_some()));
    let notice = tab.notice.clone();
    let conflict = tab.conflict;
    let questions = tab.questions.clone();
    let has_outputs = tab.cells.iter().any(|c| !c.outputs.is_empty());
    let code: Vec<String> = tab
        .cells
        .iter()
        .filter(|c| c.kind != CellKind::Markdown)
        .map(|c| c.id.clone())
        .collect();
    // A project interpreter listed by path is unknown until the person lets Kubiq run it.
    let unprobed = tab
        .candidates
        .iter()
        .any(|c| c.python.is_some() && c.ipykernel.is_none());
    let off = matches!(tab.kernel, KernelState::Off | KernelState::Dead { .. });
    let lacks = off
        && !tab.candidates.is_empty()
        && !unprobed
        && tab.candidates.iter().all(|c| c.ipykernel != Some(true));
    let python = tab.candidates.iter().find_map(|c| c.python.clone());
    let ephemeral = tab.candidates.iter().any(|c| c.id == "uv:ephemeral");
    let (shut, agents_open) = {
        let v = view(cx, key);
        (v.header_shut, v.agents_open)
    };

    let mut bar: Vec<AnyElement> = Vec::new();
    {
        let (entity, k) = (cx.entity(), key.clone());
        bar.push(
            kit::ghost_button(
                eid("nb-kernel", &key.1),
                None,
                format!("{label} \u{b7} {word}"),
                move |event, window, cx| {
                    let at = event.position();
                    let at: (f32, f32) = (at.x.into(), at.y.into());
                    let k = k.clone();
                    handler(&entity, move |this, _w, cx| {
                        view(cx, &k).picker = Some(at);
                        this.notebook_send(
                            &k,
                            NotebookRequest::ResolveKernels { run_project: false },
                        );
                        cx.notify();
                    })(window, cx)
                },
            )
            .child(kit::status_dot(dot, theme::transparent()))
            .tooltip(|window, cx| {
                gpui_component::tooltip::Tooltip::new("Pick the kernel").build(window, cx)
            })
            .into_any_element(),
        );
    }
    bar.push(policy_control(key, policy, cx));
    {
        let k = key.clone();
        bar.push(button(
            eid("nb-header-fold", &key.1),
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
                let v = view(cx, &k);
                v.header_shut = !v.header_shut;
            },
        ));
    }
    {
        // One toggle, as the runbook's: collapse every code cell, or expand them all when every
        // one is collapsed.
        let all = !code.is_empty() && {
            let v = view(cx, key);
            code.iter().all(|c| v.shut.contains(c))
        };
        let k = key.clone();
        bar.push(act(
            eid("nb-collapse-all", &key.1),
            Some(if all {
                IconName::ChevronDown
            } else {
                IconName::ChevronUp
            }),
            if all { "Expand all" } else { "Collapse all" },
            cx,
            move |_this, _w, cx| {
                let v = view(cx, &k);
                if all {
                    v.shut.clear();
                } else {
                    v.shut.extend(code.iter().cloned());
                }
                v.serial += 1;
                cx.notify();
            },
        ));
    }
    {
        let (entity, k) = (cx.entity(), key.clone());
        bar.push(
            kit::primary_button(
                eid("nb-run-all", &key.1),
                Some(IconName::Play),
                "Run all",
                move |_, window, cx| {
                    let k = k.clone();
                    handler(&entity, move |this, _w, cx| {
                        let range = RunRange::All;
                        this.notebook_request(&k, NotebookRequest::ExecuteRange { range }, cx)
                    })(window, cx)
                },
            )
            .into_any_element(),
        );
    }
    if let Some(run) = &running {
        let name = running_at.map_or_else(|| "a deleted cell".into(), |n| format!("#{}", n + 1));
        let elapsed = run.started.map(|s| s.elapsed());
        let cells = vec![(run.cell.clone(), name)];
        bar.push(frame::running_indicator(key, cells, elapsed, cx));
        if waiting > 0 {
            bar.push(
                kit::badge(&format!("{waiting} queued"), theme::text_muted()).into_any_element(),
            );
        }
    }
    if running.is_some() || busy {
        let k = key.clone();
        bar.push(button(
            eid("nb-interrupt", &key.1),
            IconName::CircleX,
            "Interrupt the kernel (I, I)",
            true,
            cx,
            move |this, _w, _cx| this.notebook_send(&k, NotebookRequest::Interrupt),
        ));
    }
    {
        let icon = |name: &'static str,
                    icon: IconName,
                    tip: &'static str,
                    enabled: bool,
                    request: NotebookRequest,
                    cx: &mut Context<AppState>| {
            let k = key.clone();
            button(
                eid2("nb-btn", &key.1, name),
                icon,
                tip,
                enabled,
                cx,
                move |this, _w, cx| this.notebook_request(&k, request.clone(), cx),
            )
        };
        bar.push(icon(
            "restart",
            IconName::RotateCw,
            "Restart the kernel (0, 0)",
            !matches!(word, "no kernel"),
            NotebookRequest::Restart { run_all: false },
            cx,
        ));
        let k = key.clone();
        bar.push(act(
            eid2("nb-btn", &key.1, "restart-all"),
            None,
            "Restart and run all",
            cx,
            move |this, _w, cx| {
                this.notebook_request(&k, NotebookRequest::Restart { run_all: true }, cx)
            },
        ));
        if !shut {
            bar.push(icon(
                "undo",
                IconName::Undo,
                "Undo the last cell change (Z)",
                can_undo,
                NotebookRequest::Undo,
                cx,
            ));
            bar.push(icon(
                "redo",
                IconName::Redo,
                "Redo the cell change (Shift-Z)",
                can_redo,
                NotebookRequest::Redo,
                cx,
            ));
            if has_outputs {
                let k = key.clone();
                bar.push(act(
                    eid2("nb-btn", &key.1, "clear"),
                    None,
                    "Clear outputs",
                    cx,
                    move |this, _w, cx| {
                        this.notebook_edit(&k, vec![CellOp::ClearOutputs { id: None }], cx)
                    },
                ));
            }
            if dirty {
                let k = key.clone();
                bar.push(act(
                    eid2("nb-btn", &key.1, "save"),
                    None,
                    "Save",
                    cx,
                    move |this, w, cx| this.save_notebook(&k, w, cx),
                ));
            }
        }
    }
    if !shut {
        let (k1, k2) = (key.clone(), key.clone());
        bar.push(cells::agent::bound_agent(
            app,
            &format!("nb-agent-{}", key.1),
            bound,
            agents_open,
            Rc::new(move |_this, _w, cx| {
                let v = view(cx, &k1);
                v.agents_open = !v.agents_open;
                cx.notify();
            }),
            Rc::new(move |this, agent, cx| {
                this.notebook_send(&k2, NotebookRequest::Bind { agent });
                view(cx, &k2).agents_open = false;
                cx.notify();
            }),
            cx,
        ));
        if let Some(agent) = bound {
            let (k1, k2) = (key.clone(), key.clone());
            bar.push(cells::agent::notify_controls(
                app,
                &format!("nb-notify-{}", key.1),
                agent,
                auto,
                pending,
                move |this, on, _cx| this.notebook_send(&k1, NotebookRequest::AutoNotify { on }),
                move |this, cx| this.notebook_request(&k2, NotebookRequest::NotifyAgent, cx),
                cx,
            ));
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

    if unprobed && off && !shut {
        let k = key.clone();
        let detect = act(
            eid("nb-detect", &key.1),
            None,
            "Detect kernels",
            cx,
            move |this, _w, _cx| {
                this.notebook_send(&k, NotebookRequest::ResolveKernels { run_project: true })
            },
        );
        col = col.child(
            frame::band(
                "This project has its own Python. Detect kernels runs each of its interpreters, \
                 and uv, to find ipykernel. A pick from the kernel list runs only the picked one."
                    .into(),
                theme::info(),
                theme::info_soft(),
            )
            .child(choices(vec![detect])),
        );
    }
    if lacks {
        let mut offers = Vec::new();
        let k = key.clone();
        offers.push(act(
            eid("nb-add-ipk", &key.1),
            None,
            "Add ipykernel to the project",
            cx,
            move |this, _w, _cx| {
                let action = EnvAction::InstallIpykernel {
                    python: python.clone(),
                };
                this.notebook_send(&k, NotebookRequest::Env { action })
            },
        ));
        if ephemeral {
            let k = key.clone();
            offers.push(act(
                eid("nb-uvrun", &key.1),
                None,
                "Run without installing (uv)",
                cx,
                move |this, _w, _cx| {
                    let choice = KernelChoice::Candidate("uv:ephemeral".into());
                    this.notebook_send(&k, NotebookRequest::StartKernel { choice })
                },
            ));
        }
        let k = key.clone();
        offers.push(act(
            eid("nb-venv", &key.1),
            None,
            "Create a project environment (uv venv)",
            cx,
            move |this, _w, _cx| {
                let action = EnvAction::CreateVenv;
                this.notebook_send(&k, NotebookRequest::Env { action })
            },
        ));
        col = col.child(
            frame::band(
                "No interpreter here has ipykernel. Kubiq installs nothing until you pick one:"
                    .into(),
                theme::warning(),
                theme::warning_soft(),
            )
            .child(choices(offers)),
        );
    }
    if let Some(form) = server_form(key, window, cx) {
        col = col.child(form);
    }
    for (run, agent, asked) in questions {
        col = col.child(permission(app, key, run, &agent, &asked, cx));
    }
    if conflict {
        let (k1, k2) = (key.clone(), key.clone());
        let reload = act(
            eid("nb-reload", &key.1),
            Some(IconName::RotateCw),
            "Reload",
            cx,
            move |_this, _w, cx| {
                view(cx, &k1).confirm = Some(Confirm::Reload);
                cx.notify();
            },
        );
        let overwrite = act(
            eid("nb-overwrite", &key.1),
            None,
            "Overwrite",
            cx,
            move |this, _w, cx| this.notebook_write(&k2, true, cx),
        );
        col = col.child(
            frame::band(
                "The file changed on disk.".into(),
                theme::danger(),
                theme::danger_soft(),
            )
            .child(choices(vec![reload, overwrite])),
        );
    }
    if let Some((text, error)) = notice {
        let k = key.clone();
        let (edge, soft) = if error {
            (theme::danger(), theme::danger_soft())
        } else {
            (theme::success(), theme::success_soft())
        };
        let words = div()
            .flex_1()
            .min_w(px(0.))
            .py_1()
            .child(text)
            .into_any_element();
        // Two bands of one colour must not read as one.
        col = col.when(conflict, |d| {
            d.child(div().w_full().h(px(1.)).bg(theme::border()))
        });
        col = col.child(frame::notice(
            eid("nb-notice-x", &key.1),
            edge,
            soft,
            words,
            cx,
            move |cx| {
                with_tab(cx, &k, |t| t.notice = None);
            },
        ));
    }
    col.into_any_element()
}

const POLICIES: [RunPolicy; 3] = [RunPolicy::Ask, RunPolicy::Allow, RunPolicy::Deny];

fn policy_words(policy: RunPolicy) -> (&'static str, &'static str, IconName) {
    match policy {
        RunPolicy::Ask => (
            "ask every time",
            "Each agent run requires permission.",
            IconName::Bot,
        ),
        RunPolicy::Allow => ("allow", "An agent's run starts at once.", IconName::Play),
        RunPolicy::Deny => (
            "deny",
            "No agent runs a cell here. Agents can still read and edit.",
            IconName::Ban,
        ),
    }
}

/// What an agent's run request does, as the runbook's gate says it. A press opens the three
/// choices.
fn policy_control(key: &Key, policy: RunPolicy, cx: &mut Context<AppState>) -> AnyElement {
    let (words, tip, icon) = policy_words(policy);
    let (entity, k) = (cx.entity(), key.clone());
    kit::ghost_button(
        eid("nb-policy", &key.1),
        Some(icon),
        format!("Agent runs: {words}"),
        move |event, window, cx| {
            let at = event.position();
            let at: (f32, f32) = (at.x.into(), at.y.into());
            let k = k.clone();
            handler(&entity, move |_this, _w, cx| {
                view(cx, &k).menu = Some((Menu::Policy, at));
                cx.notify();
            })(window, cx)
        },
    )
    .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(tip).build(window, cx))
    .into_any_element()
}

pub(super) fn policy_menu(key: &Key, at: (f32, f32), cx: &mut Context<AppState>) -> AnyElement {
    let now = notebooks(cx).tabs.get(key).map(|t| t.policy);
    let items = POLICIES
        .iter()
        .map(|p| {
            let (words, tip, icon) = policy_words(*p);
            let item = kit::ContextItem::new(format!("Agent runs: {words}"))
                .icon(icon)
                .tooltip(tip);
            if now == Some(*p) {
                item.detail("now")
            } else {
                item
            }
        })
        .collect();
    let entity = cx.entity();
    let (k1, k2) = (key.clone(), key.clone());
    kit::context_menu(
        eid("nb-policy-menu", &key.1),
        gpui::point(px(at.0), px(at.1)),
        items,
        ui::indexed(&entity, move |this, index, _w, cx| {
            view(cx, &k1).menu = None;
            if let Some(policy) = POLICIES.get(index).copied() {
                this.notebook_send(&k1, NotebookRequest::SetPolicy { policy });
            }
            cx.notify();
        }),
        handler(&entity, move |_this, _w, cx| {
            view(cx, &k2).menu = None;
            cx.notify();
        }),
    )
    .into_any_element()
}

/// An agent's run that waits for a yes: who, what it covers, and the code itself.
fn permission(
    app: &AppState,
    key: &Key,
    run: kubiq_proto::ids::NotebookRunId,
    agent: &str,
    asked: &[(String, String)],
    cx: &mut Context<AppState>,
) -> AnyElement {
    let name = cells::agent::named(app, agent, cx);
    let places: Vec<String> = asked
        .iter()
        .filter_map(|(id, _)| with_tab(cx, key, |t| t.index_of(id)).flatten())
        .map(|n| format!("#{}", n + 1))
        .collect();
    let what = match asked.len() {
        1 => format!("Run cell {}", places.join(", ")),
        n => format!("Run {n} cells: {}", places.join(", ")),
    };
    let code = asked
        .iter()
        .map(|(_, source)| source.trim_end())
        .collect::<Vec<_>>()
        .join("\n\n");
    let language = output::language_name(editing::language(key, CellKind::Code, cx));
    let mut answers = Vec::new();
    for (label, tip, allow, session) in [
        ("Allow", "Run it once", true, false),
        (
            "Allow for this session",
            "Run it, and every later agent run until the kernel restarts",
            true,
            true,
        ),
        ("Deny", "Do not run it", false, false),
    ] {
        let (entity, k) = (cx.entity(), key.clone());
        let decide = move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App| {
            let k = k.clone();
            handler(&entity, move |this, _w, _cx| {
                this.notebook_send(
                    &k,
                    NotebookRequest::DecideRun {
                        run,
                        allow,
                        session,
                    },
                )
            })(window, cx)
        };
        let id = eid2("nb-decide", run, label);
        let b = if label == "Allow" {
            kit::primary_button(id, None, label, decide)
        } else {
            kit::ghost_button(id, None, label, decide)
        };
        answers.push(
            b.tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(tip).build(window, cx)
            })
            .into_any_element(),
        );
    }
    frame::band(
        format!("{name} requires permission:"),
        theme::agent_controlled(),
        theme::agent_controlled_soft(),
    )
    .gap_1()
    .child(div().text_color(theme::text_muted()).child(what.clone()))
    .child(kit::scroll_area(
        div()
            .id(eid2("nb-decide-code", &key.1, run))
            .max_h(px(200.))
            .overflow_y_scroll()
            .child(output::code_block(
                format!("nb-decide-code-{run}"),
                what,
                name,
                code,
                language,
                None,
            )),
    ))
    .child(choices(answers))
    .into_any_element()
}

// ── the kernel list ────────────────────────────────────────────────────────────────────────

/// What a row of the kernel list does.
#[derive(Clone)]
enum Pick {
    Start(String),
    Server {
        url: String,
        name: String,
        label: String,
    },
    Detect,
    Form,
    Shutdown,
}

fn group_words(group: &Group) -> &'static str {
    match group {
        Group::Environment => "Project environments",
        Group::Machine => "This computer",
        Group::Manual => "Picked by path",
    }
}

/// The open kernel list: the candidates under their group, the kernels of the server listed last,
/// *Jupyter Server…*, and *Shut down the kernel* while there is one.
pub(super) fn picker(key: &Key, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let at = view(cx, key).picker?;
    let tab = notebooks(cx).tabs.get(key)?;
    let mut rows: Vec<(kit::ContextItem, Option<Pick>)> = Vec::new();
    let heading = |text: String| (kit::ContextItem::new(text).disabled(), None);
    for group in [Group::Environment, Group::Machine, Group::Manual] {
        let mut named = false;
        for c in tab.candidates.iter().filter(|c| c.group == group) {
            if !named {
                rows.push(heading(group_words(&group).into()));
                named = true;
            }
            let mut item = kit::ContextItem::new(c.label.clone());
            match c.ipykernel {
                Some(false) => item = item.detail("no ipykernel"),
                None if c.python.is_some() => item = item.detail("not checked"),
                _ => {}
            }
            if let Some(python) = &c.python {
                item = item.tooltip(python.clone());
            }
            rows.push((item, Some(Pick::Start(c.id.clone()))));
        }
    }
    if tab.candidates.is_empty() {
        rows.push(heading("Looking for interpreters\u{2026}".into()));
    }
    if tab
        .candidates
        .iter()
        .any(|c| c.python.is_some() && c.ipykernel.is_none())
    {
        rows.push((
            kit::ContextItem::new("Detect kernels")
                .icon(IconName::Search)
                .tooltip("Runs the project's interpreters, and uv, to find ipykernel"),
            Some(Pick::Detect),
        ));
    }
    rows.push((kit::ContextItem::separator(), None));
    if let Some((url, kernels)) = &tab.server {
        rows.push(heading(url.clone()));
        for k in kernels {
            rows.push((
                kit::ContextItem::new(k.display_name.clone()).detail(k.language.clone()),
                Some(Pick::Server {
                    url: url.clone(),
                    name: k.name.clone(),
                    label: k.display_name.clone(),
                }),
            ));
        }
    }
    rows.push((
        kit::ContextItem::new("Jupyter Server\u{2026}").icon(IconName::Network),
        Some(Pick::Form),
    ));
    if tab.has_kernel() {
        rows.push((kit::ContextItem::separator(), None));
        rows.push((
            kit::ContextItem::new("Shut down the kernel")
                .tooltip("Ends the kernel. Its variables are lost, and the outputs stay."),
            Some(Pick::Shutdown),
        ));
    }
    let picks: Vec<Option<Pick>> = rows.iter().map(|(_, p)| p.clone()).collect();
    let items = rows.into_iter().map(|(i, _)| i).collect();
    let entity = cx.entity();
    let (k1, k2) = (key.clone(), key.clone());
    Some(
        kit::context_menu(
            eid("nb-picker", &key.1),
            gpui::point(px(at.0), px(at.1)),
            items,
            ui::indexed(&entity, move |this, index, window, cx| {
                view(cx, &k1).picker = None;
                match picks.get(index).cloned().flatten() {
                    Some(Pick::Start(id)) => {
                        let choice = KernelChoice::Candidate(id);
                        this.notebook_send(&k1, NotebookRequest::StartKernel { choice });
                    }
                    Some(Pick::Server { url, name, label }) => {
                        view(cx, &k1).confirm = Some(Confirm::Server { url, name, label });
                    }
                    Some(Pick::Detect) => this
                        .notebook_send(&k1, NotebookRequest::ResolveKernels { run_project: true }),
                    Some(Pick::Form) => open_server_form(&k1, window, cx),
                    Some(Pick::Shutdown) => {
                        let runs =
                            |t: &mut Tab| !t.active.is_empty() || t.kernel == KernelState::Busy;
                        match with_tab(cx, &k1, runs).unwrap_or_default() {
                            true => view(cx, &k1).confirm = Some(Confirm::Shutdown),
                            false => this.notebook_send(&k1, NotebookRequest::Shutdown),
                        }
                    }
                    None => {}
                }
                cx.notify();
            }),
            handler(&entity, move |_this, _w, cx| {
                view(cx, &k2).picker = None;
                cx.notify();
            }),
        )
        .into_any_element(),
    )
}

// ── the Jupyter Server form ────────────────────────────────────────────────────────────────

fn open_server_form(key: &Key, window: &mut Window, cx: &mut Context<AppState>) {
    let known = notebooks(cx)
        .tabs
        .get(key)
        .and_then(|t| t.server.as_ref())
        .map(|(url, _)| url.clone());
    let address = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("http://localhost:8888")
            .default_value(known.unwrap_or_default())
    });
    let token = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("Token")
            .masked(true)
    });
    for field in [&address, &token] {
        let k = key.clone();
        cx.subscribe_in(
            field,
            window,
            move |this: &mut AppState, _f, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    list_server(this, &k, window, cx);
                }
            },
        )
        .detach();
    }
    address.update(cx, |s, cx| s.focus(window, cx));
    view(cx, key).server = Some(ServerForm {
        address,
        token,
        asked: false,
    });
}

/// Ask for the kernels at the form's address. The token leaves the field at once: the host keeps
/// it, and an empty field later means the one it holds.
fn list_server(this: &mut AppState, key: &Key, window: &mut Window, cx: &mut Context<AppState>) {
    let Some((address, token)) = view(cx, key)
        .server
        .as_ref()
        .map(|s| (s.address.clone(), s.token.clone()))
    else {
        return;
    };
    let url = address.read(cx).value().trim().to_string();
    if url.is_empty() {
        return;
    }
    let typed = token.read(cx).value().to_string();
    token.update(cx, |s, cx| s.set_value("", window, cx));
    let secret = (!typed.trim().is_empty()).then(|| Secret::new(typed.trim().to_string()));
    with_tab(cx, key, |t| {
        t.server = None;
        t.notice = None;
    });
    if let Some(form) = view(cx, key).server.as_mut() {
        form.asked = true;
    }
    this.notebook_send(key, NotebookRequest::ListServer { url, token: secret });
    cx.notify();
}

fn server_form(key: &Key, window: &mut Window, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let (address, token, asked) = view(cx, key)
        .server
        .as_ref()
        .map(|s| (s.address.clone(), s.token.clone(), s.asked))?;
    let tab = notebooks(cx).tabs.get(key)?;
    let listed = tab.server.clone().filter(|_| asked);
    // The listing failed: the notice says why.
    let failed = tab.notice.as_ref().is_some_and(|(_, error)| *error);
    let (k1, k2) = (key.clone(), key.clone());
    let entity = cx.entity();
    let list = kit::primary_button(
        eid("nb-server-list", &key.1),
        None,
        "List kernels",
        move |_, window, cx| {
            let k = k1.clone();
            handler(&entity, move |this, window, cx| {
                list_server(this, &k, window, cx)
            })(window, cx)
        },
    );
    let close = button(
        eid("nb-server-x", &key.1),
        IconName::Close,
        "Close",
        true,
        cx,
        move |_this, window, cx| {
            view(cx, &k2).server = None;
            focus_list(&k2, window, cx);
        },
    );
    let mut band = frame::band("Jupyter Server".into(), theme::accent(), theme::surface())
        .gap_1()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(kit::text_field(
                    eid("nb-server-address", &key.1),
                    &address,
                    kit::Width::Fixed(px(280.)),
                    window,
                    cx,
                ))
                .child(kit::text_field(
                    eid("nb-server-token", &key.1),
                    &token,
                    kit::Width::Fixed(px(220.)),
                    window,
                    cx,
                ))
                .child(list)
                .child(close),
        );
    match listed {
        Some((url, kernels)) if kernels.is_empty() => {
            band = band.child(
                div()
                    .text_color(theme::text_muted())
                    .child(format!("No kernel at {url}")),
            );
        }
        Some((url, kernels)) => {
            let rows = kernels
                .into_iter()
                .map(|kernel| {
                    let (k, url) = (key.clone(), url.clone());
                    act(
                        eid2("nb-server-kernel", &key.1, &kernel.name),
                        None,
                        format!("{} \u{b7} {}", kernel.display_name, kernel.language),
                        cx,
                        move |_this, _w, cx| {
                            view(cx, &k).confirm = Some(Confirm::Server {
                                url: url.clone(),
                                name: kernel.name.clone(),
                                label: kernel.display_name.clone(),
                            });
                            cx.notify();
                        },
                    )
                })
                .collect();
            band = band.child(choices(rows));
        }
        None if asked && !failed => {
            band = band.child(kit::loading(
                eid("nb-server-wait", &key.1),
                Some("Listing the kernels\u{2026}"),
            ));
        }
        None => {}
    }
    Some(band.into_any_element())
}

/// The open confirmation, if any.
pub(super) fn dialog(
    key: &Key,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let confirm = view(cx, key).confirm.clone()?;
    let (title, message, label, danger) = match &confirm {
        Confirm::Reload => (
            "Reload the notebook",
            "Drop the unsaved changes and take the file on disk?".to_string(),
            "Reload",
            true,
        ),
        Confirm::Shutdown => (
            "Shut down the kernel",
            "A cell is running. Stop it and lose the variables of the kernel?".to_string(),
            "Shut down",
            true,
        ),
        Confirm::Server { url, label, .. } => (
            "Use a Jupyter Server",
            format!(
                "Run this notebook's code on {url}, with the kernel {label}? The code runs on \
                 that server, and its outputs come back here."
            ),
            "Use this server",
            false,
        ),
    };
    let entity = cx.entity();
    let (k1, k2) = (key.clone(), key.clone());
    Some(kit::confirm_modal(
        "nb-confirm",
        title,
        &message,
        label,
        danger,
        handler(&entity, move |this, window, cx| {
            let v = view(cx, &k1);
            v.confirm = None;
            match &confirm {
                // The open editor's text is one of the edits that go.
                Confirm::Reload => this.notebook_discard(&k1, cx),
                Confirm::Shutdown => this.notebook_send(&k1, NotebookRequest::Shutdown),
                Confirm::Server { url, name, .. } => {
                    v.server = None;
                    let choice = KernelChoice::Server {
                        url: url.clone(),
                        name: name.clone(),
                    };
                    this.notebook_send(&k1, NotebookRequest::StartKernel { choice });
                }
            }
            focus_list(&k1, window, cx);
            cx.notify();
        }),
        handler(&entity, move |_this, _w, cx| {
            view(cx, &k2).confirm = None;
            cx.notify();
        }),
        window,
    ))
}
