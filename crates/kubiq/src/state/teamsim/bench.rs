//! The numbers and the pictures an arrangement is judged by.
//!
//! Every scenario in `_tools/teamsim/scenarios/` is laid out by the real engine, measured, and
//! drawn as an SVG under `target/teamsim/`. The tests here are the ones that hold the engine to
//! "nothing overlaps", for a tidy and for every step of a graph that grows.
//!
//! `cargo test -p kubiq --lib bench::dump -- --ignored --nocapture` writes the pictures and prints
//! the table.

use std::fmt::Write as _;
use std::path::PathBuf;

use super::*;
use crate::state::layout::{EPS, RING_PAD};
use crate::state::route;

/// The two frames every number is taken at: a wide screen and a nearly square one.
pub const FRAMES: [(f32, f32); 2] = [(1_440.0, 800.0), (1_000.0, 900.0)];

fn scenario_dir() -> PathBuf {
    std::env::var("TEAMSIM_SCENARIOS")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tools/teamsim/scenarios")
        })
}

/// Every scenario file, sorted by name.
pub fn scenarios() -> Vec<Scenario> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(scenario_dir())
        .expect("the scenario folder")
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    paths.sort();
    paths
        .iter()
        .map(|path| {
            let source = std::fs::read_to_string(path).expect("a readable scenario");
            Scenario::parse(&source).unwrap_or_else(|failed| panic!("{path:?}: {failed}"))
        })
        .collect()
}

/// One scenario, read for one frame.
pub fn framed(scenario: &Scenario, frame: (f32, f32)) -> Scenario {
    let mut scenario = scenario.clone();
    scenario.viewport = Viewport {
        w: frame.0,
        h: frame.1,
    };
    scenario
}

fn inside(a: Rect, b: Rect, slack: f32) -> bool {
    a.0 + slack < b.0 + b.2
        && b.0 + slack < a.0 + a.2
        && a.1 + slack < b.1 + b.3
        && b.1 + slack < a.1 + a.3
}

fn holds(rect: Rect, at: (f32, f32), grow: f32) -> bool {
    at.0 > rect.0 - grow
        && at.0 < rect.0 + rect.2 + grow
        && at.1 > rect.1 - grow
        && at.1 < rect.1 + rect.3 + grow
}

/// What one arrangement measures.
pub struct Measure {
    /// The rectangle round everything drawn.
    pub bounds: Rect,
    /// The zoom at which that rectangle fits the frame.
    pub zoom: f32,
    /// The part of the frame the cards and the delegates cover at that zoom.
    pub fill: f32,
    /// Pairs of fences that overlap, and pairs of blocks that overlap.
    pub overlaps: usize,
    /// Connectors that run across a block that is neither of their ends.
    pub crossings: usize,
    pub links: usize,
}

/// The fences that must stay clear of each other: every container, and every card outside one.
pub fn units(sim: &Sim, drawing: &Drawing) -> Vec<Rect> {
    let mut out: Vec<Rect> = drawing.tasks.iter().map(|group| group.rect).collect();
    for card in &drawing.cards {
        let row = &sim.scenario.agents[card.agent];
        let boxed = row
            .task
            .as_deref()
            .is_some_and(|task| sim.task_fence(task).is_some());
        if boxed {
            continue;
        }
        let ring = drawing
            .rings
            .iter()
            .find(|group| group.ix == card.agent)
            .map(|group| group.rect)
            .unwrap_or(card.rect);
        out.push((
            ring.0 - RING_PAD,
            ring.1 - RING_PAD,
            ring.2 + RING_PAD * 2.0,
            ring.3 + RING_PAD * 2.0,
        ));
    }
    out
}

/// Every block: the cards, then the delegates.
pub fn blocks(drawing: &Drawing) -> Vec<Rect> {
    drawing
        .cards
        .iter()
        .map(|card| card.rect)
        .chain(drawing.subs.iter().map(|sub| sub.rect))
        .collect()
}

/// How many pairs of fences overlap, plus how many pairs of blocks do.
pub fn overlaps(sim: &Sim, drawing: &Drawing) -> usize {
    let mut count = 0;
    for set in [units(sim, drawing), blocks(drawing)] {
        for i in 0..set.len() {
            for j in i + 1..set.len() {
                if inside(set[i], set[j], EPS * 4.0) {
                    count += 1;
                }
            }
        }
    }
    count
}

