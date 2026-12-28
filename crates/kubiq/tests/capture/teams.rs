//! The Teams graph over several projects: missions, single agents and subagents, before and after
//! more of them start. Each scene is also measured: no two groups touch, and all of it is in view.

use super::*;
use kubiq::state::layout::Algo;

/// One agent of a scene: its name, its task by index, its parent by index, how many subagents.
type Card = (&'static str, Option<usize>, Option<usize>, usize);

/// One project of a scene. A task is its title and its mission by index.
struct Scene {
    name: &'static str,
    colour: usize,
    tasks: &'static [(&'static str, Option<usize>)],
    cards: &'static [Card],
}

const SCENES: [Scene; 3] = [
    Scene {
        name: "kubiq",
        colour: 2,
        tasks: &[
            ("Ship the session store", None),
            ("Schema and migrations", Some(0)),
            ("Token refresh path", Some(0)),
            ("Regression tests", Some(0)),
            ("Refit the terminal", None),
        ],
        cards: &[
            ("mission lead", Some(0), None, 2),
            ("schema", Some(1), Some(0), 3),
            ("migrations", Some(1), Some(1), 0),
            ("refresh", Some(2), Some(0), 5),
            ("tests", Some(3), Some(0), 1),
            ("terminal", Some(4), None, 0),
            ("solo researcher", None, None, 7),
            ("solo reviewer", None, None, 0),
        ],
    },
    Scene {
        name: "storefront",
        colour: 4,
        tasks: &[("Checkout rewrite", None), ("Payment form", Some(0))],
        cards: &[
            ("checkout lead", Some(0), None, 0),
            ("form", Some(1), Some(0), 4),
            ("validation", Some(1), Some(0), 0),
            ("solo profiler", None, None, 3),
        ],
    },
    Scene {
        name: "handbook",
        colour: 6,
        tasks: &[],
        cards: &[("editor", None, None, 2), ("proofreader", None, None, 0)],
    },
];

/// Give an agent `count` subagents more, numbered from `from`.
fn delegates(fx: &mut Fx, agent: AgentId, from: usize, count: usize) {
    for ix in from..from + count {
        let id = format!("d{ix}");
        let call = |id: String, title: String, kind, by: Option<String>| {
            ConvUpdate::ToolCall(ToolCallRecord {
                id,
                title,
                kind,
                status: ToolStatus::InProgress,
                content: Vec::new(),
                locations: Vec::new(),
                subagent: by.map(|id| Subagent {
                    id,
                    kind: Some("general-purpose".to_string()),
                    model: Some("claude-haiku".to_string()),
                    ..Default::default()
                }),
            })
        };
        let updates = [
            call(
                id.clone(),
                format!("Subtask {}", ix + 1),
                ToolKind::Delegate,
                None,
            ),
            call(
                format!("{id}-run"),
                "cargo check".to_string(),
                ToolKind::Other,
                Some(id),
            ),
        ];
        for (step, update) in updates.into_iter().enumerate() {
            fx.send(Message::ConversationUpdate {
                agent_id: agent,
                seq: (ix * 2 + step) as u64 + 1,
                update: Box::new(update),
                raw: None,
            });
        }
    }
}

fn frame(fx: &mut Fx) {
    fx.cx
        .update_window(fx.window, |_, window, cx| window.draw(cx).clear(cx))
        .unwrap();
    fx.cx.run_until_parked();
}

/// Open the project of a scene in the window and send its work. Answers its agents.
fn seed_scene(fx: &mut Fx, scene: &Scene, first: bool) -> (ProjectId, WorkSession, Vec<AgentId>) {
    let project = if first {
        fx.project
    } else {
        let mut snap = snapshot();
        snap.record.name = scene.name.to_string();
        snap.record.path = format!("/tmp/{}", scene.name);
        snap.record.colour = scene.colour as _;
        let id = snap.record.id;
        let window = fx.window.window_id();
        fx.cx.update(|cx| {
            let registry = cx.global_mut::<WindowRegistry>();
            registry.apply(snap);
            registry.open_in(window, id);
        });
        frame(fx);
        id
    };
    let session = WorkSession {
        id: SessionId::generate(),
        name: scene.name.to_string(),
        branch: "main".to_string(),
        worktree: false,
    };
    let mut tasks: Vec<TaskRecord> = Vec::new();
    for (title, mission) in scene.tasks {
        let mut task = a_task("K-1", title, Status::InProgress);
        task.session = Some(session.id);
        task.parent = mission.map(|ix| tasks[ix].id);
        tasks.push(task);
    }
    let mut agents: Vec<WorkAgent> = Vec::new();
    for (name, task, parent, _) in scene.cards {
        let mut card = agent(name, session.id, "main", Activity::Writing, "Claude Code");
        card.title = Some(name.to_string());
        card.task = task.map(|ix| tasks[ix].id);
        card.parent = parent.map(|ix| agents[ix].id);
        agents.push(card);
    }
    for card in &agents {
        fx.send(Message::ConversationStarted {
            project_id: project,
            agent: Box::new(card.clone()),
            session: session.clone(),
            accepts_input: true,
        });
    }
    let ids: Vec<AgentId> = agents.iter().map(|a| a.id).collect();
    fx.send(Message::WorkList {
        project_id: project,
        sessions: vec![session.clone()],
        agents,
        tasks,
    });
    for (id, card) in ids.iter().zip(scene.cards) {
        delegates(fx, *id, 0, card.3);
    }
    (project, session, ids)
}

