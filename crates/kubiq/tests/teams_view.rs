//! The Teams screen's view logic, without a frame.
//!
//! Everything the graph decides — how it arranges itself, which cards are drawn, where a task's
//! container falls, what a drop means, which tasks a selection lists, how long a grain of sand
//! lasts — is arithmetic over plain data, so it is tested the way the explorer's tree and the
//! window registry are: on the state alone, seeded the way the host would have filled it.
//!
//! The records are `kubiq_proto::work`'s own and arrive through `WorkProjection`, which is what the
//! window does with a `WorkList`; the view over them is a `TeamsView`, which holds no records and
//! takes the projection as the first argument of every reader. Ids are minted rather than written
//! down — a `TaskId` is a ULID the host mints, so the fixture binds each one to a name and the
//! tests say `f.parser` where they used to say `2`.
//!
//! Positions are never asserted against the fixture, because the fixture has none. A test that
//! needs a card somewhere in particular puts it there with `place`, which is the same call a drag
//! makes.

use std::time::{Duration, Instant};

use kubiq::state::layout::{CARD_GAP_X, CARD_GAP_Y};
use kubiq::state::teams::{
    Algo, CARD_WIDTH, GRAIN_CEILING, GRAIN_LIFE, GROUP_LABEL, RING_PAD, TEAMS_CARD_HEIGHT,
    TeamsHeld, TeamsSelection, TeamsSpan, TeamsView, ZOOM_MAX, ZOOM_MIN,
};
use kubiq::state::work::WorkProjection;
use kubiq_proto::ids::{SessionId, TaskId};
use kubiq_proto::messages::AgentReach;
use kubiq_proto::work::{
    Activity, AgentId, AgentLease, Bucket, Priority, Shape, Status, Step, StepState, TaskRecord,
    WorkAgent, WorkSession,
};

fn session(id: SessionId, name: &str) -> WorkSession {
    WorkSession {
        id,
        name: name.to_string(),
        branch: "main".to_string(),
        worktree: false,
    }
}

fn agent(id: AgentId, session: SessionId, task: Option<TaskId>, name: &str) -> WorkAgent {
    WorkAgent {
        id,
        session,
        task,
        parent: None,
        name: name.to_string(),
        summary: None,
        title: None,
        definition: None,
        activity: Activity::Writing,
        branch: "main".to_string(),
        tokens: 10_000.0,
        harness: "Claude Code".to_string(),
        account: "work".to_string(),
        model: "Opus 4.6".to_string(),
        context_pct: 5,
        persistent: false,
        accept_all: false,
        restorable: false,
        debug_dump: None,
        run_dir: None,
        config_dir: None,
        control: Default::default(),
        thread: Vec::new(),
    }
}

/// The same card, doing something else. Written as a builder step so the fixture reads as a list of
/// agents rather than a list of mutations.
fn doing(mut agent: WorkAgent, activity: Activity) -> WorkAgent {
    agent.activity = activity;
    agent
}

fn task(id: TaskId, session: SessionId, title: &str, owners: &[Option<AgentId>]) -> TaskRecord {
    TaskRecord {
        id,
        session: Some(session),
        status: Status::Backlog,
        priority: Priority::Normal,
        shape: Some(Shape::Direct),
        kind: None,
        level: None,
        parent: None,
        references: Vec::new(),
        prerequisites: Vec::new(),
        attachments: Vec::new(),
        complexity: None,
        key: None,
        link: None,
        assigned_to: None,
        labels: Vec::new(),
        colour: None,
        title: title.to_string(),
        description: String::new(),
        steps: owners
            .iter()
            .enumerate()
            .map(|(ix, owner)| {
                let mut step = Step::new(format!("step-{ix}"));
                step.state = if ix == 0 {
                    StepState::Done
                } else {
                    StepState::Idle
                };
                step.owner = *owner;
                step
            })
            .collect(),
        comments: Vec::new(),
        approve: false,
        review_of: None,
        worker: None,
        auto_fails: 0,
        mission: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    }
}

/// A record the host has sent again, changed. The projection replaces on id, so this is the whole
/// of how anything in the work changes — nothing on this side edits a record in place.
fn edit_agent(work: &mut WorkProjection, id: AgentId, edit: impl FnOnce(&mut WorkAgent)) {
    let mut agent = work.agent(id).expect("the fixture has that agent").clone();
    edit(&mut agent);
    work.apply_agent(agent);
}

