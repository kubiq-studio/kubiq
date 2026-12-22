//! What is wrong with a drawn diagram, in words that its author can act on.
//!
//! The checks read the picture as the painter resolves it, so they judge what a person sees. **They
//! are conservative**: each one names a defect that is certain, and a shape they do not know is not
//! judged.

use std::collections::HashSet;

use usvg::roxmltree::{Document, Node};

use super::text;

/// How far a text may pass its box, and two boxes may meet, before it counts. In picture units.
const SLACK: f32 = 2.0;

/// The most characters of a label that a finding repeats.
const LABEL_MAX: usize = 60;

/// The most findings that one answer holds.
const FINDINGS_MAX: usize = 8;

/// The checks stop at this many defects, because the answer does not name them.
const DEFECTS_MAX: usize = 200;

/// How many boxes of one kind are judged. The checks compare each two of them.
const BOXES_MAX: usize = 1_000;

/// A rectangle in the picture's own coordinates.
type Box2 = usvg::Rect;

struct NodeBox {
    label: String,
    shape: Box2,
    texts: Vec<(String, Box2)>,
}

/// The defects of one rendered Mermaid SVG: the first ones, and then how many more there are. An empty
/// list says that the checks found none.
///
/// It resolves fonts and lays the text out again, so call it off the frame thread.
pub fn findings(svg: &str) -> Vec<String> {
    let (Ok(document), Ok(tree)) = (Document::parse(svg), text::resolve(svg)) else {
        return vec!["the picture is not a readable SVG".to_string()];
    };

    let mut texts = Vec::new();
    collect_texts(tree.root(), &mut texts);
    let mut boxes = node_boxes(&document, &tree);
    boxes.extend(actor_boxes(&document, &texts));

    let mut out = defects(&tree, &boxes, &texts);
    let all = out.len() < DEFECTS_MAX;
    let mut seen = HashSet::new();
    out.retain(|it| seen.insert(it.clone()));
    let more = out.len().saturating_sub(FINDINGS_MAX);
    if more > 0 {
        out.truncate(FINDINGS_MAX);
        out.push(match all {
            true => format!("and {more} more"),
            false => "and many more".to_string(),
        });
    }
    out
}

/// At most [`DEFECTS_MAX`] defects.
fn defects(tree: &usvg::Tree, boxes: &[NodeBox], texts: &[(String, Box2)]) -> Vec<String> {
    let mut out = Vec::new();
    for node in boxes {
        for (label, area) in &node.texts {
            if area.width() > node.shape.width() + SLACK {
                out.push(format!("text \"{}\" is wider than its box", short(label)));
            } else if area.height() > node.shape.height() + SLACK {
                out.push(format!("text \"{}\" is taller than its box", short(label)));
            }
        }
    }
    'pairs: for (index, one) in boxes.iter().enumerate() {
        for other in &boxes[index + 1..] {
            if overlap(&one.shape, &other.shape) {
                out.push(format!(
                    "box \"{}\" is over box \"{}\"",
                    short(&one.label),
                    short(&other.label)
                ));
                if out.len() >= DEFECTS_MAX {
                    break 'pairs;
                }
            }
        }
    }
    let (width, height) = (tree.size().width(), tree.size().height());
    for (label, area) in texts {
        if area.left() < -SLACK
            || area.top() < -SLACK
            || area.right() > width + SLACK
            || area.bottom() > height + SLACK
        {
            out.push(format!(
                "text \"{}\" is cut at the edge of the picture",
                short(label)
            ));
        }
    }
    out.truncate(DEFECTS_MAX);
    out
}

fn overlap(a: &Box2, b: &Box2) -> bool {
    let wide = a.right().min(b.right()) - a.left().max(b.left());
    let high = a.bottom().min(b.bottom()) - a.top().max(b.top());
    wide > SLACK && high > SLACK
}

fn short(label: &str) -> String {
    let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
    if label.chars().count() <= LABEL_MAX {
        return label;
    }
    let mut cut: String = label.chars().take(LABEL_MAX).collect();
    cut.push('\u{2026}');
    cut
}

fn has_class(node: &Node, wanted: &str) -> bool {
    node.attribute("class")
        .is_some_and(|class| class.split_whitespace().any(|name| name == wanted))
}

