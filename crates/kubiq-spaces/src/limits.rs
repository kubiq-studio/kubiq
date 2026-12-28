//! How much one surface may hold and how much one space may show.
//!
//! The interface lays out and paints every surface on one thread, which the terminals and the other
//! panels share. Each cap is a size that this thread can draw without a pause that a person sees.
//! `docs/safe-mode.md` says where each cap is checked. [`tidy`] and [`message_ok`] run on the host, before the
//! interface hears of a message. The counts run in the interface, which holds the whole document.

use serde_json::Value;

use crate::canvas::{Badge, Doc, Op};
use crate::canvas_layout::nesting;
use crate::proto::{Layout, Region};

/// A canvas.
pub const NODES: usize = 5_000;
pub const EDGES: usize = 5_000;
pub const GROUPS: usize = 1_000;
/// Groups inside each other.
pub const GROUP_DEPTH: usize = 16;
/// Past this many times a cap, the interface does not keep what a script adds.
pub const HELD: usize = 4;
/// The largest distance from 0 of a coordinate, and the largest side of a box.
pub const COORDINATE: f32 = 1_000_000.0;
pub const SIDE: f32 = 100_000.0;
/// Characters of a title, a subtitle, a badge and the label of an edge.
pub const WORDS: usize = 500;
/// Characters of the text of one node.
pub const NODE_TEXT: usize = 5_000;
pub const BADGES: usize = 20;
/// In view at one time. Past it the nodes are marks and the edges are plain lines.
pub const NODES_IN_DETAIL: usize = 400;
/// Past this many in view, a node does not show the surface that it holds.
pub const SURFACES_IN_DETAIL: usize = 100;
pub const EDGES_IN_DETAIL: usize = 1_000;
/// Past this many in view, no edge moves.
pub const EDGES_MOVING: usize = 200;
/// Past this many on a canvas, a label stands in the middle of its line and does not look for a free
/// place.
pub const LABELS_APART: usize = 400;

/// A form. Each counts what is drawn, so a template counts once for each of its items.
pub const COMPONENTS: usize = 1_000;
/// What they cost to lay out, against a component in a flat list.
pub const LAYOUT: usize = 2_000;
/// The renderer stops at 32 levels and says nothing, so the message comes before.
pub const FORM_DEPTH: usize = 16;
pub const INPUTS: usize = 200;
pub const TABLE_ROWS: usize = 10_000;
pub const TABLE_COLUMNS: usize = 60;
pub const TREE_ITEMS: usize = 20_000;
pub const LOG_LINES: usize = 20_000;
pub const CODE_BYTES: usize = 128 << 10;
/// The points of a line or an area.
pub const CHART_POINTS: usize = 50_000;
/// The marks of any other chart: a bar, a dot, a cell. Each one is painted by itself.
pub const CHART_MARKS: usize = 10_000;
pub const CHART_SERIES: usize = 50;
/// Characters of all texts that are laid out whole.
pub const TEXT: usize = 30_000;
/// Characters of one cell, one line of a log or one label.
pub const LINE: usize = 4_000;
/// Values in one list inside a cell, such as a spark line.
pub const CELL_VALUES: usize = 500;
/// The data of a form, in values.
pub const VALUES: usize = 500_000;

/// The panels of `layout.dock` of one space.
pub const DOCKS: usize = 8;

/// What one space has for agents (`channel`), as `sdk/v0/channel.ts` has it.
pub const CHANNEL_FUNCTIONS: usize = 64;
pub const CHANNEL_EVENTS: usize = 32;
/// Characters of `about` of a function or an event.
pub const CHANNEL_ABOUT: usize = 1_000;
/// Bytes of one description of arguments, of a result or of the data of an event, as JSON.
pub const CHANNEL_SHAPE: usize = 8 << 10;
/// Bytes of the arguments and of the result of one call, as JSON.
pub const CHANNEL_VALUE: usize = 256 << 10;
/// Bytes of the data of one event, as JSON.
pub const CHANNEL_DATA: usize = 64 << 10;
/// A call with no answer in this time ends with an error. An agent waits 120 s at most.
pub const CHANNEL_CALL: std::time::Duration = std::time::Duration::from_secs(150);
/// Events that leave in one second, and at one time after a pause. What comes past it is dropped.
pub const CHANNEL_PER_SECOND: f64 = 20.0;
pub const CHANNEL_BURST: f64 = 40.0;