/// Whether two boxes, each `(x, y, w, h)`, overlap at all.
fn overlap(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> bool {
    let (ax, ay, aw, ah) = a;
    let (bx, by, bw, bh) = b;
    ax < bx + bw && bx < ax + aw && ay < by + bh && by < ay + ah
}

/// One project's work and the graph's view of it, with a name for every id in it.
struct Fixture {
    work: WorkProjection,
    view: TeamsView,
    refit: SessionId,
    spike: SessionId,
    writer: AgentId,
    waiter: AgentId,
    stopped: AgentId,
    broken: AgentId,
    loose: AgentId,
    plumbing: TaskId,
    parser: TaskId,
    elsewhere: TaskId,
    // A third session, added only for the arrangement tests: a hand-off across two containers
    // (`hq` → `wing`, for Tree) and a row wide enough to force a shelf to wrap (`barracks`, for
    // Packed). Nothing above reads any of it, so the original fixture's shape is unchanged.
    camp: SessionId,
    #[allow(dead_code)] // Named for the reader; only some arrangement tests read these ids.
    hq: TaskId,
    #[allow(dead_code)]
    wing: TaskId,
    #[allow(dead_code)]
    barracks: TaskId,
    #[allow(dead_code)]
    depot: TaskId,
}

/// Two sessions, three tasks, five agents — one in each bucket, and one in the other session that
/// nobody has given work to.
fn seeded() -> Fixture {
    let refit = SessionId::generate();
    let spike = SessionId::generate();
    let writer = AgentId::generate();
    let waiter = AgentId::generate();
    let stopped = AgentId::generate();
    let broken = AgentId::generate();
    let loose = AgentId::generate();
    let plumbing = TaskId::generate();
    let parser = TaskId::generate();
    let elsewhere = TaskId::generate();

    let camp = SessionId::generate();
    let hq = TaskId::generate();
    let wing = TaskId::generate();
    let barracks = TaskId::generate();
    let depot = TaskId::generate();
    let chief = AgentId::generate();
    let officer = AgentId::generate();
    let scout1 = AgentId::generate();
    let scout2 = AgentId::generate();
    let scout3 = AgentId::generate();
    let scout4 = AgentId::generate();
    let miner = AgentId::generate();
    let driller = AgentId::generate();

    let mut work = WorkProjection::empty();
    work.replace_all(
        vec![
            session(refit, "refit"),
            session(spike, "spike"),
            session(camp, "camp"),
        ],
        vec![
            doing(
                agent(writer, refit, Some(plumbing), "writer"),
                Activity::Writing,
            ),
            doing(
                agent(waiter, refit, Some(plumbing), "waiter"),
                Activity::NeedsYou,
            ),
            doing(
                agent(stopped, refit, Some(parser), "stopped"),
                Activity::Ended,
            ),
            doing(
                agent(broken, refit, Some(parser), "broken"),
                Activity::Failed,
            ),
            doing(agent(loose, spike, None, "loose"), Activity::Thinking),
            // `officer`'s container (`wing`) hangs under `chief`'s (`hq`) once its cards' parent
            // is read: `officer` answers to `chief`, and `chief` sits in `hq`.
            agent(chief, camp, Some(hq), "chief"),
            {
                let mut a = agent(officer, camp, Some(wing), "officer");
                a.parent = Some(chief);
                a
            },
            // Four peers in one container — a row wide enough that a shelf built to
            // `LAYOUT_WIDTH` has to wrap it onto its own row, which is what makes Packed's
            // folding of the row show up in the session's overall bounding box.
            agent(scout1, camp, Some(barracks), "scout1"),
            agent(scout2, camp, Some(barracks), "scout2"),
            agent(scout3, camp, Some(barracks), "scout3"),
            agent(scout4, camp, Some(barracks), "scout4"),
            // A hand-off chain, tall rather than wide, to round out the shapes `camp` packs.
            agent(miner, camp, Some(depot), "miner"),
            {
                let mut a = agent(driller, camp, Some(depot), "driller");
                a.parent = Some(miner);
                a
            },
        ],
        vec![
            task(plumbing, refit, "plumbing", &[Some(writer), Some(waiter)]),
            task(parser, refit, "parser", &[Some(stopped)]),
            task(elsewhere, spike, "elsewhere", &[Some(loose)]),
            task(hq, camp, "hq", &[Some(chief)]),
            task(wing, camp, "wing", &[Some(officer)]),
            task(
                barracks,
                camp,
                "barracks",
                &[Some(scout1), Some(scout2), Some(scout3), Some(scout4)],
            ),
            task(depot, camp, "depot", &[Some(miner), Some(driller)]),
        ],
    );

    let mut view = TeamsView::default();
    view.relayout(&work);
    Fixture {
        work,
        view,
        refit,
        spike,
        writer,
        waiter,
        stopped,
        broken,
        loose,
        plumbing,
        parser,
        elsewhere,
        camp,
        hq,
        wing,
        barracks,
        depot,
    }
}

/// The same fixture with the four cards of the first session put where the geometry tests want
/// them.
/// Whether two rectangles have no point in common but an edge.
fn apart(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> bool {
    a.0 + a.2 <= b.0 || b.0 + b.2 <= a.0 || a.1 + a.3 <= b.1 || b.1 + b.3 <= a.1
}

fn placed() -> Fixture {
    let mut f = seeded();
    f.view.place(&f.work, f.writer, (0.0, 0.0));
    f.view.place(&f.work, f.waiter, (400.0, 0.0));
    f.view.place(&f.work, f.stopped, (0.0, 400.0));
    f.view.place(&f.work, f.broken, (400.0, 400.0));
    f
}

/// Pointing the screen at the first agent belongs to whoever first learns there is one — the window
/// does it when a `WorkList` arrives. What the view guarantees on its own is the fallback: with
/// nothing selected the screen is about the first session, so a graph is never about no session.
#[test]
fn a_new_screen_selects_nothing_and_shows_the_first_session() {
    let f = seeded();
    assert_eq!(f.view.selection, None);
    assert_eq!(f.view.active_session(&f.work), Some(f.refit));
}

/// The screen opens on the whole of the work, and narrows only when asked to.
///
/// Which sessions are *drawn* is its own field, and it starts empty. Selecting a session does not
/// narrow the canvas by itself — the two questions came apart so that "show me all of it" could
/// stop meaning "stop looking at this".
#[test]
fn the_graph_opens_on_every_session_and_narrows_only_when_told_to() {
    let mut f = seeded();
    assert!(f.view.sessions.is_empty());
    assert!(f.view.visible(f.work.agent(f.writer).unwrap()));
    assert!(f.view.visible(f.work.agent(f.loose).unwrap()));

    // A selection on its own draws nothing away.
    f.view.selection = Some(TeamsSelection::Session(f.spike));
    assert!(f.view.visible(f.work.agent(f.writer).unwrap()));

    f.view.toggle_session(f.spike);
    assert!(!f.view.visible(f.work.agent(f.writer).unwrap()));
    assert!(f.view.visible(f.work.agent(f.loose).unwrap()));

    // And unticking it puts them back without touching what is selected.
    f.view.toggle_session(f.spike);
    assert!(f.view.visible(f.work.agent(f.writer).unwrap()));
    assert_eq!(f.view.selection, Some(TeamsSelection::Session(f.spike)));
}

/// A bucket pill narrows to its bucket, and a row with none lit narrows to nothing.
///
/// That is the way back from having turned them all off, and it is why any pill may be the last
/// one: an empty canvas nobody can undo is the failure the old "the last pill stays on" rule was
/// avoiding, and this avoids it without making a pill refuse a click.
#[test]
fn a_bucket_pill_hides_its_bucket_and_a_row_with_none_lit_hides_nothing() {
    let mut f = seeded();
    f.view.toggle_bucket(Bucket::Error);
    assert!(!f.view.showing(Bucket::Error));
    assert!(!f.view.visible(f.work.agent(f.broken).unwrap()));

    f.view.toggle_bucket(Bucket::Error);
    assert!(f.view.showing(Bucket::Error));

    // Every one of them off, which the row allows, and then everything is drawn again.
    for bucket in Bucket::all() {
        f.view.toggle_bucket(bucket);
    }
    assert!(f.view.buckets.is_empty());
    for bucket in Bucket::all() {
        assert!(f.view.showing(bucket), "{bucket:?} with no pill lit");
    }
    assert!(f.view.visible(f.work.agent(f.broken).unwrap()));
}

/// One control puts every filter back, and says whether it has anything to do.
#[test]
fn clearing_the_filters_draws_everything_and_knows_when_it_is_needed() {
    let mut f = seeded();
    assert!(!f.view.filtered(), "nothing is hidden to begin with");

    f.view.toggle_bucket(Bucket::Error);
    assert!(f.view.filtered());
    f.view.clear_filters();
    assert!(!f.view.filtered());

    f.view.toggle_session(f.spike);
    assert!(f.view.filtered());
    f.view.clear_filters();
    assert!(!f.view.filtered());
    assert!(f.view.sessions.is_empty());
    assert_eq!(f.view.buckets.len(), Bucket::all().len());
}

#[test]
fn the_graph_lays_itself_out_from_the_definitions_alone() {
    let mut f = seeded();
    f.view.set_algo(Algo::Radial, &f.work);

    // Two cards on one task, neither answering to the other: Radial folds them to the screen's
    // shape, so they sit either side by side or one over the other, a gap apart.
    let one = f.view.at_id(&f.work, f.writer).unwrap();
    let two = f.view.at_id(&f.work, f.waiter).unwrap();
    let beside = one.1 == two.1 && two.0 - one.0 == CARD_WIDTH + CARD_GAP_X;
    let below = one.0 == two.0 && two.1 - one.1 == TEAMS_CARD_HEIGHT + CARD_GAP_Y;
    assert!(beside || below, "a gap apart: {one:?} {two:?}");

    // A hand-off is a column: a card that answers to another in the same container goes under it.
    let session_id = SessionId::generate();
    let lead = AgentId::generate();
    let next = AgentId::generate();
    let handoff = TaskId::generate();
    let mut second = agent(next, session_id, Some(handoff), "next");
    second.parent = Some(lead);
    let mut chained = WorkProjection::empty();
    chained.replace_all(
        vec![session(session_id, "chain")],
        vec![agent(lead, session_id, Some(handoff), "lead"), second],
        vec![task(
            handoff,
            session_id,
            "handoff",
            &[Some(lead), Some(next)],
        )],
    );
    let mut view = TeamsView::default();
    view.relayout(&chained);
    let one = view.at_id(&chained, lead).unwrap();
    let two = view.at_id(&chained, next).unwrap();
    assert_eq!(one.0, two.0, "same column");
    assert_eq!(two.1 - one.1, TEAMS_CARD_HEIGHT + CARD_GAP_Y);

    // Two containers in the same session never overlap. Which side one is on is the frame's
    // business: the arrangement packs them to the shape of the canvas.
    let a = f.view.bounds_of(&f.work, f.plumbing).unwrap();
    let b = f.view.bounds_of(&f.work, f.parser).unwrap();
    assert!(apart(a, b), "containers are laid out clear of each other");
}

#[test]
fn tidying_puts_a_dragged_card_back() {
    let mut f = seeded();
    let home = f.view.at_id(&f.work, f.writer).unwrap();

    f.view.place(&f.work, f.writer, (2_000.0, 2_000.0));
    assert_eq!(f.view.at_id(&f.work, f.writer), Some((2_000.0, 2_000.0)));

    f.view.relayout(&f.work);
    assert_eq!(f.view.at_id(&f.work, f.writer), Some(home));
}

/// An arriving card is given a place of its own, and nothing already on the canvas moves — the
/// difference between `place_new` and `relayout`, which is the difference between a card arriving
/// and the user asking for a tidy.
///
/// That holds for a canvas with room for the arrival. The hand-placed fixture puts a container on
/// the cards a tidy left, and leaves no room for a second row between its two containers. So the
/// lower container goes farther down and the canvas is given its room first: an arrival also
/// parts what overlaps, and a container that grows into its neighbour moves the neighbour.
#[test]
fn a_new_card_is_placed_without_moving_what_is_already_drawn() {
    let mut f = placed();
    f.view.place(&f.work, f.stopped, (0.0, 700.0));
    f.view.place(&f.work, f.broken, (400.0, 700.0));
    f.view.make_room(&f.work);
    assert!(!f.view.make_room(&f.work), "room is made once");
    let drawn = [f.writer, f.waiter, f.stopped, f.broken];
    let before: Vec<(f32, f32)> = drawn
        .iter()
        .map(|id| f.view.at_id(&f.work, *id).unwrap())
        .collect();
    let origins: Vec<(f32, f32)> = [f.plumbing, f.parser, f.elsewhere]
        .iter()
        .map(|id| f.view.layout.task_origin(*id))
        .collect();

    let arriving = AgentId::generate();
    f.work
        .apply_agent(agent(arriving, f.refit, Some(f.plumbing), "just spawned"));
    f.view.absorb_new(&f.work);

    assert_ne!(
        f.view.layout.offset(arriving),
        (0.0, 0.0),
        "an arriving card gets a place rather than being left on its container's origin"
    );
    let at = f.view.at_id(&f.work, arriving).unwrap();
    assert!(
        before.iter().all(|was| *was != at),
        "and not the place of a card that is already drawn"
    );

    for (id, was) in drawn.iter().zip(&before) {
        assert_eq!(f.view.at_id(&f.work, *id).as_ref(), Some(was));
    }
    for (id, was) in [f.plumbing, f.parser, f.elsewhere].iter().zip(&origins) {
        assert_eq!(f.view.layout.task_origin(*id), *was);
    }
}

#[test]
fn a_container_is_the_box_round_the_cards_that_are_drawn() {
    let mut f = placed();
    let (x, y, w, h) = f
        .view
        .bounds_of(&f.work, f.plumbing)
        .expect("the first task has visible cards");
    // `RING_PAD` rather than `GROUP_PAD`: the container is the only outline round its cards (T-105).
    assert_eq!(x, -RING_PAD);
    assert_eq!(y, -RING_PAD - GROUP_LABEL);
    assert_eq!(w, 400.0 + CARD_WIDTH + RING_PAD * 2.0);
    assert_eq!(h, TEAMS_CARD_HEIGHT + RING_PAD * 2.0 + GROUP_LABEL);

    // A container with no cards in it has no box at all: nobody *serves* `elsewhere`, though an
    // agent owns a step in it. Being in another session is no longer a reason — the canvas draws
    // every session — so what else leaves a task boxless is a filter that hid all of its cards.
    assert!(f.view.bounds_of(&f.work, f.elsewhere).is_none());
    // `parser` is served by an ended card and a failed one, so turning both buckets off empties
    // it — with two pills still lit, so the row is genuinely filtering rather than cleared.
    f.view.toggle_bucket(Bucket::Ended);
    f.view.toggle_bucket(Bucket::Error);
    assert!(f.view.bounds_of(&f.work, f.parser).is_none());
}

/// Sessions take regions of their own, so a canvas drawing all of them is not a pile.
///
/// Each session used to be laid out from the same origin, which nothing noticed while the graph
/// drew one session at a time. It draws every session now, so the second one has to be clear of the
/// first — and an agent with no task, which is where a project manager coordinating everything
/// ends up, has to be clear of the containers too. Which side each is on is the frame's business.
#[test]
fn two_sessions_are_laid_out_clear_of_each_other() {
    let alpha = SessionId::generate();
    let beta = SessionId::generate();
    let one = AgentId::generate();
    let two = AgentId::generate();
    let boss = AgentId::generate();
    let first = TaskId::generate();
    let second = TaskId::generate();

    let mut work = WorkProjection::empty();
    work.replace_all(
        vec![session(alpha, "alpha"), session(beta, "beta")],
        vec![
            agent(one, alpha, Some(first), "one"),
            agent(two, beta, Some(second), "two"),
            // No task: the shape a project manager has, drawn above its session's containers.
            agent(boss, beta, None, "boss"),
        ],
        vec![
            task(first, alpha, "first", &[Some(one)]),
            task(second, beta, "second", &[Some(two)]),
        ],
    );
    let mut view = TeamsView::default();
    view.relayout(&work);

    let a = view.bounds_of(&work, first).unwrap();
    let b = view.bounds_of(&work, second).unwrap();
    assert!(
        apart(a, b),
        "beta's container is not on alpha's: {a:?} {b:?}"
    );

    // And the loose card is inside neither container.
    let at = view.at_id(&work, boss).unwrap();
    let card = (at.0, at.1, CARD_WIDTH, TEAMS_CARD_HEIGHT);
    assert!(apart(card, a), "the unowned card clears alpha");
    assert!(apart(card, b), "and beta");
}

/// An agent coordinating the whole project parents each session's master, and the graph draws that.
///
/// Two things have to hold for the tree to read as a tree. A master answering to a parent **outside**
/// its container stays on the container's top row — otherwise every session's root would be pushed
/// down a level by a parent that is not in the box. And the row of agents with no task is stacked
/// rather than laid side by side, because that row holds a spawn tree of its own: an orchestrator
/// drawn beside its own child would send the connector sideways.
#[test]
fn an_orchestrator_parents_each_sessions_master_without_sinking_it() {
    let alpha = SessionId::generate();
    let beta = SessionId::generate();
    let boss = AgentId::generate();
    let scribe = AgentId::generate();
    let master = AgentId::generate();
    let worker = AgentId::generate();
    let job = TaskId::generate();

    // The orchestrator answers to nobody; the session's master answers to it; the worker answers to
    // the master. `scribe` shares the orchestrator's taskless row.
    let mut scribe_card = agent(scribe, alpha, None, "scribe");
    scribe_card.parent = Some(boss);
    let mut master_card = agent(master, beta, Some(job), "master");
    master_card.parent = Some(boss);
    let mut worker_card = agent(worker, beta, Some(job), "worker");
    worker_card.parent = Some(master);

    let mut work = WorkProjection::empty();
    work.replace_all(
        vec![session(alpha, "alpha"), session(beta, "beta")],
        vec![
            agent(boss, alpha, None, "boss"),
            scribe_card,
            master_card,
            worker_card,
        ],
        vec![task(job, beta, "job", &[Some(master)])],
    );
    let mut view = TeamsView::default();
    view.relayout(&work);

    // The master is on its container's top row even though its parent is outside the box, and the
    // worker is the level below it.
    let origin = view.layout.task_origin(job);
    let m = view.at_id(&work, master).unwrap();
    let w = view.at_id(&work, worker).unwrap();
    assert_eq!(m.1, origin.1, "the master sits on the container's top row");
    assert_eq!(
        w.1 - m.1,
        TEAMS_CARD_HEIGHT + CARD_GAP_Y,
        "the worker is under it"
    );

    // And the taskless row stacks: the child is under the orchestrator, not beside it.
    let b = view.at_id(&work, boss).unwrap();
    let sc = view.at_id(&work, scribe).unwrap();
    assert_eq!(
        sc.1 - b.1,
        TEAMS_CARD_HEIGHT + CARD_GAP_Y,
        "stacked, not in a row"
    );
    assert_eq!(b.0, sc.0, "and in the same column");
}

/// **Position is the interface's own fact, membership is the host's.** A drop answers the card and
/// the container it landed in, for the caller to send as an `AssignAgent`, and changes nothing
/// about the work: the card is still recorded against the task it came from until the host says
/// otherwise. What the drop does write is the offset, against the container it landed in — so the
/// card is where it was let go of the moment the answer comes back.
#[test]
fn a_card_dropped_in_another_container_answers_the_pair_and_moves_no_membership() {
    let mut f = placed();
    edit_agent(&mut f.work, f.stopped, |a| a.parent = Some(f.writer));

    f.view
        .start_carry(TeamsHeld::Agent(f.stopped), (10.0, 10.0));
    // Into the middle of the first task's container.
    f.view.carry_to(
        &f.work,
        (200.0, 0.0),
        Some((0.0, 0.0)),
        Instant::now(),
        None,
    );
    assert_eq!(f.view.carry.as_ref().unwrap().over, Some(f.plumbing));

    assert_eq!(
        f.view.end_carry(&f.work),
        Some((f.stopped, f.plumbing)),
        "the drop is a request, not a result"
    );
    assert!(f.view.carry.is_none());

    let dropped = f.work.agent(f.stopped).unwrap();
    assert_eq!(
        dropped.task,
        Some(f.parser),
        "the card is still recorded where it was until the host answers"
    );
    assert_eq!(
        dropped.parent,
        Some(f.writer),
        "and still answers to whoever spawned it"
    );

    // The host confirms, and the offset written at the drop puts the card back under the pointer.
    edit_agent(&mut f.work, f.stopped, |a| a.task = Some(f.plumbing));
    assert_eq!(
        f.view.at_id(&f.work, f.stopped),
        Some((200.0, 0.0)),
        "re-anchoring to the new container leaves it where it was let go of"
    );
}

#[test]
fn a_card_dropped_on_open_ground_only_moves() {
    let mut f = placed();
    f.view.start_carry(TeamsHeld::Agent(f.writer), (0.0, 0.0));
    // Far outside every container, including the one it started in — a carried card is left out
    // of the boxes it is tested against, so it does not sit inside its own.
    f.view.carry_to(
        &f.work,
        (2_000.0, 2_000.0),
        Some((0.0, 0.0)),
        Instant::now(),
        None,
    );
    assert_eq!(f.view.carry.as_ref().unwrap().over, None);
    assert_eq!(f.view.end_carry(&f.work), None);
    assert_eq!(
        f.work.agent(f.writer).unwrap().task,
        Some(f.plumbing),
        "still its own task"
    );
    assert_eq!(f.view.at_id(&f.work, f.writer), Some((2_000.0, 2_000.0)));
}

#[test]
fn a_carried_container_takes_everything_in_it() {
    let mut f = placed();
    let cards = [f.writer, f.waiter, f.stopped, f.broken];
    let before: Vec<(f32, f32)> = cards
        .iter()
        .map(|id| f.view.at_id(&f.work, *id).unwrap())
        .collect();
    let (x, y, w, h) = f.view.bounds_of(&f.work, f.plumbing).unwrap();

    f.view.start_carry(TeamsHeld::Task(f.plumbing), (0.0, 0.0));
    f.view.carry_to(
        &f.work,
        (x + 300.0, y + 120.0),
        Some((0.0, 0.0)),
        Instant::now(),
        None,
    );

    // The box went exactly where it was put, and kept its size.
    assert_eq!(
        f.view.bounds_of(&f.work, f.plumbing),
        Some((x + 300.0, y + 120.0, w, h))
    );

    // Its two cards moved with it, by the same amount, and nothing else moved at all.
    for id in [f.writer, f.waiter] {
        let ix = cards.iter().position(|c| *c == id).unwrap();
        let at = f.view.at_id(&f.work, id).unwrap();
        let was = before[ix];
        assert_eq!((at.0 - was.0, at.1 - was.1), (300.0, 120.0));
    }
    for id in [f.stopped, f.broken] {
        let ix = cards.iter().position(|c| *c == id).unwrap();
        assert_eq!(f.view.at_id(&f.work, id), Some(before[ix]));
    }

    // A container is not filed inside another container, so putting it down asks for nothing.
    assert_eq!(f.view.carry.as_ref().unwrap().over, None);
    assert_eq!(f.view.end_carry(&f.work), None);
    assert_eq!(f.work.agent(f.writer).unwrap().task, Some(f.plumbing));
}

#[test]
fn carrying_lays_sand_that_runs_out() {
    let mut f = seeded();
    let start = Instant::now();

    f.view.start_carry(TeamsHeld::Agent(f.writer), (0.0, 0.0));
    for step in 0..5 {
        let d = step as f32 * 10.0;
        f.view.carry_to(&f.work, (d, d), Some((d, d)), start, None);
    }
    assert_eq!(f.view.sand.len(), 5);
    assert!(
        f.view.settle_sand(start),
        "fresh grains are still owed frames"
    );

    let later = start + GRAIN_LIFE + Duration::from_millis(1);
    assert!(!f.view.settle_sand(later));
    assert!(f.view.sand.is_empty());

    // Reduced motion asks for no trail, and the card still moves.
    f.view.start_carry(TeamsHeld::Agent(f.writer), (0.0, 0.0));
    f.view.carry_to(&f.work, (90.0, 90.0), None, start, None);
    assert!(f.view.sand.is_empty());
    assert_eq!(f.view.at_id(&f.work, f.writer), Some((90.0, 90.0)));
}

#[test]
fn the_sand_is_capped() {
    let mut f = seeded();
    let now = Instant::now();
    f.view.start_carry(TeamsHeld::Agent(f.writer), (0.0, 0.0));
    for step in 0..1_000 {
        let d = step as f32;
        f.view.carry_to(&f.work, (d, d), Some((d, d)), now, None);
    }
    assert!(f.view.sand.len() <= GRAIN_CEILING);
}

#[test]
fn the_tasks_listed_follow_the_selection() {
    let mut f = seeded();

    f.view.selection = Some(TeamsSelection::Session(f.refit));
    let ids: Vec<TaskId> = f.view.listed_tasks(&f.work).iter().map(|t| t.id).collect();
    assert_eq!(
        ids,
        vec![f.plumbing, f.parser],
        "a session lists every task in it"
    );

    f.view.selection = Some(TeamsSelection::Agent(f.stopped));
    let ids: Vec<TaskId> = f.view.listed_tasks(&f.work).iter().map(|t| t.id).collect();
    assert_eq!(
        ids,
        vec![f.parser],
        "an agent lists the tasks it has a step in"
    );
}

#[test]
fn zoom_is_clamped_at_both_ends() {
    let mut f = seeded();
    for _ in 0..50 {
        f.view.zoom_by(-1.0);
    }
    assert_eq!(f.view.zoom, ZOOM_MIN);
    for _ in 0..50 {
        f.view.zoom_by(1.0);
    }
    assert_eq!(f.view.zoom, ZOOM_MAX);
}

// ── The arrangements ───────────────────────────────────────────

/// Whichever arrangement is chosen, the same three things stay true: two containers in one
/// session never overlap, a card sits inside its own container's box, and a task with no cards
/// still gets a place to hang a dropped card off.
#[test]
fn every_arrangement_keeps_the_geometry_sound() {
    let mut f = seeded();

    for algo in Algo::ALL {
        f.view.set_algo(algo, &f.work);

        for session in [f.refit, f.spike, f.camp] {
            let boxes: Vec<(f32, f32, f32, f32)> = f
                .work
                .tasks
                .iter()
                .filter(|t| t.session == Some(session))
                .filter_map(|t| f.view.bounds_of(&f.work, t.id))
                .collect();
            for i in 0..boxes.len() {
                for j in i + 1..boxes.len() {
                    assert!(
                        !overlap(boxes[i], boxes[j]),
                        "{}: two containers of one session overlap: {:?} vs {:?}",
                        algo.label(),
                        boxes[i],
                        boxes[j]
                    );
                }
            }
        }

        for a in &f.work.agents {
            let Some(task) = a.task else { continue };
            let (bx, by, bw, bh) = f
                .view
                .bounds_of(&f.work, task)
                .expect("a served container has a box");
            let (cx, cy) = f.view.at(a);
            assert!(
                cx >= bx - 0.01 && cx + CARD_WIDTH <= bx + bw + 0.01,
                "{}: {} sits outside its container on x: card at {cx}, box [{bx}, {}]",
                algo.label(),
                a.name,
                bx + bw
            );
            assert!(
                cy >= by - 0.01 && cy + TEAMS_CARD_HEIGHT <= by + bh + 0.01,
                "{}: {} sits outside its container on y: card at {cy}, box [{by}, {}]",
                algo.label(),
                a.name,
                by + bh
            );
        }

        let origin = f.view.layout.task_origin(f.elsewhere);
        assert!(
            origin.0 > 0.0 && origin.1 > 0.0,
            "{}: the cardless task still gets a place on the canvas",
            algo.label()
        );
    }
}

/// Choosing an arrangement is not a separate step from laying it out: it both records the choice
/// and throws the arrangement away and recomputes it, so a card the user had dragged off comes
/// back home the moment the arrangement is picked — even to the same arrangement it already had.
#[test]
fn choosing_an_arrangement_lays_out_and_brings_a_dragged_card_home() {
    let mut f = seeded();
    f.view.set_algo(Algo::Hex, &f.work);
    assert_eq!(f.view.algo, Algo::Hex);
    let home = f.view.at_id(&f.work, f.writer).unwrap();

    f.view.place(&f.work, f.writer, (2_000.0, 2_000.0));
    assert_eq!(f.view.at_id(&f.work, f.writer), Some((2_000.0, 2_000.0)));

    f.view.set_algo(Algo::Hex, &f.work);
    assert_eq!(f.view.at_id(&f.work, f.writer), Some(home));
}

/// Switching the arrangement is not cosmetic: at least one card genuinely moves.
#[test]
fn switching_the_arrangement_actually_moves_a_card() {
    let mut f = seeded();
    let under_radial = f.view.at_id(&f.work, f.waiter).unwrap();

    f.view.set_algo(Algo::Hex, &f.work);
    let under_hex = f.view.at_id(&f.work, f.waiter).unwrap();

    assert_ne!(
        under_radial, under_hex,
        "waiter sits somewhere different under Hex than under Radial"
    );
}

/// Pan has no bound, and a zoom keeps the canvas point under the pointer where it was.
#[test]
fn pan_is_unbounded_and_zoom_holds_the_point_under_the_pointer() {
    let mut f = seeded();
    f.view.pan_by((-50_000.0, 80_000.0));
    assert_eq!(f.view.pan, (-50_000.0, 80_000.0));

    f.view.pan = (30.0, -20.0);
    f.view.zoom = 1.0;
    let anchor = (200.0, 150.0);
    let before = f.view.to_canvas(anchor);
    f.view.zoom_at(1.5, anchor);
    let after = f.view.to_canvas(anchor);
    assert!((before.0 - after.0).abs() < 1e-3 && (before.1 - after.1).abs() < 1e-3);
    assert!((f.view.zoom - 1.5).abs() < 1e-6);

    f.view.zoom_at(1_000.0, anchor);
    assert_eq!(f.view.zoom, ZOOM_MAX);
    f.view.zoom_at(1.0e-6, anchor);
    assert_eq!(f.view.zoom, ZOOM_MIN);
}

// ── The overall agents of All Teams (`D326`) ───────────────────

const NOW: i64 = 1_000_000;

fn copy_of(work: &WorkProjection) -> WorkProjection {
    WorkProjection {
        sessions: work.sessions.clone(),
        agents: work.agents.clone(),
        tasks: work.tasks.clone(),
        loaded: work.loaded,
    }
}

/// An agent that sees every open project, in a session of its own as its own project has.
fn an_overall(work: &mut WorkProjection, name: &str) -> AgentId {
    let id = AgentId::generate();
    let mut record = agent(id, SessionId::generate(), None, name);
    record.control.reach = AgentReach::Kubiq;
    work.agents.push(record);
    id
}

fn lease(to: AgentId, until: i64) -> AgentLease {
    AgentLease {
        what: "Message an agent".to_string(),
        to: Some(to),
        until,
    }
}

/// The left, the top and the right of everything that All Teams fences.
fn fences(view: &TeamsView, work: &WorkProjection) -> (f32, f32, f32) {
    let boxes = work
        .tasks
        .iter()
        .filter_map(|task| view.bounds_of(work, task.id));
    let alone = view.fenced_alone(work, TeamsSpan::Window);
    let alone = alone
        .iter()
        .map(|id| view.solo_bounds(*id, view.at_id(work, *id).unwrap()));
    boxes
        .chain(alone)
        .fold((f32::MAX, f32::MAX, f32::MIN), |held, (x, y, w, _)| {
            (held.0.min(x), held.1.min(y), held.2.max(x + w))
        })
}

fn is_above_and_centred(view: &TeamsView, work: &WorkProjection, row: &[AgentId], why: &str) {
    let (left, top, right) = fences(view, work);
    let spots: Vec<(f32, f32)> = row
        .iter()
        .map(|id| view.at_id(work, *id).unwrap())
        .collect();
    for spot in &spots {
        assert!(
            spot.1 + TEAMS_CARD_HEIGHT < top,
            "{why}: a card is not above {top}"
        );
        assert_eq!(spot.1, spots[0].1, "{why}: the cards are not in one row");
    }
    let middle = (spots[0].0 + spots[spots.len() - 1].0 + CARD_WIDTH) / 2.0;
    assert!(
        (middle - (left + right) / 2.0).abs() < 0.1,
        "{why}: the row is centred on {middle}, the fences on {}",
        (left + right) / 2.0
    );
    for pair in spots.windows(2) {
        assert!(
            pair[0].0 + CARD_WIDTH < pair[1].0,
            "{why}: two cards overlap"
        );
    }
}

/// In every arrangement, the overall agents stand above all the fences, and no fence moves for them.
#[test]
fn an_overall_agent_stands_above_every_fence_in_every_arrangement() {
    let f = seeded();
    for algo in Algo::ALL {
        let mut plain = TeamsView::over_window();
        plain.set_algo(algo, &f.work);

        let mut work = copy_of(&f.work);
        let first = an_overall(&mut work, "kubiq");
        // A task does not put it in a container.
        edit_agent(&mut work, first, |agent| agent.task = Some(f.plumbing));
        let mut view = TeamsView::over_window();
        view.set_algo(algo, &work);
        is_above_and_centred(&view, &work, &[first], algo.label());
        assert!(!view.fenced_alone(&work, TeamsSpan::Window).contains(&first));

        let second = an_overall(&mut work, "kubiq 2");
        view.relayout(&work);
        is_above_and_centred(&view, &work, &[first, second], algo.label());

        for record in &f.work.agents {
            assert_eq!(view.at(record), plain.at(record), "{}", algo.label());
        }
        for task in &f.work.tasks {
            assert_eq!(
                view.bounds_of(&work, task.id),
                plain.bounds_of(&f.work, task.id)
            );
        }
    }
}

/// Cards arrive one at a time, and the overall agent can be the first. It follows the fences until
/// the user moves it. A dragged fence does not pull it along, and it is in view when the screen opens.
#[test]
fn an_overall_agent_that_arrives_first_ends_above_the_fences() {
    let f = seeded();
    let mut work = copy_of(&f.work);
    work.agents.clear();
    let boss = an_overall(&mut work, "kubiq");
    let mut view = TeamsView::over_window();
    view.absorb_new(&work);
    for record in &f.work.agents {
        work.agents.push(record.clone());
        view.absorb_new(&work);
    }
    is_above_and_centred(&view, &work, &[boss], "arrived first");
    let at = view.at_id(&work, boss).unwrap();
    view.frame.set((0.0, 0.0, 900.0, 600.0));
    view.fit(&work);
    assert!(at.1 * view.zoom + view.pan.1 >= 0.0, "the card is in view");

    view.place(&work, f.loose, (5_000.0, -5_000.0));
    view.absorb_new(&work);
    assert_eq!(view.at_id(&work, boss), Some(at), "a drag does not move it");

    view.place(&work, boss, (7.0, 9.0));
    view.pan = (3.0, 4.0);
    work.agents
        .push(agent(AgentId::generate(), f.refit, None, "late"));
    view.absorb_new(&work);
    assert_eq!(view.at_id(&work, boss), Some((7.0, 9.0)));
    assert_eq!(view.pan, (3.0, 4.0), "the pan is the user's");
}

/// A solid line to each child in any session, a dashed one for a lease that still has time, and
/// none for an agent that is only seen, for a lease that ended, or to a card that is hidden.
#[test]
fn an_overall_agent_has_a_line_only_to_what_it_controls() {
    let mut f = seeded();
    let boss = an_overall(&mut f.work, "kubiq");
    edit_agent(&mut f.work, f.writer, |agent| agent.parent = Some(boss));
    edit_agent(&mut f.work, f.loose, |agent| agent.parent = Some(boss));
    edit_agent(&mut f.work, boss, |agent| {
        agent.control.leases = vec![
            lease(f.waiter, NOW + 1),
            lease(f.waiter, NOW + 2),
            lease(f.writer, NOW + 1),
            lease(f.stopped, NOW),
            AgentLease {
                what: "Start agents".to_string(),
                to: None,
                until: NOW + 1,
            },
        ];
    });
    let mut view = TeamsView::over_window();
    view.relayout(&f.work);
    let from_boss = |view: &TeamsView, now| -> Vec<(AgentId, bool)> {
        view.ties(&f.work, now)
            .into_iter()
            .filter(|tie| tie.from == boss)
            .map(|tie| (tie.to, tie.leased))
            .collect()
    };
    assert_eq!(
        from_boss(&view, NOW),
        vec![(f.writer, false), (f.loose, false), (f.waiter, true)]
    );
    assert_eq!(
        from_boss(&view, NOW + 2),
        vec![(f.writer, false), (f.loose, false)],
        "a lease that ended has no line"
    );

    // The filters hide the cards and the lines to them, and never the overall agent.
    view.toggle_session(f.spike);
    assert!(view.visible(f.work.agent(boss).unwrap()));
    assert_eq!(from_boss(&view, NOW), vec![(f.loose, false)]);
    view.buckets = vec![Bucket::Error];
    assert!(view.visible(f.work.agent(boss).unwrap()));
    assert!(from_boss(&view, NOW).is_empty());
}

/// No container takes an overall agent, whatever it is dropped on.
#[test]
fn an_overall_agent_is_never_filed_into_a_task() {
    let mut f = seeded();
    let boss = an_overall(&mut f.work, "kubiq");
    let mut view = TeamsView::over_window();
    view.relayout(&f.work);
    let (x, y, w, h) = view.bounds_of(&f.work, f.parser).unwrap();
    let inside = (
        x + (w - CARD_WIDTH) / 2.0,
        y + (h - TEAMS_CARD_HEIGHT) / 2.0,
    );
    view.start_carry(TeamsHeld::Agent(boss), (0.0, 0.0));
    view.carry_to(&f.work, inside, None, Instant::now(), None);
    assert_eq!(view.carry.as_ref().unwrap().over, None);
    assert_eq!(view.end_carry(&f.work), None);
    assert_eq!(view.at_id(&f.work, boss), Some(inside));
}

/// In the `Teams` of one project an agent of that reach is a card like any other: packed, filtered,
/// and with no dashed line.
#[test]
fn the_teams_of_one_project_treats_an_overall_agent_as_any_card() {
    let mut f = seeded();
    let boss = an_overall(&mut f.work, "kubiq");
    edit_agent(&mut f.work, f.writer, |agent| agent.parent = Some(boss));
    let mut ordinary = copy_of(&f.work);
    edit_agent(&mut f.work, boss, |agent| {
        agent.control.leases = vec![lease(f.waiter, NOW + 1)]
    });
    edit_agent(&mut ordinary, boss, |agent| {
        agent.control = Default::default()
    });

    for algo in Algo::ALL {
        f.view.set_algo(algo, &f.work);
        let mut before = TeamsView::default();
        before.set_algo(algo, &ordinary);
        for record in &ordinary.agents {
            assert_eq!(f.view.at_id(&f.work, record.id), Some(before.at(record)));
        }
        assert_eq!(f.view.ties(&f.work, NOW), before.ties(&ordinary, NOW));
    }
    assert_eq!(f.view.pan, (0.0, 0.0));
    f.view.toggle_session(f.refit);
    assert!(!f.view.visible(f.work.agent(boss).unwrap()));
}

/// Fit reads the frame: the whole graph is inside it and centred, wherever its cards are, and a
/// small graph is not enlarged.
#[test]
fn fit_puts_the_whole_graph_in_the_frame() {
    let mut f = seeded();
    for frame in [(1440.0, 800.0), (500.0, 900.0), (300.0, 200.0)] {
        f.view.frame.set((60.0, 90.0, frame.0, frame.1));
        f.view.relayout(&f.work);
        f.view.pan = (-9_000.0, 4_000.0);
        f.view.fit(&f.work);
        let (x, y, w, h) = f.view.drawn_bounds(&f.work).expect("cards are drawn");
        let zoom = f.view.zoom;
        let (left, top) = (x * zoom + f.view.pan.0, y * zoom + f.view.pan.1);
        assert!(left >= 0.0 && top >= 0.0 && zoom <= 1.0, "{frame:?}");
        assert!((left * 2.0 + w * zoom - frame.0).abs() < 0.1, "{frame:?}");
        assert!((top * 2.0 + h * zoom - frame.1).abs() < 0.1, "{frame:?}");
    }
}

/// The view follows the graph until the user moves it, and Fit turns that on again.
#[test]
fn the_view_follows_the_graph_until_the_user_moves_it() {
    let mut f = seeded();
    f.view.frame.set((0.0, 0.0, 1440.0, 800.0));
    f.view.settle_view(&f.work);
    let wide = f.view.zoom;
    f.view.frame.set((0.0, 0.0, 500.0, 400.0));
    f.view.settle_view(&f.work);
    assert!(f.view.zoom < wide, "a smaller frame zooms out");

    f.view.pan_by((10.0, 0.0));
    let held = (f.view.zoom, f.view.pan);
    f.view.frame.set((0.0, 0.0, 1440.0, 800.0));
    f.view.settle_view(&f.work);
    assert_eq!((f.view.zoom, f.view.pan), held, "a hand-moved view stays");
}

/// The host can file a card under another task with no drag. The card then takes a place in the
/// new container, and the containers stay apart.
#[test]
fn a_card_the_host_files_under_a_task_joins_its_container() {
    let session_id = SessionId::generate();
    let (one, two) = (TaskId::generate(), TaskId::generate());
    let ids: Vec<AgentId> = (0..4).map(|_| AgentId::generate()).collect();
    let mut work = WorkProjection::empty();
    work.replace_all(
        vec![session(session_id, "s")],
        vec![
            agent(ids[0], session_id, Some(one), "a"),
            agent(ids[1], session_id, Some(two), "b"),
            agent(ids[2], session_id, None, "free"),
            agent(ids[3], session_id, None, "other"),
        ],
        vec![
            task(one, session_id, "one", &[]),
            task(two, session_id, "two", &[]),
        ],
    );
    let mut view = TeamsView::default();
    for id in &ids {
        view.rings
            .insert(*id, (0..5).map(|n| n.to_string()).collect());
    }
    view.relayout(&work);
    for home in [Some(one), Some(two), None] {
        edit_agent(&mut work, ids[2], |agent| agent.task = home);
        view.absorb_new(&work);
        let mut groups: Vec<(f32, f32, f32, f32)> = [one, two]
            .iter()
            .filter_map(|task| view.bounds_of(&work, *task))
            .collect();
        groups.extend(
            work.agents
                .iter()
                .filter(|agent| agent.task.is_none())
                .map(|agent| view.solo_bounds(agent.id, view.at(agent))),
        );
        for (ix, a) in groups.iter().enumerate() {
            for b in &groups[ix + 1..] {
                assert!(!overlap(*a, *b), "{home:?}: {a:?} and {b:?}");
            }
        }
        if let Some(task) = home {
            let (_, _, w, h) = view.bounds_of(&work, task).unwrap();
            assert!(w < 1700.0 && h < 1700.0, "a tight container: {w}x{h}");
        }
    }
}