/// How many connectors run across a block that is neither of their ends.
pub fn crossings(drawing: &Drawing) -> usize {
    let blocks = blocks(drawing);
    drawing
        .edges
        .iter()
        .filter(|edge| {
            let path = &edge.via;
            let (first, last) = (path[0], path[path.len() - 1]);
            // A block a connector starts or ends on is one of its ends.
            let others: Vec<Rect> = blocks
                .iter()
                .copied()
                .filter(|rect| !holds(*rect, first, 1.5) && !holds(*rect, last, 1.5))
                .collect();
            route::crosses(path, &others)
        })
        .count()
}

pub fn measure(sim: &Sim) -> Measure {
    let drawing = sim.drawing();
    let frame = (sim.scenario.viewport.w, sim.scenario.viewport.h);
    let rects: Vec<Rect> = units(sim, &drawing);
    let bounds = crate::state::layout::union(&rects);
    let zoom = (frame.0 / bounds.2.max(1.0)).min(frame.1 / bounds.3.max(1.0));
    let ink: f32 = blocks(&drawing).iter().map(|rect| rect.2 * rect.3).sum();
    Measure {
        bounds,
        zoom,
        fill: ink * zoom * zoom / (frame.0 * frame.1),
        overlaps: overlaps(sim, &drawing),
        crossings: crossings(&drawing),
        links: drawing.edges.len(),
    }
}

/// What growing a graph one block at a time did to it.
#[derive(Default)]
pub struct Growth {
    pub steps: usize,
    /// Steps after which something overlapped.
    pub bad_steps: usize,
    /// How far a block that was already placed moved on one arrival, on average.
    pub mean_move: f32,
    pub worst_move: f32,
}

/// Replay a scenario in arrival order: every agent, then the delegates one at a time, round the
/// cards. A task arrives with its first agent, which is when the product first hears of one.
pub fn grow(full: &Scenario, algo: Algo, mut each: impl FnMut(&Sim)) -> (Sim, Growth) {
    let mut start = full.clone();
    start.tasks.clear();
    start.agents.clear();
    start.links.clear();
    start.positions = Positions::default();
    let mut sim = Sim::new(start, algo);
    let mut growth = Growth::default();
    let mut total = 0.0f32;
    let mut seen = 0usize;

    let mut step = |sim: &mut Sim, growth: &mut Growth| {
        let before: Vec<(String, (f32, f32))> = sim
            .scenario
            .agents
            .iter()
            .enumerate()
            .filter_map(|(ix, row)| Some((row.id.clone(), sim.card_at(ix)?)))
            .collect();
        sim.arrive();
        for (id, was) in &before {
            let Some(now) = sim.index_of(id).and_then(|ix| sim.card_at(ix)) else {
                continue;
            };
            let moved = ((now.0 - was.0).powi(2) + (now.1 - was.1).powi(2)).sqrt();
            // The newest row is the arrival itself, and it had no place before.
            if sim.scenario.agents.last().is_some_and(|row| row.id == *id)
                && sim.scenario.agents.len() > before.len()
            {
                continue;
            }
            total += moved;
            seen += 1;
            growth.worst_move = growth.worst_move.max(moved);
        }
        growth.steps += 1;
        if overlaps(sim, &sim.outlines()) > 0 {
            growth.bad_steps += 1;
        }
    };

    for row in &full.agents {
        if let Some(task) = row.task.as_deref()
            && sim.scenario.task(task).is_none()
            && let Some(record) = full.task(task)
        {
            sim.scenario.tasks.push(record.clone());
        }
        let mut bare = row.clone();
        bare.subagents.clear();
        sim.scenario.agents.push(bare);
        step(&mut sim, &mut growth);
        each(&sim);
    }
    let most = full
        .agents
        .iter()
        .map(|row| row.subagents.len())
        .max()
        .unwrap_or(0);
    for round in 0..most {
        for row in &full.agents {
            let Some(sub) = row.subagents.get(round) else {
                continue;
            };
            if let Some(held) = sim.scenario.agents.iter_mut().find(|a| a.id == row.id) {
                held.subagents.push(sub.clone());
            }
            step(&mut sim, &mut growth);
            each(&sim);
        }
    }
    growth.mean_move = if seen > 0 { total / seen as f32 } else { 0.0 };
    (sim, growth)
}

// ---- pictures -------------------------------------------------------------------------------

