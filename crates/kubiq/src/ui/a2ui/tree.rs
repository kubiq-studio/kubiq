//! `Tree`: the kit's explorer row over nodes from the data model.
//!
//! Which nodes are open is a list of ids. It is bound, or the component keeps it. With neither, the
//! first level starts open, because a tree that shows only its roots says nothing.

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, px, uniform_list,
};
use gpui_component::{Sizable as _, Size};
use serde_json::{Value, json};

use crate::state::a2ui::data::{self, Line};
use crate::state::a2ui::transient::Memo;
use crate::theme::{self, Family, Role};
use crate::ui::eid2;
use crate::ui::kit::{Disclosure, elided, mono, row_font, row_height, tree_line};

use super::controls::context;
use super::icons;
use super::layout::sized;
use super::registry::{Emit, ExtCtx, Hold};
use super::tone::tone;

struct Prepared {
    nodes: Value,
    /// The open nodes as the surface has them, and the ids that this reads as.
    held: Value,
    expanded: Vec<String>,
    lines: Vec<Line>,
}

impl Prepared {
    fn read(ext: &ExtCtx) -> Self {
        let nodes = ext.value("nodes").into_owned();
        let held = ext.held("expanded").into_owned();
        let expanded: Vec<String> = match &held {
            Value::Array(ids) => ids.iter().map(data::text).collect(),
            _ => data::flatten(&nodes, &HashSet::new())
                .into_iter()
                .filter(|line| line.open.is_some())
                .map(|line| line.id)
                .collect(),
        };
        let lines = data::flatten(&nodes, &expanded.iter().cloned().collect());
        Self {
            nodes,
            held,
            expanded,
            lines,
        }
    }

    /// Whether this still shows what the surface has.
    fn shows(&self, ext: &ExtCtx) -> bool {
        self.held == *ext.held("expanded") && self.nodes == *ext.value("nodes")
    }

    fn fire(&self, line: &Line, fire: &Option<Emit>, window: &mut Window, cx: &mut App) {
        let node = data::node_at(&self.nodes, &line.at);
        if let (Some(fire), Some(node)) = (fire, node) {
            fire(
                context([("id", json!(line.id)), ("node", node.clone())]),
                window,
                cx,
            );
        }
    }
}

#[derive(Clone)]
struct Handlers {
    memo: Rc<Memo<Prepared>>,
    select: Hold,
    selected: Option<Emit>,
    expand: Hold,
    toggled: Option<Emit>,
}

impl Handlers {
    fn toggle(&self, tree: &Prepared, line: &Line, window: &mut Window, cx: &mut App) {
        self.memo.forget();
        let next = data::toggled(&tree.expanded, &line.id);
        (self.expand)(json!(next), window, cx);
        tree.fire(line, &self.toggled, window, cx);
    }
}

pub(super) fn draw(ext: &ExtCtx) -> AnyElement {
    let memo = ext.remembered::<Memo<Prepared>>();
    let tree = memo.get_from(
        ext.ctx.revision,
        |held| held.shows(ext),
        || Prepared::read(ext),
    );
    let selected = data::text(&ext.held("selected"));
    let pressed = Handlers {
        memo,
        select: ext.hold("selected"),
        selected: ext.event("onSelect"),
        expand: ext.hold("expanded"),
        toggled: ext.event("onToggle"),
    };
    let count = tree.lines.len();
    let natural = row_height(row_font()) * count as f32;
    let key = SharedString::from(ext.key.to_string());

    let list = uniform_list(
        ext.eid("tree"),
        count,
        move |range: Range<usize>, _: &mut Window, _: &mut App| {
            range
                .filter_map(|at| tree.lines.get(at))
                .map(|line| row(&key, &tree, line, &selected, &pressed))
                .collect()
        },
    );
    let bounded = ext.height().is_some() || ext.fills();
    // A tree that has a place of its own keeps off its edge. One in a page has the page's space.
    let list = list
        .flex_1()
        .min_h(px(0.))
        .when(bounded, |this| this.py_2());
    sized(ext, div().flex().flex_col())
        .min_w(px(0.))
        .when(!bounded, |this| this.h(px(natural)).flex_none())
        .child(crate::ui::kit::scroll_area(list))
        .into_any_element()
}

fn row(
    key: &SharedString,
    tree: &Rc<Prepared>,
    line: &Line,
    selected: &str,
    pressed: &Handlers,
) -> AnyElement {
    let node = data::node_at(&tree.nodes, &line.at).unwrap_or(&Value::Null);
    let word = |name: &str| node.get(name).map(data::text).unwrap_or_default();
    let label = match word("label") {
        label if label.is_empty() => line.id.clone(),
        label => label,
    };
    let named = word("tone");
    let ink = tone(&named).ink;
    let icon = icons::icon(&word("icon"));
    let (detail, badge) = (word("detail"), word("badge"));
    let is_selected = !selected.is_empty() && selected == line.id;

    let disclosure = match line.open {
        None => Disclosure::Gap,
        Some(open) => {
            let (tree, line, pressed) = (tree.clone(), line.clone(), pressed.clone());
            Disclosure::twisty(
                eid2("a2ui-twisty", key, line.id.clone()),
                open,
                move |_, window, cx| pressed.toggle(&tree, &line, window, cx),
            )
        }
    };
    let mark = div()
        .flex()
        .flex_none()
        .justify_center()
        .children(icon.map(|icon| {
            icon.with_size(Size::XSmall)
                .text_color(match named.is_empty() {
                    true => theme::text_muted(),
                    false => ink,
                })
        }));
    // The name keeps its room and the detail gives way, because the name is what is scanned.
    let name = elided(
        eid2("a2ui-node-name", key, &line.id),
        label,
        theme::text(),
        theme::font(Family::Chrome, Role::Body),
    );

    let (tree, held, pressed) = (tree.clone(), line.clone(), pressed.clone());
    tree_line(
        eid2("a2ui-node", key, &line.id),
        line.depth,
        is_selected,
        row_font(),
        disclosure,
        mark,
        name,
    )
    .w_full()
    .children((!detail.is_empty()).then(|| {
        div()
            .flex_none()
            .max_w(px(theme::scaled(110.)))
            .truncate()
            .text_size(theme::font(Family::Chrome, Role::Meta))
            .text_color(theme::text_faint())
            .child(SharedString::from(detail))
    }))
    .children((!badge.is_empty()).then(|| {
        let ink = match named.is_empty() {
            true => theme::text_muted(),
            false => ink,
        };
        mono(badge, ink)
            .flex_none()
            .pl_1()
            .text_size(theme::font(Family::Chrome, Role::Meta))
    }))
    .on_click(move |event, window, cx| {
        // The second press of a double click opens the node. The first one chose it.
        if event.click_count() > 1 {
            if held.open.is_some() {
                pressed.toggle(&tree, &held, window, cx);
            }
            return;
        }
        (pressed.select)(json!(held.id), window, cx);
        tree.fire(&held, &pressed.selected, window, cx);
    })
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_is_laid_flat_once_for_each_value() {
        super::super::registry::tests::prepares_once::<Prepared>(
            json!({"component": "Tree", "nodes": {"path": "/nodes"}, "expanded": {"path": "/open"}}),
            json!({"nodes": [{"id": "a", "children": [{"id": "b"}]}], "open": []}),
            &[("/open", json!(["a"])), ("/nodes/0/label", json!("A"))],
        );
    }
}
