//! Checks over a finished scene. Each finding is one sentence that the agent can act on.
//!
//! The checks read the scene and not the layout, so they hold for every engine.

use std::collections::HashSet;

use kubiq_archify::geom::{Seg, rects_overlap, segment_intersects_rect};
use kubiq_archify::scene::{Anchor, Group, GroupKind, Hit, Layer, Scene, Shape};

use crate::model::CHAT_WIDTH;
use crate::words;

/// Below this scale the text of a card is too small.
pub const LEAST_SCALE: f64 = 0.8;

/// The most findings that one answer holds.
const FINDINGS_MAX: usize = 8;

/// What touches less than this is not a defect.
const SLACK: f64 = 2.0;

/// Boxes that overlap, lines through a box, labels over a box or a label, and cut text.
pub fn geometry(scene: &Scene) -> Vec<String> {
    let of = |kind: GroupKind| scene.groups.iter().filter(move |group| group.kind == kind);
    let nodes: Vec<&Group> = of(GroupKind::Node).collect();
    let mut found = Vec::new();

    for (index, a) in nodes.iter().enumerate() {
        for b in &nodes[index + 1..] {
            if rects_overlap(&a.bounds.rect(), &b.bounds.rect(), -SLACK) {
                found.push(format!("\"{}\" overlaps \"{}\"", name(a), name(b)));
            }
        }
    }
    for edge in of(GroupKind::Edge) {
        let (Some(ends), Hit::Polyline { points, .. }) = (&edge.edge, &edge.hit) else {
            continue;
        };
        for node in &nodes {
            let id = node.node_id.as_deref();
            if id == Some(&ends.from) || id == Some(&ends.to) {
                continue;
            }
            let rect = node.bounds.rect().expanded(-SLACK);
            if points
                .windows(2)
                .any(|w| segment_intersects_rect(&Seg::new(w[0], w[1]), &rect, 0.0))
            {
                found.push(format!(
                    "edge {} -> {} crosses \"{}\"",
                    ends.from,
                    ends.to,
                    name(node)
                ));
            }
        }
    }
    let labels: Vec<&Group> = of(GroupKind::Label)
        .filter(|it| it.edge.is_some())
        .collect();
    for (index, label) in labels.iter().enumerate() {
        let Some(ends) = &label.edge else { continue };
        let others = nodes.iter().chain(&labels[index + 1..]);
        for other in others {
            if rects_overlap(&label.bounds.rect(), &other.bounds.rect(), -SLACK) {
                found.push(format!(
                    "the label \"{}\" of edge {} -> {} covers \"{}\"",
                    one_line(&label.label),
                    ends.from,
                    ends.to,
                    name(other)
                ));
            }
        }
    }
    found.extend(cut_text(scene));

    let mut seen = HashSet::new();
    found.retain(|it| seen.insert(it.clone()));
    let more = found.len().saturating_sub(FINDINGS_MAX);
    if more > 0 {
        found.truncate(FINDINGS_MAX);
        found.push(format!("and {more} more"));
    }
    found
}

fn cut_text(scene: &Scene) -> Vec<String> {
    let mut found = Vec::new();
    for item in &scene.items {
        let Shape::Text(text) = &item.shape else {
            continue;
        };
        let width = words::width(&text.text, text.size);
        let left = match text.anchor {
            Anchor::Start => text.at[0],
            Anchor::Middle => text.at[0] - width / 2.0,
        };
        let right = left + width;
        let node = item
            .group
            .and_then(|id| scene.group(id))
            .filter(|group| item.layer == Layer::Nodes && group.kind == GroupKind::Node);
        let (low, high, place) = match node {
            Some(node) => (
                node.bounds.x,
                node.bounds.x + node.bounds.width,
                format!("the box of \"{}\"", name(node)),
            ),
            None => (0.0, scene.view_box[0], "the picture".to_string()),
        };
        if left < low - SLACK || right > high + SLACK {
            found.push(format!(
                "the text \"{}\" does not fit in {place}",
                text.text
            ));
        }
    }
    found
}

/// A picture that the chat makes too small. `advice` says what helps.
pub fn scale(scene: &Scene, advice: &str) -> Option<String> {
    let scale = CHAT_WIDTH / scene.view_box[0].max(1.0);
    (scale < LEAST_SCALE).then(|| {
        format!(
            "the picture is {:.0} wide, so the chat shows it at {:.0}%: {advice}",
            scene.view_box[0],
            scale * 100.0
        )
    })
}

fn name(group: &Group) -> String {
    let label = if group.label.is_empty() {
        group
            .edge
            .as_ref()
            .map(|e| format!("{} -> {}", e.from, e.to))
    } else {
        None
    };
    label.unwrap_or_else(|| one_line(&group.label))
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