/// Every group the canvas draws is clear of every other, and inside the frame.
fn check(fx: &Fx, scene: &str) {
    fx.state.read_with(&fx.cx, |state, cx| {
        let (work, view) = (state.teams_work(cx).unwrap(), state.teams(cx).unwrap());
        let mut groups: Vec<(String, (f32, f32, f32, f32))> = work
            .tasks
            .iter()
            .filter_map(|t| Some((t.title.clone(), view.bounds_of(&work, t.id)?)))
            .collect();
        groups.extend(
            work.agents
                .iter()
                .filter(|a| a.task.is_none())
                .map(|a| (a.name.clone(), view.solo_bounds(a.id, view.at(a)))),
        );
        for (ix, (one, a)) in groups.iter().enumerate() {
            for (two, b) in &groups[ix + 1..] {
                assert!(
                    a.0 + a.2 <= b.0 || b.0 + b.2 <= a.0 || a.1 + a.3 <= b.1 || b.1 + b.3 <= a.1,
                    "{scene}: {one} {a:?} and {two} {b:?} overlap"
                );
            }
        }
        let (x, y, w, h) = view.drawn_bounds(&work).unwrap();
        let (_, _, fw, fh) = view.frame.get();
        let left = (x * view.zoom + view.pan.0, y * view.zoom + view.pan.1);
        let right = (left.0 + w * view.zoom, left.1 + h * view.zoom);
        assert!(
            left.0 >= 0.0 && left.1 >= 0.0 && right.0 <= fw + 0.5 && right.1 <= fh + 0.5,
            "{scene}: {left:?} to {right:?} leaves the frame {fw}x{fh}"
        );
        println!(
            "{scene}: {} groups, zoom {:.2}, {w:.0}x{h:.0} in {fw:.0}x{fh:.0}",
            groups.len(),
            view.zoom
        );
    });
}

/// `KUBIQ_SHOTS` names the folder.
#[test]
#[ignore]
fn teams_capture() {
    for (w, h, size) in [(1440., 900., "wide"), (1000., 1000., "tall")] {
        for (algo, name) in [(Algo::Hex, "hex"), (Algo::Islands, "islands")] {
            let tag = format!("teams-{size}-{name}");
            let mut fx = open_sized(w, h);
            let state = fx.state.clone();
            let mut held = Vec::new();
            for (ix, scene) in SCENES.iter().enumerate() {
                held.push(seed_scene(&mut fx, scene, ix == 0));
            }
            for mode in [RailMode::TEAMS, RailMode::TEAMS_ALL] {
                let of = if mode == RailMode::TEAMS {
                    "one"
                } else {
                    "all"
                };
                fx.mode(mode);
                frame(&mut fx);
                let row = Algo::ALL.iter().position(|a| *a == algo).unwrap();
                state.update(&mut fx.cx, |s, cx| s.set_teams_layout(row, cx));
                fx.shot(&format!("{tag}-{of}"));
                check(&fx, &format!("{tag}-{of}"));
            }

            // More subagents on a card in the middle, and more agents, one at a time.
            let (project, session, ids) = held[0].clone();
            delegates(&mut fx, ids[4], 1, 6);
            frame(&mut fx);
            check(&fx, &format!("{tag}-ring"));
            for ix in 0..4 {
                let card = agent(
                    &format!("late {ix}"),
                    session.id,
                    "main",
                    Activity::Tools,
                    "Codex",
                );
                let id = card.id;
                fx.send(Message::ConversationStarted {
                    project_id: project,
                    agent: Box::new(card),
                    session: session.clone(),
                    accepts_input: true,
                });
                frame(&mut fx);
                delegates(&mut fx, id, 0, ix * 2);
                frame(&mut fx);
                check(&fx, &format!("{tag}-late{ix}"));
            }
            fx.shot(&format!("{tag}-grown"));
            check(&fx, &format!("{tag}-grown"));

            state.update(&mut fx.cx, |s, cx| s.tidy_teams(cx));
            fx.shot(&format!("{tag}-tidy"));
            check(&fx, &format!("{tag}-tidy"));
        }
    }
}
