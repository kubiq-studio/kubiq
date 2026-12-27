//! The rows of the outline tree: the filter, the order, the groups by kind and the overload sets.
//!
//! Everything here reads a list of [`Def`] and answers which rows to draw. Nothing here parses.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::{Def, DefKind, Group};

/// What one row of the outline tree stands for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Item {
    /// An index into the definitions.
    Def(usize),
    /// Sibling definitions that share a name and differ in their parameters. `first` is the index
    /// of the first one in the file. `count` is the size of the whole set, whatever the filter hides.
    Overloads { first: usize, count: usize },
    /// The children of `parent` that belong to one group. `count` is the number of rows directly
    /// under it that show, and an overload set is one row.
    Group {
        group: Group,
        parent: Option<usize>,
        count: usize,
    },
}

impl Item {
    /// The key that names this row in a set of folded rows.
    ///
    /// The name of a definition never holds a line break, so a key that starts with one is never
    /// the key of a definition.
    pub fn fold_key(&self, defs: &[Def]) -> (String, u32) {
        let of = |index: usize| {
            defs.get(index)
                .map_or(("", 0), |def| (def.name.as_str(), def.line))
        };
        match self {
            Item::Def(index) => {
                let (name, line) = of(*index);
                (name.to_string(), line)
            }
            Item::Overloads { first, .. } => {
                let (name, line) = of(*first);
                (format!("\noverloads\n{name}"), line)
            }
            Item::Group { group, parent, .. } => {
                let (name, line) = parent.map_or(("", 0), of);
                (format!("\ngroup {}\n{name}", group.label()), line)
            }
        }
    }
}

/// One row of the outline tree.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TreeRow {
    pub item: Item,
    /// The drawn depth. A group and an overload set each add one level.
    pub depth: u32,
    /// Whether any row under this one can show. A child that the filter drops does not count.
    pub has_children: bool,
    /// Whether the rows under this one are in the list.
    pub open: bool,
    /// Whether the row is here only because a definition under it shows.
    pub dim: bool,
}

/// How the outline tree is filtered and arranged.
pub struct TreeOptions<'a> {
    /// `text` is a part of a name. `kind:text` is a part of a name of one kind. `@text` is a part
    /// of an annotation. `#2` is the headings up to level 2.
    pub filter: &'a str,
    /// Sort siblings by name.
    pub by_name: bool,
    /// Put siblings under a row for each [`Group`].
    pub by_kind: bool,
    /// The kinds whose rows are dropped.
    pub hidden: &'a HashSet<DefKind>,
}

/// A filter, read. All text is lower-case.
enum Matcher {
    Name(String),
    Kind(Vec<DefKind>, String),
    Annotation(String),
    Level(u8),
}

impl Matcher {
    /// `None` for a blank filter, which every definition passes.
    fn read(filter: &str, defs: &[Def]) -> Option<Self> {
        let query = filter.trim().to_lowercase();
        if query.is_empty() {
            return None;
        }
        if let Some(text) = query.strip_prefix('@') {
            return Some(Matcher::Annotation(text.to_string()));
        }
        if let Some(level) = query.strip_prefix('#')
            && level.len() == 1
            && let Ok(level) = level.parse()
        {
            return Some(Matcher::Level(level));
        }
        // A prefix that names no kind of this file is text: `std:` in a file with `std::fmt`.
        if let Some((prefix, text)) = query.split_once(':') {
            let mut kinds: Vec<DefKind> = Vec::new();
            for def in defs {
                if !kinds.contains(&def.kind) && def.kind.keys().contains(&prefix) {
                    kinds.push(def.kind);
                }
            }
            if !kinds.is_empty() {
                return Some(Matcher::Kind(kinds, text.trim_start().to_string()));
            }
        }
        Some(Matcher::Name(query))
    }

    fn accepts(&self, def: &Def) -> bool {
        let named = |text: &str| def.name.to_lowercase().contains(text);
        match self {
            Matcher::Name(text) => named(text),
            Matcher::Kind(kinds, text) => kinds.contains(&def.kind) && named(text),
            Matcher::Annotation(text) => def
                .facts
                .annotations
                .iter()
                .any(|annotation| annotation.to_lowercase().contains(text)),
            Matcher::Level(level) => def.kind == DefKind::Heading && def.facts.level <= *level,
        }
    }
}

/// The part of a filter to highlight in the names, in lower case. Empty for a filter that does not
/// read the names.
pub fn filter_needle(filter: &str, defs: &[Def]) -> String {
    match Matcher::read(filter, defs) {
        Some(Matcher::Name(text) | Matcher::Kind(_, text)) => text,
        Some(Matcher::Annotation(_) | Matcher::Level(_)) | None => String::new(),
    }
}