/// What one more surface in a panel, in a form or in a node costs, in the unit of [`LAYOUT`].
pub const SURFACE_WORK: usize = 20;

/// What the panels of one space draw in one frame, in the unit of [`LAYOUT`] and in nodes in view.
pub const FRAME: usize = 2_000;
/// Components and surfaces inside each other, over every surface from the panel down.
pub const FRAME_DEPTH: usize = 18;

/// The bytes of one surface that the interface keeps, as JSON.
pub const HELD_BYTES: usize = 32 << 20;

/// The steps of a pointer into the data model. A write makes a level of the model for each.
pub const POINTER_STEPS: usize = 32;

/// Empty places that one write may add to the lists of the data model.
pub const GAP: usize = 1_000;

/// A cap that something passed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Over {
    pub what: &'static str,
    pub size: usize,
    pub cap: usize,
}

impl Over {
    pub fn check(what: &'static str, size: usize, cap: usize) -> Result<(), Over> {
        match size > cap {
            true => Err(Over { what, size, cap }),
            false => Ok(()),
        }
    }
}

impl std::fmt::Display for Over {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Over { what, size, cap } = self;
        write!(f, "Too large to draw: {size} {what}. The limit is {cap}.")
    }
}

/// Whether a canvas can be laid out. It runs before any geometry, because the geometry of groups is
/// recursive.
pub fn canvas_ok(doc: &Doc) -> Result<(), Over> {
    Over::check("nodes", doc.nodes.len(), NODES)?;
    Over::check("edges", doc.edges.len(), EDGES)?;
    Over::check("groups", doc.groups.len(), GROUPS)?;
    let depth = nesting(doc).1.into_iter().max().map_or(0, |d| d + 1);
    Over::check("groups inside each other", depth, GROUP_DEPTH)
}

/// Bring the numbers and the texts of a message to a size that can be drawn. The answer says what
/// changed, for the console.
pub fn tidy(ops: &mut [Op]) -> Option<String> {
    let (mut far, mut long) = (0, 0);
    let mut number = |v: &mut f32, least: f32, most: f32, usual: f32| {
        let held = match v.is_nan() {
            true => usual,
            false => v.clamp(least, most),
        };
        if held != *v {
            far += 1;
            *v = held;
        }
    };
    let mut words = |text: &mut String, most: usize| {
        // A character is a byte at least, so a short text needs no count.
        if text.len() > most
            && let Some((end, _)) = text.char_indices().nth(most)
        {
            long += 1;
            text.truncate(end);
        }
    };
    let badges = |list: &mut Vec<Badge>, words: &mut dyn FnMut(&mut String, usize)| {
        list.truncate(BADGES);
        list.iter_mut().for_each(|b| words(&mut b.text, WORDS));
    };
    let mut place = |x: &mut f32, y: &mut f32, w: &mut f32, h: &mut f32| {
        number(x, -COORDINATE, COORDINATE, 0.0);
        number(y, -COORDINATE, COORDINATE, 0.0);
        number(w, 0.0, SIDE, 0.0);
        number(h, 0.0, SIDE, 0.0);
    };
    let mut one = |op: &mut Op| match op {
        Op::Node { node: n } => {
            place(&mut n.x, &mut n.y, &mut n.w, &mut n.h);
            words(&mut n.title, WORDS);
            words(&mut n.subtitle, WORDS);
            words(&mut n.text, NODE_TEXT);
            badges(&mut n.badges, &mut words);
        }
        Op::Edge { edge } => {
            words(&mut edge.label, WORDS);
            edge.width = edge.width.map(|w| match w.is_nan() {
                true => 1.5,
                false => w.clamp(0.0, 100.0),
            });
        }
        Op::Group { group: g } => {
            place(&mut g.x, &mut g.y, &mut g.w, &mut g.h);
            place(&mut 0.0, &mut 0.0, &mut g.gap, &mut g.pad);
            words(&mut g.title, WORDS);
            words(&mut g.subtitle, WORDS);
            badges(&mut g.badges, &mut words);
        }
        Op::Options { options } => place(&mut 0.0, &mut 0.0, &mut options.snap, &mut 0.0),
        Op::View { view } => {
            let mut zoom = view.zoom;
            place(&mut view.x, &mut view.y, &mut zoom, &mut 0.0);
            view.zoom = zoom;
        }
        _ => {}
    };
    for op in ops {
        let Op::Reset { doc } = op else {
            one(op);
            continue;
        };
        // The same rules for a whole document, which is a list of the same records.
        let mut each = |mut op: Op| {
            one(&mut op);
            op
        };
        for n in &mut doc.nodes {
            let node = std::mem::take(n);
            if let Op::Node { node } = each(Op::Node { node }) {
                *n = node;
            }
        }
        for e in &mut doc.edges {
            let edge = std::mem::take(e);
            if let Op::Edge { edge } = each(Op::Edge { edge }) {
                *e = edge;
            }
        }
        for g in &mut doc.groups {
            let group = std::mem::take(g);
            if let Op::Group { group } = each(Op::Group { group }) {
                *g = group;
            }
        }
        let options = std::mem::take(&mut doc.options);
        if let Op::Options { options } = each(Op::Options { options }) {
            doc.options = options;
        }
        if let Some(view) = doc.view
            && let Op::View { view } = each(Op::View { view })
        {
            doc.view = Some(view);
        }
    }
    let far = (far > 0).then(|| {
        format!(
            "{far} numbers were not between -{COORDINATE} and {COORDINATE}, or a side was not \
             between 0 and {SIDE}"
        )
    });
    let long = (long > 0).then(|| {
        format!(
            "{long} texts were cut: a node holds {NODE_TEXT} characters of text, and a title or a \
             label holds {WORDS}"
        )
    });
    match (far, long) {
        (None, None) => None,
        (far, long) => {
            let all: Vec<String> = [far, long].into_iter().flatten().collect();
            Some(format!("{}.", all.join(". ")))
        }
    }
}