fn svg(sim: &Sim) -> String {
    let drawing = sim.drawing();
    let measure = measure(sim);
    let frame = (sim.scenario.viewport.w, sim.scenario.viewport.h);
    let (bx, by, bw, bh) = measure.bounds;
    // The frame at the fit zoom, centred on what is drawn.
    let seen = (frame.0 / measure.zoom, frame.1 / measure.zoom);
    let origin = (bx - (seen.0 - bw) / 2.0, by - (seen.1 - bh) / 2.0);
    let pad = 40.0;
    let mut out = String::new();
    let _ = writeln!(
        out,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{} {} {} {}" width="1600" font-family="sans-serif">
<rect x="{}" y="{}" width="{}" height="{}" fill="#14161a"/>
<rect x="{}" y="{}" width="{}" height="{}" fill="none" stroke="#e6b422" stroke-width="{}"/>"##,
        origin.0 - pad,
        origin.1 - pad,
        seen.0 + pad * 2.0,
        seen.1 + pad * 2.0,
        origin.0 - pad,
        origin.1 - pad,
        seen.0 + pad * 2.0,
        seen.1 + pad * 2.0,
        origin.0,
        origin.1,
        seen.0,
        seen.1,
        2.0 / measure.zoom,
    );
    let stroke = 1.2 / measure.zoom.min(1.0);
    let mut fence = |rect: Rect, colour: &str, dash: f32, label: &str| {
        let _ = writeln!(
            out,
            r##"<rect x="{}" y="{}" width="{}" height="{}" fill="none" stroke="{colour}" stroke-width="{stroke}" stroke-dasharray="{} {}"/>
<text x="{}" y="{}" fill="{colour}" font-size="{}">{label}</text>"##,
            rect.0,
            rect.1,
            rect.2,
            rect.3,
            dash * stroke,
            dash * stroke,
            rect.0 + 8.0,
            rect.1 + 18.0,
            13.0 / measure.zoom.clamp(0.5, 1.0),
        );
    };
    for group in &drawing.projects {
        fence(group.rect, "#c084fc", 10.0, &group.name);
    }
    for group in &drawing.sessions {
        fence(
            group.rect,
            "#5b8def",
            6.0,
            &sim.scenario.sessions[group.ix].name,
        );
    }
    for group in &drawing.tasks {
        fence(
            group.rect,
            "#7a8290",
            4.0,
            &sim.scenario.tasks[group.ix].title,
        );
    }
    for group in &drawing.rings {
        fence(group.rect, "#3f6f5f", 3.0, "");
    }
    for edge in &drawing.edges {
        let path = &edge.via;
        let colour = match edge.kind {
            EdgeKind::Parent => "#f0883e",
            EdgeKind::Delegate => "#56d364",
            EdgeKind::Extra(_) => "#8b949e",
        };
        let points: Vec<String> = path
            .iter()
            .map(|p| format!("{:.1},{:.1}", p.0, p.1))
            .collect();
        let _ = writeln!(
            out,
            r##"<polyline points="{}" fill="none" stroke="{colour}" stroke-width="{}"/>"##,
            points.join(" "),
            stroke * 1.4
        );
    }
    for card in &drawing.cards {
        let (x, y, w, h) = card.rect;
        let row = &sim.scenario.agents[card.agent];
        let _ = writeln!(
            out,
            r##"<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="#2a2f38" stroke="#aab2c0" stroke-width="{stroke}"/>
<text x="{}" y="{}" fill="#e6edf3" font-size="26">{} {}</text>"##,
            x + 10.0,
            y + 36.0,
            row.id,
            row.name
        );
    }
    for sub in &drawing.subs {
        let (x, y, w, h) = sub.rect;
        let _ = writeln!(
            out,
            r##"<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="#1f3a33" stroke="#56d364" stroke-width="{stroke}"/>"##
        );
    }
    let _ = writeln!(
        out,
        r##"<text x="{}" y="{}" fill="#e6b422" font-size="{}">{} · {} · {}×{} · fit {:.0}% · fill {:.0}% · overlaps {} · crossings {}/{}</text>
</svg>"##,
        origin.0,
        origin.1 - 10.0 / measure.zoom,
        20.0 / measure.zoom,
        sim.scenario.name,
        sim.algo.label(),
        frame.0,
        frame.1,
        measure.zoom * 100.0,
        measure.fill * 100.0,
        measure.overlaps,
        measure.crossings,
        measure.links,
    );
    out
}