/// Siblings arranged, before the filter drops any of them.
enum Unit {
    Def(usize),
    Overloads(Vec<usize>),
    Group(Group, Option<usize>, Vec<Unit>),
}

impl Unit {
    /// The first definition the unit holds. No unit is empty.
    fn first(&self) -> usize {
        match self {
            Unit::Def(index) => *index,
            Unit::Overloads(set) => set[0],
            Unit::Group(_, _, units) => units[0].first(),
        }
    }
}

/// Puts each set of overloads in one unit, at the place of its first member.
///
/// Definitions with one name and equal parameters are not overloads: they replace each other.
fn overloads(defs: &[Def], siblings: Vec<usize>) -> Vec<Unit> {
    let mut sets: HashMap<&str, Vec<usize>> = HashMap::new();
    for &index in &siblings {
        let def = &defs[index];
        let callable = matches!(
            def.kind,
            DefKind::Method | DefKind::Function | DefKind::Constructor
        );
        if callable && def.facts.overloads && def.facts.params.is_some() {
            sets.entry(&def.name).or_default().push(index);
        }
    }
    sets.retain(|_, set| {
        set.iter()
            .any(|index| defs[*index].facts.params != defs[set[0]].facts.params)
    });
    siblings
        .into_iter()
        .filter_map(|index| match sets.get(defs[index].name.as_str()) {
            Some(set) if set[0] == index => Some(Unit::Overloads(set.clone())),
            Some(set) if set.contains(&index) => None,
            _ => Some(Unit::Def(index)),
        })
        .collect()
}

/// The units of one list of siblings, in the order they are drawn.
fn arrange(
    defs: &[Def],
    mut siblings: Vec<usize>,
    parent: Option<usize>,
    options: &TreeOptions,
) -> Vec<Unit> {
    if options.by_name {
        siblings.sort_by_cached_key(|index| {
            let name = &defs[*index].name;
            name.trim_start_matches('_').to_lowercase()
        });
    }
    // The order of a document is its meaning, so its parts are never grouped.
    let document = siblings.iter().any(|index| {
        matches!(
            defs[*index].kind,
            DefKind::Heading | DefKind::Code | DefKind::Table
        )
    });
    let units = overloads(defs, siblings);
    if !options.by_kind || document {
        return units;
    }
    let mut groups: BTreeMap<Group, Vec<Unit>> = BTreeMap::new();
    for unit in units {
        let group = defs[unit.first()].kind.group();
        groups.entry(group).or_default().push(unit);
    }
    if groups.len() < 2 {
        return groups.into_values().flatten().collect();
    }
    groups
        .into_iter()
        .map(|(group, units)| Unit::Group(group, parent, units))
        .collect()
}