/// The boxes of the families that draw a node as a group with an id: flowchart, state, class and
/// ER. The box is the extent of the group's shapes, and its texts are the group's own.
fn node_boxes(document: &Document, tree: &usvg::Tree) -> Vec<NodeBox> {
    document
        .descendants()
        .filter(|node| node.has_tag_name("g") && has_class(node, "node"))
        .take(BOXES_MAX)
        .filter_map(|node| {
            let usvg::Node::Group(group) = tree.node_by_id(node.attribute("id")?)? else {
                return None;
            };
            let mut texts = Vec::new();
            collect_texts(group, &mut texts);
            let mut shape = None;
            collect_shape(group, &mut shape);
            let label = texts
                .iter()
                .map(|(text, _)| text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            // A node with no text is a start, an end or a junction, and may touch its neighbour.
            (!texts.is_empty()).then_some(NodeBox {
                label,
                shape: shape?,
                texts,
            })
        })
        .collect()
}

/// The participants of a sequence diagram: a rectangle, with its text beside it in the markup.
fn actor_boxes(document: &Document, texts: &[(String, Box2)]) -> Vec<NodeBox> {
    let number = |node: &Node, name: &str| node.attribute(name)?.parse::<f32>().ok();
    document
        .descendants()
        .filter(|node| node.has_tag_name("rect") && has_class(node, "actor"))
        .take(BOXES_MAX)
        .filter_map(|node| {
            let shape = Box2::from_xywh(
                number(&node, "x")?,
                number(&node, "y")?,
                number(&node, "width")?,
                number(&node, "height")?,
            )?;
            let inside: Vec<_> = texts
                .iter()
                .filter(|(_, area)| {
                    let x = (area.left() + area.right()) / 2.0;
                    let y = (area.top() + area.bottom()) / 2.0;
                    (shape.left()..shape.right()).contains(&x)
                        && (shape.top()..shape.bottom()).contains(&y)
                })
                .cloned()
                .collect();
            Some(NodeBox {
                label: inside.first()?.0.clone(),
                shape,
                texts: inside,
            })
        })
        .collect()
}

/// Each line of text under a group, with the rectangle that its glyphs advance over.
fn collect_texts(group: &usvg::Group, out: &mut Vec<(String, Box2)>) {
    for node in group.children() {
        match node {
            usvg::Node::Group(group) => collect_texts(group, out),
            usvg::Node::Text(text) => {
                let label: String = text.chunks().iter().map(|chunk| chunk.text()).collect();
                if !label.trim().is_empty() {
                    out.push((label, text.abs_bounding_box()));
                }
            }
            _ => {}
        }
    }
}

/// The extent of the paths under a group.
fn collect_shape(group: &usvg::Group, out: &mut Option<Box2>) {
    for node in group.children() {
        match node {
            usvg::Node::Group(group) => collect_shape(group, out),
            usvg::Node::Path(path) => {
                let area = path.abs_bounding_box();
                *out = Some(match out.take() {
                    None => area,
                    Some(held) => Box2::from_ltrb(
                        held.left().min(area.left()),
                        held.top().min(area.top()),
                        held.right().max(area.right()),
                        held.bottom().max(area.bottom()),
                    )
                    .unwrap_or(held),
                });
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture with `count` boxes, all in one place.
    fn pile(count: usize) -> String {
        let nodes = (0..count).map(|index| {
            format!(
                r#"<g class="node" id="n{index}"><rect x="10" y="10" width="90" height="30"/><text x="20" y="30" font-size="10">N{index}</text></g>"#
            )
        });
        let nodes: String = nodes.collect();
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100" width="200" height="100">{nodes}</svg>"#
        )
    }

    #[test]
    fn the_findings_have_a_limit() {
        // Five boxes make ten pairs.
        let found = findings(&pile(5));
        assert_eq!(found.len(), FINDINGS_MAX + 1);
        assert_eq!(found[0], "box \"N0\" is over box \"N1\"");
        assert_eq!(found[FINDINGS_MAX], "and 2 more");

        // 44,850 pairs, and the checks stop long before the last one.
        let svg = pile(300);
        let tree = text::resolve(&svg).expect("a tree");
        let boxes = node_boxes(&Document::parse(&svg).expect("a document"), &tree);
        assert_eq!(defects(&tree, &boxes, &[]).len(), DEFECTS_MAX);
        let found = findings(&svg);
        assert_eq!(found.len(), FINDINGS_MAX + 1);
        assert_eq!(found[FINDINGS_MAX], "and many more");
    }
}