fn out_dir() -> PathBuf {
    let dir = std::env::var("TEAMSIM_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/teamsim"));
    std::fs::create_dir_all(&dir).expect("the output folder");
    dir
}

/// Which arrangements the table and the pictures cover. `TEAMSIM_ALGOS=hex,islands` narrows it.
fn algos() -> Vec<Algo> {
    match std::env::var("TEAMSIM_ALGOS") {
        Ok(names) => Algo::ALL
            .into_iter()
            .filter(|algo| {
                names
                    .split(',')
                    .any(|name| name.eq_ignore_ascii_case(algo.label()))
            })
            .collect(),
        Err(_) => Algo::ALL.to_vec(),
    }
}

/// Write every picture and print the table. Not a check: the checks are the tests below.
#[test]
#[ignore = "writes pictures under target/teamsim"]
fn dump() {
    let dir = out_dir();
    let only = std::env::var("TEAMSIM_ONLY").ok();
    println!(
        "{:<20} {:<12} | {:>5} {:>5} {:>3} {:>7} | {:>5} {:>5} {:>3} {:>7} | grown: {:>5} {:>4} {:>7} {:>6}",
        "scenario",
        "algo",
        "fit",
        "fill",
        "ov",
        "cross",
        "fit",
        "fill",
        "ov",
        "cross",
        "fit",
        "bad",
        "move",
        "worst"
    );
    for scenario in scenarios() {
        if only
            .as_ref()
            .is_some_and(|name| !scenario.name.contains(name.as_str()))
        {
            continue;
        }
        for algo in algos() {
            let mut line = format!("{:<20} {:<12}", scenario.name, algo.label());
            for frame in FRAMES {
                let mut sim = Sim::new(framed(&scenario, frame), algo);
                sim.tidy();
                let measure = measure(&sim);
                let _ = write!(
                    line,
                    " | {:>4.0}% {:>4.0}% {:>3} {:>3}/{:<3}",
                    measure.zoom * 100.0,
                    measure.fill * 100.0,
                    measure.overlaps,
                    measure.crossings,
                    measure.links
                );
                let name = format!(
                    "{}-{}-{}x{}.svg",
                    scenario.name,
                    algo.label().to_lowercase(),
                    frame.0,
                    frame.1
                );
                std::fs::write(dir.join(name), svg(&sim)).expect("a picture");
            }
            let (grown, growth) = grow(&framed(&scenario, FRAMES[0]), algo, |_| {});
            let measure = measure(&grown);
            let _ = write!(
                line,
                " | grown: {:>4.0}% {:>4} {:>7.1} {:>6.0}",
                measure.zoom * 100.0,
                growth.bad_steps,
                growth.mean_move,
                growth.worst_move
            );
            let name = format!(
                "{}-{}-grown.svg",
                scenario.name,
                algo.label().to_lowercase()
            );
            std::fs::write(dir.join(name), svg(&grown)).expect("a picture");
            println!("{line}");
        }
    }
}

// ---- checks ---------------------------------------------------------------------------------

/// The frames the checks lay out for: the two of the table, a tall one and a very wide one.
const SHAPES: [(f32, f32); 4] = [
    (1_440.0, 800.0),
    (1_000.0, 900.0),
    (800.0, 1_200.0),
    (2_400.0, 700.0),
];

/// Pairs of rectangles that overlap.
fn clashes(rects: &[Rect]) -> usize {
    let mut count = 0;
    for i in 0..rects.len() {
        for j in i + 1..rects.len() {
            if inside(rects[i], rects[j], EPS * 4.0) {
                count += 1;
            }
        }
    }
    count
}

/// A tidy leaves nothing on anything, at any level: no block on a block, no fence on a fence, no
/// session's outline on another session's, no project's on another project's.
#[test]
fn a_tidy_overlaps_nothing_at_any_level() {
    for scenario in scenarios() {
        for algo in Algo::ALL {
            for frame in SHAPES {
                let mut sim = Sim::new(framed(&scenario, frame), algo);
                sim.tidy();
                let drawing = sim.outlines();
                let said = format!("{} · {} · {frame:?}", scenario.name, algo.label());
                assert_eq!(overlaps(&sim, &drawing), 0, "{said}: blocks or fences");
                let sessions: Vec<Rect> = drawing.sessions.iter().map(|g| g.rect).collect();
                assert_eq!(clashes(&sessions), 0, "{said}: sessions");
                let projects: Vec<Rect> = drawing.projects.iter().map(|g| g.rect).collect();
                assert_eq!(clashes(&projects), 0, "{said}: projects");
                assert!(!sim.make_room(), "{said}: a tidy needs no more room");
            }
        }
    }
}

