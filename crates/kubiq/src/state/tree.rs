//! The generic explorer tree: flattening, the name filter and the keyboard cursor, said once for
//! every source (`inbox-unified-explorer` §6.1).
//!
//! **The tree does not own the nodes.** Each source keeps the loaded tree its messages build — a
//! KB source's folders, a connection's structure — and implements [`TreeNode`] over it. What is
//! the same for all of them lives here: which rows are visible, which twisty reads open, where the
//! cursor goes on a key. A source adds nothing to this file to get a tree.
//!
//! **The filter fetches nothing.** It answers over what is loaded: a node whose label contains the
//! needle, case-insensitively, plus the ancestors that lead to one. A source with a filter walk of
//! its own (the project files) asks the host and merges the answer before the tree sees it.

/// One node of a source's loaded tree, as the generic tree reads it.
pub trait TreeNode: Sized {
    /// What a row is found by: the cursor, a selection, a reveal.
    type Key: PartialEq + Clone;

    fn key(&self) -> &Self::Key;

    /// The children loaded so far, in the source's order.
    fn children(&self) -> &[Self];

    /// Whether the user has the node open.
    fn expanded(&self) -> bool;

    /// Whether the node itself matches a lowercase, non-empty needle. A row that is not a thing
    /// (a note) answers false and is never kept by a filter.
    fn matches(&self, needle: &str) -> bool;

    /// Whether this node or anything loaded under it matches.
    fn matches_deep(&self, needle: &str) -> bool {
        self.matches(needle) || self.children().iter().any(|c| c.matches_deep(needle))
    }
}

/// One visible line of a flattened tree.
pub struct Row<'a, N> {
    pub depth: usize,
    pub node: &'a N,
    /// Whether the twisty reads open: the node's own flag, or forced by a filter that kept it for
    /// a match under it.
    pub open: bool,
}

impl<N> Clone for Row<'_, N> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<N> Copy for Row<'_, N> {}

/// The lowercase needle a filter field's text stands for. Empty is "no filter".
pub fn needle(filter: &str) -> String {
    filter.trim().to_lowercase()
}

/// Flatten what is visible under `nodes`, depth first, starting at `depth`. With no needle that is
/// every node and every expanded node's children. With one it is every loaded node that matches,
/// plus the ancestors that lead to one.
pub fn flatten_into<'a, N: TreeNode>(
    nodes: &'a [N],
    depth: usize,
    needle: &str,
    out: &mut Vec<Row<'a, N>>,
) {
    for node in nodes {
        if needle.is_empty() {
            out.push(Row {
                depth,
                node,
                open: node.expanded(),
            });
            if node.expanded() {
                flatten_into(node.children(), depth + 1, needle, out);
            }
            continue;
        }
        if !node.matches_deep(needle) {
            continue;
        }
        let below = node.children().iter().any(|c| c.matches_deep(needle));
        out.push(Row {
            depth,
            node,
            open: below,
        });
        flatten_into(node.children(), depth + 1, needle, out);
    }
}

/// [`flatten_into`] from the roots, with the filter field's raw text.
pub fn flatten<'a, N: TreeNode>(roots: &'a [N], filter: &str) -> Vec<Row<'a, N>> {
    let mut out = Vec::new();
    flatten_into(roots, 0, &needle(filter), &mut out);
    out
}

/// Where the cursor sits in `rows`.
pub fn position<N: TreeNode>(rows: &[Row<'_, N>], cursor: Option<&N::Key>) -> Option<usize> {
    let key = cursor?;
    rows.iter().position(|row| row.node.key() == key)
}

/// The key `delta` rows away from the cursor, clamped to the ends. With no cursor, a step down
/// lands on the first row and a step up on the last. `None` when there are no rows.
pub fn step<N: TreeNode>(
    rows: &[Row<'_, N>],
    cursor: Option<&N::Key>,
    delta: isize,
) -> Option<N::Key> {
    if rows.is_empty() {
        return None;
    }
    let next = match position(rows, cursor) {
        Some(at) => (at as isize + delta).clamp(0, rows.len() as isize - 1) as usize,
        None if delta < 0 => rows.len() - 1,
        None => 0,
    };
    Some(rows[next].node.key().clone())
}

/// The key of the nearest visible row above the cursor with a smaller depth: where Left goes.
pub fn parent<N: TreeNode>(rows: &[Row<'_, N>], cursor: Option<&N::Key>) -> Option<N::Key> {
    let at = position(rows, cursor)?;
    let depth = rows[at].depth;
    rows[..at]
        .iter()
        .rev()
        .find(|row| row.depth < depth)
        .map(|row| row.node.key().clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct T {
        key: &'static str,
        open: bool,
        children: Vec<T>,
    }

    impl TreeNode for T {
        type Key = &'static str;
        fn key(&self) -> &&'static str {
            &self.key
        }
        fn children(&self) -> &[T] {
            &self.children
        }
        fn expanded(&self) -> bool {
            self.open
        }
        fn matches(&self, needle: &str) -> bool {
            self.key.contains(needle)
        }
    }

    fn t(key: &'static str, open: bool, children: Vec<T>) -> T {
        T {
            key,
            open,
            children,
        }
    }

    fn tree() -> Vec<T> {
        vec![
            t(
                "src",
                true,
                vec![
                    t("lib", false, vec![t("deep", false, vec![])]),
                    t("main", false, vec![]),
                ],
            ),
            t("docs", false, vec![t("guide", false, vec![])]),
        ]
    }

    fn keys(rows: &[Row<'_, T>]) -> Vec<(&'static str, usize, bool)> {
        rows.iter().map(|r| (r.node.key, r.depth, r.open)).collect()
    }

    #[test]
    fn no_filter_follows_the_open_flags() {
        let roots = tree();
        assert_eq!(
            keys(&flatten(&roots, "")),
            vec![
                ("src", 0, true),
                ("lib", 1, false),
                ("main", 1, false),
                ("docs", 0, false)
            ]
        );
    }

    #[test]
    fn a_filter_keeps_matches_and_their_ancestors_open() {
        let roots = tree();
        assert_eq!(
            keys(&flatten(&roots, "  DEE ")),
            vec![("src", 0, true), ("lib", 1, true), ("deep", 2, false)]
        );
    }

    #[test]
    fn the_cursor_steps_clamps_and_finds_its_parent() {
        let roots = tree();
        let rows = flatten(&roots, "");
        assert_eq!(step(&rows, None, 1), Some("src"));
        assert_eq!(step(&rows, None, -1), Some("docs"));
        assert_eq!(step(&rows, Some(&"docs"), 5), Some("docs"));
        assert_eq!(step(&rows, Some(&"lib"), 1), Some("main"));
        assert_eq!(parent(&rows, Some(&"main")), Some("src"));
        assert_eq!(parent(&rows, Some(&"src")), None);
        assert_eq!(position(&rows, Some(&"main")), Some(2));
    }
}
