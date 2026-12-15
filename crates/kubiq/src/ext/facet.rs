//! The facet container: one spec per way an item tab can draw a node (`inbox-unified-explorer`
//! §4, §6.2).
//!
//! **A facet is a viewer widened from "claims a path" to "claims a node".** An item tab draws its
//! node on one facet at a time, and the facets that claim the node are its subtabs, in registration
//! order. The first is the default. The subtab row is hidden when one facet claims the node.
//!
//! The base registers one facet, `Content`: a file or a document drawn by its viewer, so every
//! viewer in `ext::viewer` is the `Content` facet's own dispatch, unchanged. An edition adds a
//! facet the way it adds a viewer: [`register`] into the registry it receives on `Contributions`.
//!
//! The order is resolved **once** and cached for the process, never walked in a draw path.

use std::collections::HashMap;
use std::sync::OnceLock;

use gpui::{AnyElement, Context, Window};

use super::{Registry, SlotId, Slotted, ids};
use crate::app::AppState;
use crate::state::item::ItemKey;
use crate::state::node::{Node, NodeKind};

/// The one group a facet is registered in.
pub const GROUPS: &[SlotId] = &[ids::FACET];

/// Draws one facet of one item.
pub type Render = fn(&AppState, &ItemKey, &mut Window, &mut Context<AppState>) -> AnyElement;

/// One facet.
pub struct FacetSpec {
    pub id: SlotId,
    /// What the subtab says.
    pub label: &'static str,
    /// Whether this facet draws a node. A pure function: it opens nothing and is asked often.
    pub claims: fn(&Node) -> bool,
    pub render: Render,
}

impl Slotted for FacetSpec {
    fn id(&self) -> SlotId {
        self.id
    }
}

/// Registers a facet. The one way in, base or second edition.
pub fn register(reg: &mut Registry<FacetSpec>, spec: FacetSpec) {
    reg.insert(ids::FACET, spec);
}

/// The base's facets: `Content`, then `Query`.
pub fn base_registry() -> Registry<FacetSpec> {
    let mut reg = Registry::new();
    register(
        &mut reg,
        FacetSpec {
            id: ids::FACET_CONTENT,
            label: "Content",
            claims: content_claims,
            render: crate::ui::item::render_content,
        },
    );
    register(
        &mut reg,
        FacetSpec {
            id: ids::FACET_QUERY,
            label: "Query",
            claims: query_claims,
            render: crate::ui::db::sql::render_query,
        },
    );
    reg
}

/// The `Content` facet draws whatever has bytes to read: a file, a document, a project query
/// file. A query store file has no file buffer, so only `Query` draws it.
pub fn content_claims(node: &Node) -> bool {
    let in_store = node
        .uri
        .as_ref()
        .is_some_and(|uri| uri.source == crate::state::node::SourceRef::Queries);
    matches!(
        node.kind,
        NodeKind::File | NodeKind::Document | NodeKind::QueryFile
    ) && !in_store
}

/// The `Query` facet draws a query file: its editor, its connection, Run and the results.
pub fn query_claims(node: &Node) -> bool {
    node.kind == NodeKind::QueryFile
}

struct Resolved {
    order: Vec<&'static FacetSpec>,
    by_id: HashMap<SlotId, &'static FacetSpec>,
}

static RESOLVED: OnceLock<Resolved> = OnceLock::new();

/// Installs the composed registry, before the first window. Nothing installed resolves
/// [`base_registry`] instead.
///
/// # Panics
/// If the order has already been resolved — a second `install`, or one after something asked.
pub fn install(reg: Registry<FacetSpec>) {
    if RESOLVED.set(resolve(reg)).is_err() {
        panic!("ext::facet: the facet container was already resolved before install");
    }
}

fn resolve(reg: Registry<FacetSpec>) -> Resolved {
    // Leaked deliberately and exactly once, the way every other container's is.
    let reg: &'static mut Registry<FacetSpec> = Box::leak(Box::new(reg));
    let order = Registry::resolve(reg, GROUPS);
    let by_id = order.iter().map(|spec| (spec.id, *spec)).collect();
    Resolved { order, by_id }
}

fn resolved() -> &'static Resolved {
    RESOLVED.get_or_init(|| resolve(base_registry()))
}

/// One facet by id, or `None` for an id nothing is registered under.
pub fn spec(id: SlotId) -> Option<&'static FacetSpec> {
    resolved().by_id.get(&id).copied()
}

/// The facets that claim `node`, in registration order: an item tab's subtabs.
pub fn for_node(node: &Node) -> Vec<&'static FacetSpec> {
    claiming(&resolved().order, node)
}

/// The facets of `order` that claim `node`. Split out so a test can ask over a registry of its own.
pub fn claiming(order: &[&'static FacetSpec], node: &Node) -> Vec<&'static FacetSpec> {
    order
        .iter()
        .copied()
        .filter(|spec| (spec.claims)(node))
        .collect()
}

/// The facet an item draws: `active` when it still claims the node, else the node's default, else
/// `Content`.
pub fn shown(node: &Node, active: Option<SlotId>) -> SlotId {
    let claimed = for_node(node);
    active
        .filter(|id| claimed.iter().any(|spec| spec.id == *id))
        .or_else(|| claimed.first().map(|spec| spec.id))
        .unwrap_or(ids::FACET_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::node::NodeCaps;

    fn node(kind: NodeKind) -> Node {
        Node {
            uri: None,
            kind,
            label: String::new(),
            badges: Vec::new(),
            caps: NodeCaps::LEAF,
        }
    }

    #[test]
    fn content_claims_what_has_bytes() {
        assert!(content_claims(&node(NodeKind::File)));
        assert!(content_claims(&node(NodeKind::Document)));
        assert!(!content_claims(&node(NodeKind::Table)));
    }

    #[test]
    fn a_file_shows_content_and_an_unclaimed_active_facet_falls_back() {
        let file = node(NodeKind::File);
        assert_eq!(for_node(&file).len(), 1);
        assert_eq!(shown(&file, None), ids::FACET_CONTENT);
        assert_eq!(
            shown(&file, Some(SlotId::new("nobody.claims"))),
            ids::FACET_CONTENT
        );
    }
}