/// The projects of a scenario that names several each take a region of their own.
#[test]
fn projects_take_regions_of_their_own() {
    let scenario = scenarios()
        .into_iter()
        .find(|scenario| scenario.name == "multi-project")
        .expect("the multi-project scenario");
    for algo in Algo::ALL {
        let mut sim = Sim::new(scenario.clone(), algo);
        sim.tidy();
        let drawing = sim.outlines();
        assert_eq!(drawing.projects.len(), 3, "{}", algo.label());
        // Every card is inside the outline of its own project and of no other.
        for card in &drawing.cards {
            let session = &sim.scenario.agents[card.agent].session;
            let project = sim
                .scenario
                .sessions
                .iter()
                .find(|row| row.id == *session)
                .and_then(|row| row.project.clone())
                .expect("a project");
            for region in &drawing.projects {
                let centre = (
                    card.rect.0 + card.rect.2 / 2.0,
                    card.rect.1 + card.rect.3 / 2.0,
                );
                assert_eq!(
                    holds(region.rect, centre, 0.0),
                    region.name == project,
                    "{}: a card of {project} against the region of {}",
                    algo.label(),
                    region.name
                );
            }
        }
    }
}

/// The canvas fits the frame at least as well as the same sessions in one column, which is what
/// the arrangement was before it read the frame.
#[test]
fn a_tidy_fits_no_worse_than_one_column() {
    for scenario in scenarios() {
        for algo in Algo::ALL {
            for frame in FRAMES {
                let mut sim = Sim::new(framed(&scenario, frame), algo);
                sim.tidy();
                let drawing = sim.outlines();
                let fences = units(&sim, &drawing);
                // Each session's own extent, stacked with the gap a tidy leaves between two.
                let mut wide = 0.0f32;
                let mut tall = 0.0f32;
                for row in &sim.scenario.sessions {
                    let own: Vec<Rect> = units_of(&sim, &drawing, &row.id);
                    if own.is_empty() {
                        continue;
                    }
                    let extent = crate::state::layout::union(&own);
                    wide = wide.max(extent.2);
                    tall += extent.3 + crate::state::layout::TASK_GAP;
                }
                let column = (frame.0 / wide.max(1.0)).min(frame.1 / tall.max(1.0));
                let bounds = crate::state::layout::union(&fences);
                let zoom = (frame.0 / bounds.2.max(1.0)).min(frame.1 / bounds.3.max(1.0));
                // The margins between sessions are wider now, which costs a column a little.
                assert!(
                    zoom >= column * 0.98,
                    "{} · {} · {frame:?}: fits at {zoom}, one column fits at {column}",
                    scenario.name,
                    algo.label()
                );
            }
        }
    }
}

/// The fences of one session: its containers, and its cards outside every container.
fn units_of(sim: &Sim, drawing: &Drawing, session: &str) -> Vec<Rect> {
    let mut out: Vec<Rect> = drawing
        .tasks
        .iter()
        .filter(|group| sim.scenario.tasks[group.ix].session == session)
        .map(|group| group.rect)
        .collect();
    for card in &drawing.cards {
        let row = &sim.scenario.agents[card.agent];
        if row.session != session
            || row
                .task
                .as_deref()
                .is_some_and(|task| sim.task_fence(task).is_some())
        {
            continue;
        }
        let ring = drawing
            .rings
            .iter()
            .find(|group| group.ix == card.agent)
            .map(|group| group.rect)
            .unwrap_or(card.rect);
        out.push((
            ring.0 - RING_PAD,
            ring.1 - RING_PAD,
            ring.2 + RING_PAD * 2.0,
            ring.3 + RING_PAD * 2.0,
        ));
    }
    out
}

/// A graph that grows one block at a time never has a block on a block or a fence on a fence, at
/// any step, in the two arrangements the canvas is tuned for and in the default one.
#[test]
fn growth_never_overlaps() {
    for scenario in scenarios() {
        for algo in [Algo::Hex, Algo::Islands, Algo::Radial] {
            let (_, growth) = grow(&framed(&scenario, FRAMES[0]), algo, |_| {});
            assert_eq!(
                growth.bad_steps,
                0,
                "{} · {}: of {} steps",
                scenario.name,
                algo.label(),
                growth.steps
            );
        }
    }
}

