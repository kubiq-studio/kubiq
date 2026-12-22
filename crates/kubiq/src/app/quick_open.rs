//! Cross-source quick-open (`inbox-unified-explorer` §8.3): the hits the explorer's filter finds
//! in every source it searches, and the pick that opens one through the §8.2 rule.
//!
//! The rules are `state::quick_open`'s. What is here reads the window's own lists into its
//! candidates, and opens a hit with the open function its source already has.

use super::*;
use crate::state::node::RootKind;
use crate::state::quick_open::{self, Candidates, DocEntry, Hit, Scope, TableEntry, Target};

impl AppState {
    /// What the explorer's filter asks for now, read off the field.
    ///
    /// In the Explorer lens a text with no prefix searches the project files alone, so it stays the
    /// tree filter. The flat hit list there needs a prefix.
    pub fn quick_scope(&self, cx: &App) -> Scope {
        let text = self.file_filter.read(cx).value().to_string();
        let shown = match self.workbench.rail_mode == RailMode::EXPLORER {
            true => vec![RootKind::Files],
            false => ui::explorer::roots(self, cx),
        };
        quick_open::scope(&text, &shown)
    }

    /// The hit list the explorer draws, or `None` while the explorer draws its sections: a scope
    /// of the project files alone with no prefix (the tree filter), or a text with no prefix under
    /// the three-character floor.
    pub fn quick_hits(&self, cx: &App) -> Option<Vec<Hit>> {
        let scope = self.quick_scope(cx);
        if !scope.is_cross_source() {
            return None;
        }
        if !scope.prefixed && scope.needle.chars().count() < MIN_QUERY {
            return None;
        }
        let candidates = self.quick_candidates(&scope, cx);
        Some(quick_open::hits(&scope, &candidates, MIN_QUERY))
    }

    /// Every source's candidates in the scope, as the window holds them.
    fn quick_candidates(&self, scope: &Scope, cx: &App) -> Candidates {
        let mut out = Candidates::default();
        let Some(open) = self.open_project(cx) else {
            return out;
        };
        if scope.roots.contains(&RootKind::Files) && scope.needle.chars().count() >= MIN_QUERY {
            // With no prefix the lens's leaf filter applies, as it does to the tree.
            let leaves = open.explorer.leaves.as_ref().filter(|_| !scope.prefixed);
            out.files = open
                .explorer
                .rows(&scope.needle)
                .into_iter()
                .filter(|row| !row.path.is_empty())
                .filter(|row| leaves.is_none_or(|leaves| leaves.keep(row)))
                .map(|row| (row.name, row.path, row.is_dir))
                .collect();
        }
        if scope.roots.contains(&RootKind::Kb) {
            for view in &open.kb.sources {
                let source = view.name().to_string();
                walk_docs(view.id(), &source, &view.children, &mut out.docs);
            }
        }
        if scope.roots.contains(&RootKind::Data) {
            for root in &open.db.tree.roots {
                walk_tables(root, &root.label, &mut out.tables);
            }
        }
        if scope.roots.contains(&RootKind::Queries) {
            out.queries = open.db.queries.files.clone();
        }
        if scope.roots.contains(&RootKind::Apis) {
            out.requests = open.api.quick_entries();
        }
        out
    }

    /// Move the hit cursor one row down, back to the top after the last.
    pub fn step_quick_cursor(&mut self, cx: &mut Context<Self>) {
        let count = self.quick_hits(cx).map_or(0, |hits| hits.len());
        self.workbench.quick_cursor = match count {
            0 => 0,
            n => (self.workbench.quick_cursor + 1) % n,
        };
        cx.notify();
    }

    /// Open the hit at `index` and clear the field, so the explorer draws its sections again.
    pub fn pick_quick_hit(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hit) = self
            .quick_hits(cx)
            .and_then(|hits| hits.into_iter().nth(index))
        else {
            return;
        };
        self.file_filter
            .clone()
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.workbench.quick_cursor = 0;
        self.open_quick_target(hit.target, cx);
    }

    /// Open what a hit names, landing in a lens that shows it (§8.2): a file through the link
    /// rule, a document, a table or a query file in the current lens when it shows that source and
    /// in the tab's home lens otherwise.
    pub fn open_quick_target(&mut self, target: Target, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        match target {
            Target::File { path, is_dir } => {
                let view = match is_dir {
                    true => View::Explorer { path },
                    false => View::Ide { key: path },
                };
                self.navigate(Destination::new(project, view), cx);
            }
            Target::Doc(key) => {
                let kind = PanelKind::item(key.tab_key());
                self.land_for(RootKind::Kb, &kind, cx);
                self.click_kb_row(key.source, key.path, cx);
            }
            Target::Table { conn, id } => {
                let key = self
                    .db(cx)
                    .and_then(|db| db.tree.node(conn, &id))
                    .and_then(|node| node.table_ref())
                    .map(|table| crate::state::db::db_table_key(conn, &table));
                let Some(key) = key else {
                    return;
                };
                self.land_for(RootKind::Data, &PanelKind::DbItem(key), cx);
                self.open_db_node_table(conn, &id, cx);
            }
            Target::Query(path) => {
                let kind = PanelKind::item(crate::state::item::query_tab_key(&path));
                self.land_for(RootKind::Queries, &kind, cx);
                self.open_query_file(&path, cx);
            }
            Target::Api(file) => {
                let kind = PanelKind::ApiRequest(crate::state::api::api_key(&file));
                self.land_for(RootKind::Apis, &kind, cx);
                self.open_api_file(file, cx);
            }
        }
        cx.notify();
    }
}

/// Every document a KB source's listed tree holds.
fn walk_docs(
    source: kubiq_proto::ids::KbSourceId,
    name: &str,
    nodes: &[crate::state::explorer::FileNode],
    out: &mut Vec<DocEntry>,
) {
    use crate::state::explorer::NodeKind;
    for node in nodes {
        match &node.kind {
            NodeKind::File => out.push(DocEntry {
                key: crate::state::kb::KbDocKey::new(source, node.path.clone()),
                source: name.to_string(),
            }),
            NodeKind::Dir { children, .. } => walk_docs(source, name, children, out),
        }
    }
}

/// Every table and view the database tree has listed, with the place it sits in.
fn walk_tables(node: &crate::state::db::tree::Node, place: &str, out: &mut Vec<TableEntry>) {
    use crate::state::db::tree::NodeKind;
    for child in &node.children {
        match &child.kind {
            NodeKind::Object(obj) if obj.kind.is_relation() => out.push(TableEntry {
                conn: child.conn,
                id: child.id.clone(),
                name: child.label.clone(),
                place: place.to_string(),
            }),
            NodeKind::Database(_) | NodeKind::Schema { .. } => {
                walk_tables(child, &format!("{place}/{}", child.label), out)
            }
            NodeKind::Group(_) => walk_tables(child, place, out),
            _ => {}
        }
    }
}