/// Whether the interface can take a message of a form. A pointer makes a level of the data model
/// for each of its steps, and a model of a million levels cannot even be dropped.
pub fn message_ok(envelope: &Value) -> Result<(), String> {
    let path = envelope.pointer("/updateDataModel/path");
    let steps = path
        .and_then(Value::as_str)
        .map_or(0, |path| path.matches('/').count());
    match steps > POINTER_STEPS {
        true => Err(format!(
            "The path has {steps} steps. A path into the data has {POINTER_STEPS} at most."
        )),
        false => Ok(()),
    }
}

/// The empty places that a write to this pointer adds to the lists of a model. The model grows a
/// list to the index of the pointer, so `/list/9999999999` alone would take all the memory there is.
pub fn gap(model: &Value, pointer: &str) -> usize {
    let mut at = Some(model);
    let mut added = 0usize;
    for step in pointer.strip_prefix('/').unwrap_or(pointer).split('/') {
        // Digits that do not fit are more than any cap.
        let index = (!step.is_empty() && step.bytes().all(|b| b.is_ascii_digit()))
            .then(|| step.parse().unwrap_or(usize::MAX));
        let grow = |len: usize| index.map_or(0, |i: usize| i.saturating_sub(len));
        at = match at {
            Some(Value::Object(map)) => map.get(&step.replace("~1", "/").replace("~0", "~")),
            Some(Value::Array(list)) => {
                added = added.saturating_add(grow(list.len()));
                index.and_then(|i| list.get(i))
            }
            // Nothing is there, so the step makes a list or an object.
            _ => {
                added = added.saturating_add(grow(0));
                None
            }
        };
    }
    added
}

/// How deep the groups of a region stand inside each other, and how many stand side by side.
pub const SPLIT_DEPTH: usize = 3;
pub const SPLIT: usize = 8;