/// The other arrangements grow without an overlap too. One large scenario is enough to say so.
#[test]
fn growth_never_overlaps_in_any_arrangement() {
    let scenario = scenarios()
        .into_iter()
        .find(|scenario| scenario.name == "multi-project")
        .expect("the multi-project scenario");
    for algo in Algo::ALL {
        let (_, growth) = grow(&scenario, algo, |_| {});
        assert_eq!(growth.bad_steps, 0, "{}", algo.label());
    }
}

/// A card put somewhere by hand stays there while cards and delegates arrive elsewhere, and
/// moves only when something grows into it.
#[test]
fn a_hand_placed_card_stays_until_something_grows_into_it() {
    let scenario = scenarios()
        .into_iter()
        .find(|scenario| scenario.name == "many-singles")
        .expect("the many-singles scenario");
    for algo in [Algo::Hex, Algo::Islands] {
        let mut sim = Sim::new(scenario.clone(), algo);
        sim.tidy();
        // Far from everything: nothing that arrives reaches it.
        let far = sim.scenario.agents[3].id.clone();
        sim.move_agent(&far, (9_000.0, 9_000.0));
        let grower = sim.scenario.agents[0].id.clone();
        for _ in 0..3 {
            sim.add_subagent(&grower);
        }
        let ix = sim.index_of(&far).expect("the card");
        assert_eq!(
            sim.card_at(ix),
            Some((9_000.0, 9_000.0)),
            "{}",
            algo.label()
        );
        assert_eq!(overlaps(&sim, &sim.outlines()), 0, "{}", algo.label());

        // Put on top of another card: the next change of a ring parts the two.
        let under = sim.card_at(0).expect("the first card");
        sim.move_agent(&far, (under.0 + 20.0, under.1 + 20.0));
        assert!(
            overlaps(&sim, &sim.outlines()) > 0,
            "the card is on another"
        );
        assert!(sim.make_room(), "{}: something has to move", algo.label());
        assert!(!sim.make_room(), "{}: and only once", algo.label());
        assert_eq!(overlaps(&sim, &sim.outlines()), 0, "{}", algo.label());
    }
}

/// No connector of a tidy graph runs across a block that is not one of its ends.
#[test]
fn no_connector_runs_across_a_block() {
    for scenario in scenarios() {
        for algo in Algo::ALL {
            let mut sim = Sim::new(framed(&scenario, FRAMES[0]), algo);
            sim.tidy();
            let drawing = sim.drawing();
            assert_eq!(
                crossings(&drawing),
                0,
                "{} · {}: of {} connectors",
                scenario.name,
                algo.label(),
                drawing.edges.len()
            );
        }
    }
}

/// How long a tidy and an arrival take for the largest scenario. Printed, not checked: the time
/// of a debug build says nothing about the frame it has to fit in.
#[test]
#[ignore = "prints timings"]
fn timings() {
    for scenario in scenarios() {
        let cards = scenario.agents.len();
        let subs: usize = scenario.agents.iter().map(|row| row.subagents.len()).sum();
        for algo in [Algo::Hex, Algo::Islands] {
            let mut sim = Sim::new(scenario.clone(), algo);
            let start = std::time::Instant::now();
            for _ in 0..20 {
                sim.tidy();
            }
            let tidy = start.elapsed() / 20;
            let start = std::time::Instant::now();
            for _ in 0..20 {
                sim.fill();
            }
            let fill = start.elapsed() / 20;
            let start = std::time::Instant::now();
            for _ in 0..20 {
                sim.make_room();
            }
            let room = start.elapsed() / 20;
            let start = std::time::Instant::now();
            let _ = sim.drawing();
            let first = start.elapsed();
            let start = std::time::Instant::now();
            for _ in 0..20 {
                let _ = sim.drawing();
            }
            let drawn = start.elapsed() / 20;
            println!(
                "{:<20} {:<8} {cards:>3} cards {subs:>3} delegates | tidy {tidy:>9.1?} | arrival {fill:>9.1?} | make_room {room:>9.1?} | routes first {first:>9.1?} then {drawn:>9.1?}",
                scenario.name,
                algo.label()
            );
        }
    }
}