/// The rows the outline tree draws, in order.
///
/// A definition that passes the filter keeps its ancestors, and so does one of a kind that is not
/// hidden. An ancestor that is here only for that is `dim`. While a filter is set, `folded` is
/// ignored so that every match shows. `folded` answers for the [`Item::fold_key`] of a row whether
/// the rows under it are hidden.
pub fn tree_rows(
    defs: &[Def],
    options: &TreeOptions,
    folded: impl Fn(&(String, u32)) -> bool,
) -> Vec<TreeRow> {
    let matcher = Matcher::read(options.filter, defs);
    let own: Vec<bool> = defs
        .iter()
        .map(|def| {
            !options.hidden.contains(&def.kind) && matcher.as_ref().is_none_or(|m| m.accepts(def))
        })
        .collect();
    let mut shown = vec![false; defs.len()];
    for index in (0..defs.len()).filter(|index| own[*index]) {
        let mut at = Some(index);
        while let Some(i) = at.filter(|i| *i < defs.len() && !shown[*i]) {
            shown[i] = true;
            at = defs[i].parent;
        }
    }
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); defs.len()];
    let mut roots = Vec::new();
    for (index, def) in defs.iter().enumerate() {
        match def.parent {
            Some(parent) if parent < defs.len() => children[parent].push(index),
            _ => roots.push(index),
        }
    }

    let visible = |unit: &Unit| match unit {
        Unit::Def(index) => shown[*index],
        Unit::Overloads(set) => set.iter().any(|index| shown[*index]),
        // A group is one level deep: it holds definitions and overload sets, never a group.
        Unit::Group(_, _, units) => units.iter().any(|unit| match unit {
            Unit::Overloads(set) => set.iter().any(|index| shown[*index]),
            other => shown[other.first()],
        }),
    };
    let mut rows = Vec::new();
    let mut stack: Vec<(Unit, u32)> = arrange(defs, roots, None, options)
        .into_iter()
        .rev()
        .map(|unit| (unit, 0))
        .collect();
    while let Some((unit, depth)) = stack.pop() {
        if !visible(&unit) {
            continue;
        }
        let (item, dim, mut under) = match unit {
            Unit::Def(index) => {
                let siblings = std::mem::take(&mut children[index]);
                let under = arrange(defs, siblings, Some(index), options);
                (Item::Def(index), !own[index], under)
            }
            Unit::Overloads(set) => {
                let item = Item::Overloads {
                    first: set[0],
                    count: set.len(),
                };
                let dim = !set.iter().any(|index| own[*index]);
                (item, dim, set.into_iter().map(Unit::Def).collect())
            }
            Unit::Group(group, parent, units) => {
                let count = units.iter().filter(|unit| visible(unit)).count();
                let item = Item::Group {
                    group,
                    parent,
                    count,
                };
                (item, false, units)
            }
        };
        under.retain(|unit| visible(unit));
        let has_children = !under.is_empty();
        let open = has_children && (matcher.is_some() || !folded(&item.fold_key(defs)));
        rows.push(TreeRow {
            item,
            depth,
            has_children,
            open,
            dim,
        });
        if open {
            stack.extend(under.into_iter().rev().map(|unit| (unit, depth + 1)));
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outline;

    const JAVA: &str = "\
class Notice {
    void send(Id id) {}
    int size;
    @Override
    public String toString() { return null; }
    void send(Id id, Text text) {}
    Notice() {}
    interface Listener { void sent(); }
}
";

    /// Draws the rows as text: the depth as dots, `+` or `-` for open or folded, `~` for dim.
    fn draw(defs: &[Def], rows: &[TreeRow]) -> Vec<String> {
        rows.iter()
            .map(|row| {
                let name = match &row.item {
                    Item::Def(index) => defs[*index].name.clone(),
                    Item::Overloads { first, count } => format!("{} x{count}", defs[*first].name),
                    Item::Group { group, count, .. } => format!("[{} {count}]", group.label()),
                };
                let fold = match (row.has_children, row.open) {
                    (true, true) => "+",
                    (true, false) => "-",
                    _ => "",
                };
                let dim = if row.dim { "~" } else { "" };
                format!("{}{fold}{dim}{name}", ".".repeat(row.depth as usize))
            })
            .collect()
    }

    fn options<'a>(filter: &'a str, hidden: &'a HashSet<DefKind>) -> TreeOptions<'a> {
        TreeOptions {
            filter,
            by_name: false,
            by_kind: false,
            hidden,
        }
    }

    fn filtered(defs: &[Def], filter: &str) -> Vec<String> {
        draw(
            defs,
            &tree_rows(defs, &options(filter, &HashSet::new()), |_| true),
        )
    }

    #[test]
    fn overloads_are_one_row_at_the_place_of_the_first() {
        let defs = outline(JAVA, "java");
        let none = HashSet::new();
        assert_eq!(
            draw(&defs, &tree_rows(&defs, &options("", &none), |_| false)),
            [
                "+Notice",
                ".+send x2",
                "..send",
                "..send",
                ".size",
                ".toString",
                ".Notice",
                ".+Listener",
                "..sent",
            ]
        );
        let key = Item::Overloads { first: 1, count: 2 }.fold_key(&defs);
        let rows = tree_rows(&defs, &options("", &none), |k| *k == key);
        assert_eq!(draw(&defs, &rows)[..3], ["+Notice", ".-send x2", ".size"]);
    }

    #[test]
    fn only_a_language_with_overloads_has_them() {
        let python = outline("def f(a): pass\ndef f(b, c): pass\n", "py");
        assert_eq!(filtered(&python, ""), ["f", "f"]);
        // Two `impl` blocks: the methods are siblings here, and belong to two types.
        let rust = outline(
            "impl A { fn new() {} }\nimpl B { fn new(a: u8) {} }\n",
            "rs",
        );
        assert_eq!(filtered(&rust, ""), ["new", "new"]);
        // Equal parameters: the second replaces the first, or the file has an error.
        let java = outline("class A { void f(int a) {} void f(int b) {} }", "java");
        assert_eq!(filtered(&java, "f"), ["+~A", ".f", ".f"]);
        let ts = outline(
            "function f(a: string): void;\nfunction f(a: any) {}\n",
            "ts",
        );
        assert_eq!(filtered(&ts, "f"), ["+f x2", ".f", ".f"]);
    }

    #[test]
    fn groups_wrap_siblings_of_several_kinds() {
        let defs = outline(JAVA, "java");
        let none = HashSet::new();
        let options = TreeOptions {
            by_kind: true,
            ..options("", &none)
        };
        assert_eq!(
            draw(&defs, &tree_rows(&defs, &options, |_| false)),
            [
                "+Notice",
                ".+[Types 1]",
                "..+Listener",
                "...sent",
                ".+[Fields 1]",
                "..size",
                ".+[Constructors 1]",
                "..Notice",
                ".+[Methods 2]",
                "..+send x2",
                "...send",
                "...send",
                "..toString",
            ]
        );
        let methods = Item::Group {
            group: Group::Functions,
            parent: Some(0),
            count: 0,
        };
        let key = methods.fold_key(&defs);
        let rows = draw(&defs, &tree_rows(&defs, &options, |k| *k == key));
        assert_eq!(rows.last().unwrap(), ".-[Methods 2]");

        // A document is never grouped.
        let page = outline("# A\n\n```x\n```\n\n## B\n", "md");
        assert_eq!(
            draw(&page, &tree_rows(&page, &options, |_| false)),
            ["+A", ".x", ".B"]
        );
    }

    #[test]
    fn a_fold_key_never_names_two_kinds_of_row() {
        let defs = outline(JAVA, "java");
        let group = Item::Group {
            group: Group::Types,
            parent: Some(1),
            count: 1,
        };
        let keys: HashSet<_> = [Item::Def(1), Item::Overloads { first: 1, count: 2 }, group]
            .iter()
            .map(|item| item.fold_key(&defs))
            .collect();
        assert_eq!(keys.len(), 3);
        assert_eq!(Item::Def(1).fold_key(&defs), ("send".to_string(), 2));
    }

    #[test]
    fn each_filter_form_reads_its_own_fact() {
        let defs = outline(JAVA, "java");
        assert_eq!(
            filtered(&defs, "SENT"),
            ["+~Notice", ".+~Listener", "..sent"]
        );
        assert_eq!(filtered(&defs, "m:to"), ["+~Notice", ".toString"]);
        assert_eq!(filtered(&defs, " Method: to "), ["+~Notice", ".toString"]);
        assert_eq!(filtered(&defs, "f:"), ["+~Notice", ".size"]);
        assert_eq!(filtered(&defs, "ctor:"), ["+~Notice", ".Notice"]);
        assert_eq!(filtered(&defs, "@over"), ["+~Notice", ".toString"]);
        // No property in the file, so this is text, and no name holds it.
        assert!(filtered(&defs, "p:size").is_empty());

        let page = outline("# A\n## B\n### C\n#### D\n", "md");
        assert_eq!(filtered(&page, "#2"), ["+A", ".B"]);
    }

    #[test]
    fn the_needle_is_the_part_that_reads_the_names() {
        let defs = outline(JAVA, "java");
        let needle = |filter| filter_needle(filter, &defs);
        assert_eq!(needle("  Send "), "send");
        assert_eq!(needle("m: Send"), "send");
        assert_eq!(needle("p:Send"), "p:send");
        assert_eq!(needle("m:"), "");
        assert_eq!(needle("@Over"), "");
        assert_eq!(needle("#2"), "");
        assert_eq!(needle("#include"), "#include");
        assert_eq!(needle(""), "");
    }

    #[test]
    fn a_hidden_kind_stays_only_above_what_shows() {
        let defs = outline(JAVA, "java");
        let hidden = HashSet::from([DefKind::Class, DefKind::Method, DefKind::Field]);
        let rows = tree_rows(&defs, &options("", &hidden), |_| false);
        // Nothing under the interface shows, so it has no children to open.
        assert_eq!(draw(&defs, &rows), ["+~Notice", ".Notice", ".Listener"]);
        // The folds still work: a hidden kind is not a filter.
        let rows = tree_rows(&defs, &options("", &hidden), |_| true);
        assert_eq!(draw(&defs, &rows), ["-~Notice"]);
    }

    #[test]
    fn the_sort_by_name_skips_leading_underscores() {
        let defs = outline("def b(): pass\ndef __C(): pass\ndef _a(): pass\n", "py");
        let none = HashSet::new();
        let options = TreeOptions {
            by_name: true,
            ..options("", &none)
        };
        assert_eq!(
            draw(&defs, &tree_rows(&defs, &options, |_| false)),
            ["_a", "b", "__C"]
        );
    }
}