/// Check the shape of a layout. Its texts are checked before.
pub fn layout_ok(layout: &Layout) -> Result<(), String> {
    fn walk(name: &str, region: &Region, depth: usize) -> Result<(), String> {
        if region.groups.is_empty() {
            return Ok(());
        }
        if depth >= SPLIT_DEPTH {
            return Err(format!(
                "Groups of the region `{name}` stand at most {SPLIT_DEPTH} deep."
            ));
        }
        if region.groups.len() > SPLIT {
            return Err(format!(
                "A split of the region `{name}` has {} groups. It holds {SPLIT}.",
                region.groups.len()
            ));
        }
        if !region.panels.is_empty() {
            return Err(format!(
                "The region `{name}` has panels and groups. It has one of them."
            ));
        }
        region
            .groups
            .iter()
            .try_for_each(|group| walk(name, group, depth + 1))
    }
    let regions = [
        ("left", &layout.left),
        ("centre", &layout.centre),
        ("right", &layout.right),
        ("bottom", &layout.bottom),
    ];
    for (name, region) in regions {
        let Some(region) = region else { continue };
        walk(name, region, 0)?;
    }
    if layout.docks.len() > DOCKS {
        return Err(format!(
            "`layout.dock` holds {DOCKS} panels at one time. Close one before you open another."
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{Edge, Group, Node};

    fn chain(n: usize) -> Doc {
        let group = |i: usize| Group {
            id: format!("g{i}"),
            group: (i > 0).then(|| format!("g{}", i - 1)),
            ..Default::default()
        };
        Doc {
            groups: (0..n).map(group).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn each_count_of_a_canvas_has_a_cap() {
        let nodes = |n| Doc {
            nodes: vec![Node::default(); n],
            ..Default::default()
        };
        assert_eq!(canvas_ok(&nodes(NODES)), Ok(()));
        let over = canvas_ok(&nodes(NODES + 1)).unwrap_err();
        assert_eq!(
            over.to_string(),
            "Too large to draw: 5001 nodes. The limit is 5000."
        );
        let edges = Doc {
            edges: vec![Edge::default(); EDGES + 1],
            ..Default::default()
        };
        assert_eq!(canvas_ok(&edges).unwrap_err().what, "edges");
        assert_eq!(canvas_ok(&chain(GROUP_DEPTH)), Ok(()));
        let over = canvas_ok(&chain(GROUP_DEPTH + 1)).unwrap_err();
        assert_eq!(over.what, "groups inside each other");
        // A chain that hangs on a ring is as deep as it is long.
        let mut ring = chain(200);
        ring.groups[0].group = Some("g1".into());
        assert!(canvas_ok(&ring).is_err());
        let mut ring = chain(2);
        ring.groups[0].group = Some("g1".into());
        assert_eq!(canvas_ok(&ring), Ok(()));
    }

    #[test]
    fn numbers_and_texts_come_to_a_size_that_can_be_drawn() {
        let node = Node {
            x: f32::INFINITY,
            y: f32::NAN,
            w: -5.0,
            title: "é".repeat(WORDS + 1),
            ..Default::default()
        };
        let doc = Doc {
            nodes: vec![node.clone()],
            ..Default::default()
        };
        let mut ops = vec![Op::Node { node }, Op::Reset { doc }];
        let said = tidy(&mut ops).unwrap();
        assert!(
            said.contains("6 numbers") && said.contains("2 texts"),
            "{said}"
        );
        let Op::Reset { doc } = &ops[1] else {
            unreachable!()
        };
        let n = &doc.nodes[0];
        assert_eq!((n.x, n.y, n.w), (COORDINATE, 0.0, 0.0));
        assert_eq!(n.title.chars().count(), WORDS);
        assert_eq!(tidy(&mut ops), None, "a second time changes nothing");
    }

    #[test]
    fn a_write_far_past_the_end_of_a_list_is_known_before_it_runs() {
        let model = serde_json::json!({ "list": [1, 2], "users": {}, "word": "a" });
        assert_eq!(gap(&model, "/list/0"), 0);
        assert_eq!(gap(&model, "/list/2"), 0);
        assert_eq!(gap(&model, "/list/10"), 8);
        assert_eq!(gap(&model, "/users/123456789"), 0, "a key and not an index");
        assert_eq!(gap(&model, "/new/500/300"), 800);
        assert_eq!(gap(&model, "/word/7"), 7);
        assert_eq!(gap(&model, "/list/99999999999999999999999"), usize::MAX - 2);
        assert_eq!(gap(&model, "/list/-/99999999999999999999999/5"), usize::MAX);
    }

    #[test]
    fn a_pointer_has_a_number_of_steps() {
        let to = |path: String| serde_json::json!({ "updateDataModel": { "path": path } });
        assert!(message_ok(&to("/a".repeat(POINTER_STEPS))).is_ok());
        assert!(message_ok(&to("/a".repeat(POINTER_STEPS + 1))).is_err());
    }
}
