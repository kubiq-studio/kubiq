//! The code engine: text in, symbols out. A leaf — no GPUI, no Kubiq crate.
//!
//! **Every answer comes from the text and an extension.** No host message, no index, no project.
//! A file dragged in from outside every project gets its symbols the same as one the tree opened.
//!
//! Each grammar ships the query that names its own definitions — `TAGS_QUERY`, the same one a
//! tags-file generator uses. Markdown is the exception: it ships none, so `queries/markdown`
//! holds the two patterns that pick out its headings.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::{Mutex, OnceLock};

use tree_sitter::{Language, Node, Parser, Query, QueryCursor, StreamingIterator, Tree};

mod outline;
mod project;
mod tree;

pub use outline::{Facts, Visibility, outline};
pub use project::{Supertypes, Symbol, classify, supertypes, symbols};
pub use tree::{Item, TreeOptions, TreeRow, filter_needle, tree_rows};

/// The heading query `tree-sitter-md` does not ship. See the file's own comment.
const MARKDOWN_TAGS: &str = include_str!("../queries/markdown/tags.scm");
/// The function query `tree-sitter-bash` does not ship. See the file's own comment.
const BASH_TAGS: &str = include_str!("../queries/bash/tags.scm");

// The scope queries the grammar crates do not export, vendored from nvim-treesitter. `NOTICE` in
// the folder names the source and the licence.
const BASH_LOCALS: &str = include_str!("../queries/bash/locals.scm");
const C_SHARP_LOCALS: &str = include_str!("../queries/c_sharp/locals.scm");
const GO_LOCALS: &str = include_str!("../queries/go/locals.scm");
const JAVA_LOCALS: &str = include_str!("../queries/java/locals.scm");
const PHP_LOCALS: &str = include_str!("../queries/php/locals.scm");
const PYTHON_LOCALS: &str = include_str!("../queries/python/locals.scm");
const RUST_LOCALS: &str = include_str!("../queries/rust/locals.scm");

/// Buffers past this are not parsed. gpui-component gives up on its own synchronous highlight
/// parse at 256 KB. The outline's debounced rebuild calls [`extract`] off the main thread, but a tab
/// switch and the code navigation gestures call [`extract`], [`symbol_at`] and [`resolve_local`]
/// on it. Past this size each of them answers nothing, because a panel that stalls the window on a
/// generated file is worse than a panel that says nothing.
pub const MAX_BYTES: usize = 512 * 1024;

/// The most rows one file contributes. A generated file with tens of thousands of definitions is a
/// list nobody scrolls, and building the elements for it costs a frame.
pub const MAX_DEFS: usize = 2000;

/// The largest buffer the project tier parses: [`symbols`], [`supertypes`] and [`classify`]. The
/// host's own indexable limit, so every file the index keeps also contributes its symbols. These
/// run on the host's worker threads, never on the window's, so the outline's [`MAX_BYTES`] does
/// not apply.
pub const PROJECT_MAX_BYTES: usize = 1 << 20;

/// The most definitions one file contributes to a project's symbol table. Far above
/// [`MAX_DEFS`]: nobody scrolls the table, and a definition left out of it cannot be jumped to.
/// Counted after duplicates are removed, in reading order.
pub const PROJECT_MAX_DEFS: usize = 50_000;

/// What a definition is, as far as a list of them goes. Taken from the capture name's suffix after
/// `definition.`, which is the only vocabulary the grammars agree on.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DefKind {
    Function,
    Method,
    Class,
    Interface,
    Type,
    Module,
    Constant,
    Macro,
    Property,
    Heading,
    // The kinds below come only from [`outline`]. [`extract`] and the project tier never answer one.
    Enum,
    Record,
    Constructor,
    Field,
    Variable,
    /// The code a script runs when it is started: Python's `if __name__ == "__main__"`.
    Entry,
    /// A fenced code block of a document.
    Code,
    Table,
    /// A suffix this build does not know. Grammars add captures between releases, and a definition
    /// drawn under a blank sigil is better than one silently dropped.
    Other,
}

impl DefKind {
    fn of(capture: &str) -> Self {
        match capture.rsplit('.').next().unwrap_or_default() {
            "function" => DefKind::Function,
            "method" => DefKind::Method,
            "class" | "struct" | "enum" | "union" => DefKind::Class,
            "interface" | "trait" | "protocol" => DefKind::Interface,
            "type" => DefKind::Type,
            "module" | "namespace" | "package" => DefKind::Module,
            "constant" | "field" | "variable" => DefKind::Constant,
            "macro" => DefKind::Macro,
            "property" => DefKind::Property,
            "heading" => DefKind::Heading,
            _ => DefKind::Other,
        }
    }

    /// The one or two characters drawn in the gutter beside the name. A sigil rather than an icon:
    /// the list is monospaced, so a fixed-width mark keeps the names in a column.
    pub fn sigil(self) -> &'static str {
        match self {
            DefKind::Function => "fn",
            DefKind::Method => "m",
            DefKind::Class => "C",
            DefKind::Interface => "I",
            DefKind::Type => "T",
            DefKind::Module => "mod",
            DefKind::Constant => "K",
            DefKind::Macro => "!",
            DefKind::Property => "p",
            DefKind::Heading => "#",
            DefKind::Enum => "E",
            DefKind::Record => "R",
            DefKind::Constructor => "new",
            DefKind::Field => "f",
            DefKind::Variable => "v",
            DefKind::Entry => "▶",
            DefKind::Code => "{}",
            DefKind::Table => "⊞",
            DefKind::Other => "·",
        }
    }

    /// The name of a list of these.
    pub fn plural(self) -> &'static str {
        match self {
            DefKind::Function => "Functions",
            DefKind::Method => "Methods",
            DefKind::Class => "Classes",
            DefKind::Interface => "Interfaces",
            DefKind::Type => "Types",
            DefKind::Module => "Modules",
            DefKind::Constant => "Constants",
            DefKind::Macro => "Macros",
            DefKind::Property => "Properties",
            DefKind::Heading => "Headings",
            DefKind::Enum => "Enums",
            DefKind::Record => "Records",
            DefKind::Constructor => "Constructors",
            DefKind::Field => "Fields",
            DefKind::Variable => "Variables",
            DefKind::Entry => "Entry point",
            DefKind::Code => "Code blocks",
            DefKind::Table => "Tables",
            DefKind::Other => "Other",
        }
    }

    /// The name of one of these, for a sentence.
    pub fn one(self) -> &'static str {
        match self {
            DefKind::Function => "function",
            DefKind::Method => "method",
            DefKind::Class => "class",
            DefKind::Interface => "interface",
            DefKind::Type => "type",
            DefKind::Module => "module",
            DefKind::Constant => "constant",
            DefKind::Macro => "macro",
            DefKind::Property => "property",
            DefKind::Heading => "heading",
            DefKind::Enum => "enum",
            DefKind::Record => "record",
            DefKind::Constructor => "constructor",
            DefKind::Field => "field",
            DefKind::Variable => "variable",
            DefKind::Entry => "entry point",
            DefKind::Code => "code block",
            DefKind::Table => "table",
            DefKind::Other => "definition",
        }
    }

    /// The prefixes that name this kind in a filter, as in `m:record`. The first is the short one.
    pub fn keys(self) -> &'static [&'static str] {
        match self {
            DefKind::Function => &["fn", "function"],
            DefKind::Method => &["m", "method"],
            DefKind::Class => &["c", "class"],
            DefKind::Interface => &["i", "interface"],
            DefKind::Type => &["t", "type"],
            DefKind::Module => &["mod"],
            DefKind::Constant => &["k", "const"],
            DefKind::Macro => &["macro"],
            DefKind::Property => &["p", "prop"],
            DefKind::Heading => &["h"],
            DefKind::Enum => &["e", "enum"],
            DefKind::Record => &["r", "record"],
            DefKind::Constructor => &["new", "ctor"],
            DefKind::Field => &["f", "field"],
            DefKind::Variable => &["v", "var"],
            DefKind::Entry => &["main"],
            DefKind::Code => &["code"],
            DefKind::Table => &["table"],
            DefKind::Other => &[],
        }
    }

    /// The group this kind is listed under when the outline groups by kind.
    pub fn group(self) -> Group {
        match self {
            DefKind::Class
            | DefKind::Interface
            | DefKind::Type
            | DefKind::Module
            | DefKind::Enum
            | DefKind::Record => Group::Types,
            DefKind::Constant => Group::Constants,
            DefKind::Field | DefKind::Variable => Group::Fields,
            DefKind::Property => Group::Properties,
            DefKind::Constructor => Group::Constructors,
            DefKind::Function | DefKind::Method | DefKind::Macro => Group::Functions,
            DefKind::Entry => Group::Entry,
            DefKind::Heading | DefKind::Code | DefKind::Table | DefKind::Other => Group::Other,
        }
    }
}

/// A group of kinds, in the order the outline lists them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Group {
    Types,
    Constants,
    Fields,
    Properties,
    Constructors,
    Functions,
    Entry,
    Other,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Group::Types => "Types",
            Group::Constants => "Constants",
            Group::Fields => "Fields",
            Group::Properties => "Properties",
            Group::Constructors => "Constructors",
            Group::Functions => "Methods",
            Group::Entry => "Entry point",
            Group::Other => "Other",
        }
    }
}

/// One definition, named and placed. Lines are one-based, because that is what a locus carries
/// and what the editor's gutter shows.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Def {
    pub name: String,
    pub kind: DefKind,
    /// The line of the name.
    pub line: u32,
    /// The first line of the whole definition. Not always `line`: C's `typedef struct Foo { … }
    /// Foo_t;` names its type on the last line.
    pub start_line: u32,
    /// The last line of the whole definition.
    pub end_line: u32,
    /// The index, in the same list, of the innermost definition that strictly contains this one.
    pub parent: Option<usize>,
    /// The number of definitions above this one in the chain of parents.
    pub depth: u32,
    /// What [`outline`] read about the definition. Empty from [`extract`].
    pub facts: Facts,
}

/// An identifier in the text, as a byte range.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Token {
    pub name: String,
    pub start: usize,
    pub end: usize,
}

/// TypeScript's own tags query names only what TypeScript adds — signatures, interfaces, abstract
/// classes, modules — and leaves plain functions and classes to JavaScript's, which is the
/// convention every consumer of these queries follows. Joined once and kept, because a query source
/// is looked up on every parse.
fn typescript_tags() -> &'static str {
    static JOINED: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    JOINED.get_or_init(|| {
        format!(
            "{}\n{}",
            tree_sitter_javascript::TAGS_QUERY,
            tree_sitter_typescript::TAGS_QUERY
        )
    })
}

/// The grammar and the query that names definitions in it, for a file extension.
///
/// Public for the one question "does this extension have a grammar at all", which the panel asks
/// to choose between its two empty-page notes.
pub fn grammar(ext: &str) -> Option<(Language, &'static str)> {
    language_of(ext).map(|(_, language, tags)| (language, tags))
}

/// [`grammar`], with the one extension that stands for each grammar. That extension keys the
/// query cache, so `ts` and `tsx` — one query source, two grammars — compile apart.
fn language_of(ext: &str) -> Option<(&'static str, Language, &'static str)> {
    let (id, language, query) = match ext {
        "rs" => (
            "rs",
            tree_sitter_rust::LANGUAGE,
            tree_sitter_rust::TAGS_QUERY,
        ),
        "py" | "pyi" => (
            "py",
            tree_sitter_python::LANGUAGE,
            tree_sitter_python::TAGS_QUERY,
        ),
        "js" | "jsx" | "mjs" | "cjs" => (
            "js",
            tree_sitter_javascript::LANGUAGE,
            tree_sitter_javascript::TAGS_QUERY,
        ),
        "ts" | "mts" | "cts" => (
            "ts",
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
            typescript_tags(),
        ),
        "tsx" => (
            "tsx",
            tree_sitter_typescript::LANGUAGE_TSX,
            typescript_tags(),
        ),
        "go" => ("go", tree_sitter_go::LANGUAGE, tree_sitter_go::TAGS_QUERY),
        "java" => (
            "java",
            tree_sitter_java::LANGUAGE,
            tree_sitter_java::TAGS_QUERY,
        ),
        "c" | "h" => ("c", tree_sitter_c::LANGUAGE, tree_sitter_c::TAGS_QUERY),
        "cs" => (
            "cs",
            tree_sitter_c_sharp::LANGUAGE,
            tree_sitter_c_sharp::TAGS_QUERY,
        ),
        "swift" => (
            "swift",
            tree_sitter_swift::LANGUAGE,
            tree_sitter_swift::TAGS_QUERY,
        ),
        "md" | "markdown" => ("md", tree_sitter_md::LANGUAGE, MARKDOWN_TAGS),
        "sh" | "bash" => ("sh", tree_sitter_bash::LANGUAGE, BASH_TAGS),
        "php" | "phtml" => (
            "php",
            tree_sitter_php::LANGUAGE_PHP,
            tree_sitter_php::TAGS_QUERY,
        ),
        _ => return None,
    };
    Some((id, Language::new(language), query))
}

/// A query, compiled once for the life of the process. Compiling one costs more than the parse of
/// a typical file, and every call here needs one or two.
///
/// `id` is the grammar's id from [`language_of`], and `locals` tells the two queries of one grammar
/// apart. The outline's query has an id of its own. A query that does not compile is remembered as
/// `None` too. Each compiled query is leaked: there are at most three for each grammar, and they
/// live as long as the process does.
fn compiled(
    id: &'static str,
    locals: bool,
    language: &Language,
    source: &str,
) -> Option<&'static Query> {
    type Cache = Mutex<HashMap<(&'static str, bool), Option<&'static Query>>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let mut cache = CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *cache.entry((id, locals)).or_insert_with(|| {
        Query::new(language, source)
            .ok()
            .map(|query| &*Box::leak(Box::new(query)))
    })
}

/// The scope query for an extension: `@local.scope`, `@local.definition*` and `@local.reference`.
///
/// `None` for a grammar without one. Its symbols resolve through the same-file fallback only.
fn locals(ext: &str) -> Option<&'static str> {
    // TypeScript's own locals query adds only its parameter forms to JavaScript's.
    static TYPESCRIPT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    Some(match ext {
        "rs" => RUST_LOCALS,
        "py" | "pyi" => PYTHON_LOCALS,
        "js" | "jsx" | "mjs" | "cjs" => tree_sitter_javascript::LOCALS_QUERY,
        "ts" | "mts" | "cts" | "tsx" => TYPESCRIPT.get_or_init(|| {
            format!(
                "{}\n{}",
                tree_sitter_javascript::LOCALS_QUERY,
                tree_sitter_typescript::LOCALS_QUERY
            )
        }),
        "go" => GO_LOCALS,
        "java" => JAVA_LOCALS,
        "cs" => C_SHARP_LOCALS,
        "sh" | "bash" => BASH_LOCALS,
        "php" | "phtml" => PHP_LOCALS,
        _ => return None,
    })
}

/// A path's extension, lowercased. Empty for a file without one, which no grammar answers to.
pub fn extension(path: &str) -> String {
    std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// A definition before nesting: the public fields plus the byte range of its whole node.
struct Raw {
    def: Def,
    start: usize,
    end: usize,
    /// The byte range of the name.
    name: Range<usize>,
    /// The zero-based byte column of the name on its line.
    col: u32,
    /// The type a method belongs to when the tree states it outside the definition's parents:
    /// Rust's `impl Foo { … }`, Go's `func (f *Foo) …`. See [`project::owner_of`].
    owner: Option<String>,
}

/// Parses a buffer with a grammar. `None` when the grammar does not load or the parse gives up.
fn parse(language: &Language, text: &str) -> Option<Tree> {
    let mut parser = Parser::new();
    parser.set_language(language).ok()?;
    // ponytail: second parse of the same buffer — gpui-component owns a tree we cannot reach;
    // delete this the day InputHighlighter grows a tree accessor.
    parser.parse(text, None)
}

/// The tags query's definitions in one tree, in match order, before nesting.
///
/// With `only`, just the definitions with that name. `cap` stops the walk after that many matches,
/// in match order; `None` takes them all. The same-file fallback looks for one name with no cap:
/// a definition past the outline's cap is still a definition.
fn tagged(
    query: &Query,
    root: Node,
    text: &str,
    only: Option<&str>,
    cap: Option<usize>,
) -> Vec<Raw> {
    let names = query.capture_names();
    let bytes = text.as_bytes();
    let mut raws: Vec<Raw> = Vec::new();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, root, bytes);
    while let Some(m) = matches.next() {
        if cap.is_some_and(|cap| raws.len() >= cap) {
            break;
        }
        // A tags pattern captures the whole definition and, inside it, the identifier. Both have to
        // be present: a `@definition.*` with no `@name` beside it has nothing to put in a row.
        let Some(definition) = m
            .captures()
            .iter()
            .find(|c| names[c.index as usize].starts_with("definition."))
        else {
            continue;
        };
        let kind = DefKind::of(names[definition.index as usize]);
        let Some(name) = m
            .captures()
            .iter()
            .find(|c| names[c.index as usize] == "name")
        else {
            continue;
        };
        let Ok(label) = name.node.utf8_text(bytes) else {
            continue;
        };
        // A setext heading's text can run over several lines. A row has one.
        let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
        if label.is_empty() || only.is_some_and(|only| only != label) {
            continue;
        }
        let node = definition.node;
        let first = node.start_position().row;
        let mut last = node.end_position().row;
        // A node that swallows its trailing newline ends in column 0 of the next row.
        if node.end_position().column == 0 && last > first {
            last -= 1;
        }
        raws.push(Raw {
            def: Def {
                name: label,
                kind,
                line: name.node.start_position().row as u32 + 1,
                start_line: first as u32 + 1,
                end_line: last as u32 + 1,
                parent: None,
                depth: 0,
                facts: Facts::default(),
            },
            start: node.start_byte(),
            end: node.end_byte(),
            name: name.node.byte_range(),
            col: name.node.start_position().column as u32,
            owner: project::owner_of(node, bytes),
        });
    }
    raws
}

/// The definitions in one buffer, in the order they appear.
///
/// Empty for an extension with no grammar, for a buffer too big to be worth parsing, and for a
/// buffer that simply has none — all three are the same answer to a panel, which draws its empty
/// page either way.
pub fn extract(text: &str, ext: &str) -> Vec<Def> {
    nested(text, ext).into_iter().map(|raw| raw.def).collect()
}

/// [`extract`] before the byte ranges are dropped: sorted, without duplicates, nested.
fn nested(text: &str, ext: &str) -> Vec<Raw> {
    nested_within(text, ext, MAX_BYTES, Some(MAX_DEFS), MAX_DEFS)
}

/// [`nested`] under explicit limits. `max_bytes` refuses a larger buffer. `match_cap` stops the
/// query early, in match order — the outline's cheap bound. `keep` is applied after the sort and
/// the dedup, so it keeps the first definitions in reading order and never counts one twice.
fn nested_within(
    text: &str,
    ext: &str,
    max_bytes: usize,
    match_cap: Option<usize>,
    keep: usize,
) -> Vec<Raw> {
    if text.len() > max_bytes {
        return Vec::new();
    }
    let Some((id, language, source)) = language_of(&ext.to_ascii_lowercase()) else {
        return Vec::new();
    };
    let Some(query) = compiled(id, false, &language, source) else {
        return Vec::new();
    };
    let Some(tree) = parse(&language, text) else {
        return Vec::new();
    };
    let mut raws = tagged(query, tree.root_node(), text, None, match_cap);

    // The query walks the tree, not the file, so matches arrive in pattern order rather than
    // reading order. Outer before inner on a shared start, so a parent always precedes its children.
    // The sort is stable, so the first-listed capture survives the dedup below.
    raws.sort_by_key(|raw| (raw.start, std::cmp::Reverse(raw.end)));
    // Several grammars name the same thing twice — Rust's tags query calls a method in an `impl`
    // both `definition.method` and `definition.function` — and one thing is one row. One thing is
    // one name node. The surviving kind is the one the grammar listed first, which is the specific
    // one. Two definitions with one name on one line are two things, and stay two rows.
    let mut seen = HashSet::new();
    raws.retain(|raw| seen.insert(raw.name.clone()));
    raws.truncate(keep);

    // Nesting last, so every `parent` index is into the final list.
    let spans: Vec<_> = raws.iter().map(|raw| (raw.start, raw.end)).collect();
    for (raw, (parent, depth)) in raws.iter_mut().zip(nest(&spans)) {
        raw.def.parent = parent;
        raw.def.depth = depth;
    }
    raws
}

/// The parent and the depth of each byte range: the innermost range before it in the list that
/// strictly contains it. The ranges are sorted by start, the outer one first.
fn nest(spans: &[(usize, usize)]) -> Vec<(Option<usize>, u32)> {
    let mut placed = Vec::with_capacity(spans.len());
    let mut stack: Vec<usize> = Vec::new();
    for (index, &(start, end)) in spans.iter().enumerate() {
        while let Some(&top) = stack.last() {
            let outer = spans[top];
            if outer.0 <= start && end <= outer.1 && outer != (start, end) {
                break;
            }
            stack.pop();
        }
        placed.push((stack.last().copied(), stack.len() as u32));
        stack.push(index);
    }
    placed
}

/// The definition a line falls in: the innermost one whose lines contain it.
///
/// When none contains the line, the last one at or above it — a line between two definitions
/// belongs to the one above it, which is the right answer for a breadcrumb.
pub fn enclosing(defs: &[Def], line: u32) -> Option<&Def> {
    enclosing_index(defs, line).map(|index| &defs[index])
}

/// [`enclosing`], as an index into `defs`. Two definitions can share a line, so a line does not
/// name a row and an index does.
///
/// The list is in byte order, which is not always line order, so every definition is looked at.
/// The deepest one that contains the line is the innermost. Among definitions of one depth, the
/// last wins.
pub fn enclosing_index(defs: &[Def], line: u32) -> Option<usize> {
    let starts = |def: &&Def| def.start_line <= line;
    defs.iter()
        .enumerate()
        .filter(|(_, def)| starts(def) && line <= def.end_line)
        .max_by_key(|(_, def)| (def.depth, def.start_line))
        .or_else(|| {
            defs.iter()
                .enumerate()
                .filter(|(_, def)| starts(def))
                .max_by_key(|(_, def)| def.start_line)
        })
        .map(|(index, _)| index)
}

/// Nodes that name something, across the grammars in `grammar`. Comments and strings are never one.
///
/// Bash calls a function's name, a command's name and a command's argument all `word`. Only the
/// first two name something: `echo qq` does not mention the function `qq`. C# writes the bare
/// parameter of `qq => qq` as an `implicit_parameter`, not an identifier.
fn is_identifier(node: Node) -> bool {
    match node.kind() {
        "word" => node
            .parent()
            .is_some_and(|parent| matches!(parent.kind(), "command_name" | "function_definition")),
        kind => {
            kind.ends_with("identifier")
                || matches!(
                    kind,
                    "name" | "constant" | "variable_name" | "implicit_parameter"
                )
        }
    }
}

/// An identifier that names a member, a field or a keyword argument: `p.width`, `W { width: 0 }`,
/// `this.width`, `$this->width`, `f(width=1)`. These name something in another namespace than the
/// locals, so no local binds them, whatever its name.
///
/// A shorthand field `W { width }` is not one: its identifier is also a reference to the local.
fn is_member(node: Node) -> bool {
    if matches!(
        node.kind(),
        "field_identifier" | "property_identifier" | "private_property_identifier"
    ) {
        return true;
    }
    let Some(parent) = node.parent() else {
        return false;
    };
    let field = |name: &str| {
        parent
            .child_by_field_name(name)
            .is_some_and(|child| child.id() == node.id())
    };
    match parent.kind() {
        // Python.
        "attribute" => field("attribute"),
        "keyword_argument" => field("name"),
        // Java.
        "field_access" => field("field"),
        "method_invocation" => parent.child_by_field_name("object").is_some() && field("name"),
        // C# (and its named argument), PHP.
        "member_access_expression" | "argument" => field("name"),
        "member_call_expression"
        | "nullsafe_member_access_expression"
        | "nullsafe_member_call_expression" => field("name"),
        _ => false,
    }
}

/// The identifier node under a byte offset, or ending exactly at it (a caret just after a name).
fn identifier_at(root: Node, offset: usize) -> Option<Node> {
    let find = |offset: usize| -> Option<Node> {
        let node = root.named_descendant_for_byte_range(offset, offset)?;
        // PHP's `$name` is a `variable_name` around a `name`. The `name` is what its queries capture.
        if node.kind() == "variable_name"
            && let Some(inner) = node.named_child(0)
            && inner.kind() == "name"
        {
            return Some(inner);
        }
        is_identifier(node).then_some(node)
    };
    find(offset).or_else(|| offset.checked_sub(1).and_then(find))
}

/// The identifier under a byte offset, or ending exactly at it (a caret just after a name).
///
/// `None` for an extension with no grammar, for a buffer past [`MAX_BYTES`] and for an offset that
/// touches no identifier.
pub fn symbol_at(text: &str, ext: &str, byte_offset: usize) -> Option<Token> {
    if text.len() > MAX_BYTES || byte_offset > text.len() {
        return None;
    }
    let (language, _) = grammar(&ext.to_ascii_lowercase())?;
    let tree = parse(&language, text)?;
    let node = identifier_at(tree.root_node(), byte_offset)?;
    let name = node.utf8_text(text.as_bytes()).ok()?;
    Some(Token {
        name: name.to_string(),
        start: node.start_byte(),
        end: node.end_byte(),
    })
}

/// What one occurrence of a name does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Definition,
    Reference,
    /// The name as text only: inside a comment or a string, or not an identifier node. Only
    /// [`classify`] answers it.
    Text,
}

/// One occurrence of a name, as a byte range.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Occurrence {
    pub range: Range<usize>,
    pub role: Role,
}

/// A name resolved inside one buffer: where it is defined and every place that means the same thing.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Local {
    pub name: String,
    /// The byte ranges of the definitions, in reading order. More than one when a language rebinds a
    /// name in the same scope (Python's `x = 1` then `x = 2`), or for the fallback.
    pub definitions: Vec<Range<usize>>,
    /// The definitions and the references bound to them, in reading order.
    pub occurrences: Vec<Occurrence>,
}

/// The in-file meaning of the identifier at a byte offset (tier 1 of code navigation).
///
/// The locals query of the language answers first. It finds the definition visible from the
/// offset: the scopes are walked outward and the innermost definition wins, so a shadowing
/// definition hides an outer one. When the query has no binding for the name, the tags query
/// answers: the file's definitions with that exact name, and every identifier with that name as an
/// occurrence. Only identifier nodes count, so a comment or a string never does.
///
/// `None` for an extension with no grammar, for a buffer past [`MAX_BYTES`], for an offset on no
/// identifier, and for a name neither query defines.
pub fn resolve_local(text: &str, ext: &str, offset: usize) -> Option<Local> {
    if text.len() > MAX_BYTES || offset > text.len() {
        return None;
    }
    let (id, language, tags) = language_of(&ext.to_ascii_lowercase())?;
    let tree = parse(&language, text)?;
    let root = tree.root_node();
    let token = identifier_at(root, offset)?;
    let name = token.utf8_text(text.as_bytes()).ok()?;
    locals(id)
        .and_then(|source| compiled(id, true, &language, source))
        .and_then(|query| bind(query, root, text, name, token, id == "py"))
        .or_else(|| same_name(compiled(id, false, &language, tags)?, root, text, name))
        .map(|(definitions, occurrences)| Local {
            name: name.to_string(),
            definitions,
            occurrences,
        })
}

/// What a go-to-definition gesture does with a resolved name.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Jump {
    /// One definition: go there.
    To(Range<usize>),
    /// Several definitions: let the reader choose one.
    Candidates,
    /// The offset is on a definition already: show where the name is used.
    Occurrences,
}

impl Local {
    /// What a go-to-definition gesture at `offset` does. An offset at either end of a definition
    /// counts as on it, the same as [`symbol_at`] reads a caret just after a name.
    pub fn jump(&self, offset: usize) -> Jump {
        let on = |range: &Range<usize>| range.start <= offset && offset <= range.end;
        match self.definitions.as_slice() {
            defs if defs.iter().any(on) => Jump::Occurrences,
            [one] => Jump::To(one.clone()),
            [] => Jump::Occurrences,
            _ => Jump::Candidates,
        }
    }

    /// The occurrence the offset touches, which is the range a gesture underlines.
    pub fn occurrence_at(&self, offset: usize) -> Option<&Occurrence> {
        self.occurrences
            .iter()
            .find(|o| o.range.start <= offset && offset <= o.range.end)
    }

    /// The definitions as occurrences, for a list that draws both the same way.
    pub fn definition_occurrences(&self) -> Vec<Occurrence> {
        self.definitions
            .iter()
            .map(|range| Occurrence {
                range: range.clone(),
                role: Role::Definition,
            })
            .collect()
    }
}

/// One row of a list of occurrences: where it is and the line it is on.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NavLine {
    /// The occurrence, as a byte range of the whole text.
    pub range: Range<usize>,
    pub role: Role,
    /// The kind of the definition, when the tags query names one on that line with that name.
    pub kind: Option<DefKind>,
    /// One-based.
    pub line: u32,
    /// The line, without its indentation and its line ending.
    pub text: String,
    /// The occurrence inside `text`, as a byte range of `text`.
    pub mark: Range<usize>,
}

/// The rows of a list of occurrences, the first `limit` in the order given.
///
/// `defs` is what [`extract`] said about the same text. It is only read for the kind of a
/// definition row, so an empty slice gives rows with no kind.
pub fn nav_lines(
    text: &str,
    name: &str,
    occurrences: &[Occurrence],
    defs: &[Def],
    limit: usize,
) -> Vec<NavLine> {
    occurrences
        .iter()
        .filter(|o| o.range.end <= text.len())
        .take(limit)
        .map(|o| {
            let start = text[..o.range.start].rfind('\n').map_or(0, |i| i + 1);
            let end = text[o.range.start..]
                .find('\n')
                .map_or(text.len(), |i| o.range.start + i);
            let raw = text[start..end].trim_end_matches('\r');
            let indent = raw.len() - raw.trim_start().len();
            let line = text[..start].matches('\n').count() as u32 + 1;
            let from = (o.range.start - start).saturating_sub(indent);
            let to = (o.range.end - start)
                .saturating_sub(indent)
                .min(raw.len() - indent);
            let kind = match o.role {
                Role::Definition => defs
                    .iter()
                    .find(|d| d.line == line && d.name == name)
                    .map(|d| d.kind),
                Role::Reference | Role::Text => None,
            };
            NavLine {
                range: o.range.clone(),
                role: o.role,
                kind,
                line,
                text: raw[indent..].to_string(),
                mark: from.min(to)..to,
            }
        })
        .collect()
}

/// Definition subtypes that name the scope they open, so the name belongs to the scope outside it:
/// a function's name is visible beside the function, not only in its body.
fn names_its_scope(capture: &str) -> bool {
    matches!(
        capture.rsplit('.').next().unwrap_or_default(),
        "function" | "method" | "type" | "class" | "enum" | "interface" | "namespace" | "macro"
    )
}

/// `a` lies inside `b`.
fn within(a: &Range<usize>, b: &Range<usize>) -> bool {
    b.start <= a.start && a.end <= b.end
}

/// Tier 1 proper: the binding of `name` at the identifier `at`, through the locals query.
///
/// `python` turns on Python's one scope rule the query cannot state: the names a class body
/// defines are not visible inside the functions nested in it.
fn bind(
    query: &Query,
    root: Node,
    text: &str,
    name: &str,
    at: Node,
    python: bool,
) -> Option<(Vec<Range<usize>>, Vec<Occurrence>)> {
    // A member is not a local, so no local binds it. The tags fallback can still answer for a
    // method name.
    if is_member(at) {
        return None;
    }
    let at = at.byte_range();
    let captures = query.capture_names();
    let bytes = text.as_bytes();
    // The whole buffer is the outermost scope, whatever the query captures.
    let mut scopes: Vec<Range<usize>> = Vec::new();
    scopes.push(0..text.len());
    // Python only: the class bodies, and the function scopes that do not see into them.
    let mut classes: Vec<Range<usize>> = Vec::new();
    let mut functions: Vec<Range<usize>> = Vec::new();
    // A definition: its name's range, and whether it names the scope that holds it.
    let mut defs: Vec<(Node, bool)> = Vec::new();
    let mut refs: Vec<Range<usize>> = Vec::new();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, root, bytes);
    while let Some(m) = matches.next() {
        for capture in m.captures() {
            let kind = captures[capture.index as usize];
            let node = capture.node;
            if kind == "local.scope" {
                scopes.push(node.byte_range());
                match node.kind() {
                    "class_definition" if python => classes.push(node.byte_range()),
                    "function_definition" if python => functions.push(node.byte_range()),
                    _ => {}
                }
            } else if node.utf8_text(bytes).ok() != Some(name) || is_member(node) {
                continue;
            } else if let Some(rest) = kind.strip_prefix("local.definition") {
                defs.push((node, names_its_scope(rest)));
            } else if kind == "local.reference" {
                refs.push(node.byte_range());
            }
        }
    }
    scopes.sort_by_key(|scope| scope.len());
    scopes.dedup();

    // Each definition with the scope it lives in.
    let mut placed: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    for (node, hoist) in defs {
        let range = node.byte_range();
        let mut holding = scopes.iter().filter(|scope| within(&range, scope));
        let mut scope = holding.next()?;
        // `fn name() { … }` — the function is the innermost scope, and its own name lives outside it.
        if hoist
            && node
                .parent()
                .is_some_and(|parent| parent.byte_range() == *scope)
        {
            scope = holding.next().unwrap_or(scope);
        }
        placed.push((range, scope.clone()));
    }
    placed.sort_by_key(|(range, _)| (range.start, range.end));
    placed.dedup_by(|a, b| a.0 == b.0);

    // A scope sees `range` when it holds it, unless the scope is a Python class body and a function
    // inside that body stands between them.
    let sees = |scope: &Range<usize>, range: &Range<usize>| {
        within(range, scope)
            && !(classes.contains(scope)
                && functions
                    .iter()
                    .any(|f| f != scope && within(f, scope) && within(range, f)))
    };

    // The caret on a definition binds to it. Elsewhere, the definition in the innermost scope that
    // sees the caret wins.
    let bound = match placed.iter().find(|(range, _)| *range == at) {
        Some((_, scope)) => scope.clone(),
        None => placed
            .iter()
            .filter(|(_, scope)| sees(scope, &at))
            .min_by_key(|(_, scope)| scope.len())?
            .1
            .clone(),
    };
    let def_scopes: Vec<Range<usize>> = {
        let mut list: Vec<_> = placed.iter().map(|(_, scope)| scope.clone()).collect();
        list.sort_by_key(|scope| scope.len());
        list.dedup();
        list
    };

    let definitions: Vec<Range<usize>> = placed
        .iter()
        .filter(|(_, scope)| *scope == bound)
        .map(|(range, _)| range.clone())
        .collect();
    let mut occurrences: Vec<Occurrence> = definitions
        .iter()
        .map(|range| Occurrence {
            range: range.clone(),
            role: Role::Definition,
        })
        .collect();
    for range in refs {
        let is_definition = placed.iter().any(|(def, _)| *def == range);
        // A reference binds to the innermost scope, among those that define the name, that sees it.
        let binds = def_scopes.iter().find(|scope| sees(scope, &range));
        if !is_definition && binds == Some(&bound) {
            occurrences.push(Occurrence {
                range,
                role: Role::Reference,
            });
        }
    }
    occurrences.sort_by_key(|o| (o.range.start, o.range.end));
    occurrences.dedup_by(|a, b| a.range == b.range);
    Some((definitions, occurrences))
}

/// The fallback: the file's tags definitions named `name`, and every identifier with that name.
fn same_name(
    tags: &Query,
    root: Node,
    text: &str,
    name: &str,
) -> Option<(Vec<Range<usize>>, Vec<Occurrence>)> {
    let mut definitions: Vec<Range<usize>> = tagged(tags, root, text, Some(name), None)
        .into_iter()
        .map(|raw| raw.name)
        .collect();
    if definitions.is_empty() {
        return None;
    }
    definitions.sort_by_key(|range| (range.start, range.end));
    definitions.dedup();
    let mut occurrences: Vec<Occurrence> = definitions
        .iter()
        .map(|range| Occurrence {
            range: range.clone(),
            role: Role::Definition,
        })
        .collect();
    let bytes = text.as_bytes();
    let mut cursor = root.walk();
    // Depth-first over every node, without recursion.
    'walk: loop {
        let node = cursor.node();
        if is_identifier(node)
            && node.utf8_text(bytes).ok() == Some(name)
            && !definitions.contains(&node.byte_range())
        {
            occurrences.push(Occurrence {
                range: node.byte_range(),
                role: Role::Reference,
            });
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                break 'walk;
            }
        }
    }
    occurrences.sort_by_key(|o| (o.range.start, o.range.end));
    Some((definitions, occurrences))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(defs: &[Def]) -> Vec<(&str, DefKind, u32)> {
        defs.iter()
            .map(|d| (d.name.as_str(), d.kind, d.line))
            .collect()
    }

    #[test]
    fn rust_definitions_are_named_placed_and_kinded() {
        let source = "\
struct Widget {
    size: u32,
}

impl Widget {
    fn new() -> Self {
        Widget { size: 0 }
    }
}

fn main() {}
";
        let defs = extract(source, "rs");
        assert_eq!(
            seen(&defs),
            vec![
                ("Widget", DefKind::Class, 1),
                ("new", DefKind::Method, 6),
                ("main", DefKind::Function, 11),
            ]
        );
    }

    #[test]
    fn markdown_yields_its_headings() {
        let source = "\
# Title

Some prose.

## A section

Underlined
==========
";
        let defs = extract(source, "md");
        assert_eq!(
            seen(&defs),
            vec![
                ("Title", DefKind::Heading, 1),
                ("A section", DefKind::Heading, 5),
                ("Underlined", DefKind::Heading, 7),
            ]
        );
    }

    #[test]
    fn enclosing_falls_back_to_the_definition_above() {
        let defs = extract("fn one() {}\n\nfn two() {}\n", "rs");
        assert_eq!(defs.len(), 2);
        assert_eq!(enclosing(&defs, 1).map(|d| d.name.as_str()), Some("one"));
        assert_eq!(enclosing(&defs, 2).map(|d| d.name.as_str()), Some("one"));
        assert_eq!(enclosing(&defs, 3).map(|d| d.name.as_str()), Some("two"));
        assert_eq!(enclosing(&defs, 99).map(|d| d.name.as_str()), Some("two"));
        // Nothing is above the first definition, so a line before it is in nothing.
        let below = extract("\n\nfn late() {}\n", "rs");
        assert_eq!(enclosing(&below, 1), None);
    }

    #[test]
    fn an_unknown_extension_is_an_empty_outline_not_an_error() {
        assert!(extract("anything at all", "xyz").is_empty());
        assert!(extract("", "").is_empty());
    }

    /// Every grammar is loaded once, because a version skew between two `tree-sitter` crates in
    /// the tree shows up as a runtime `LanguageError` and never at compile time.
    #[test]
    fn every_grammar_loads_and_answers() {
        let cases = [
            ("rs", "fn a() {}\n"),
            ("py", "def a():\n    pass\n"),
            ("js", "function a() {}\n"),
            ("ts", "function a(): void {}\n"),
            ("tsx", "function a() { return <p/>; }\n"),
            ("go", "package p\nfunc a() {}\n"),
            ("java", "class A { void a() {} }\n"),
            ("c", "void a(void) {}\n"),
            ("cs", "class A { void a() {} }\n"),
            ("swift", "func a() {}\n"),
            ("md", "# a\n"),
            ("sh", "a() { :; }\n"),
            ("php", "<?php\nfunction a() {}\n"),
        ];
        for (ext, source) in cases {
            assert!(
                !extract(source, ext).is_empty(),
                "{ext} produced no definitions"
            );
        }
    }

    /// A vendored query names node kinds of one grammar revision. A bump that renames one fails
    /// `Query::new`, and `resolve_local` would quietly fall back for the whole language.
    #[test]
    fn every_locals_query_compiles_against_its_pinned_grammar() {
        for ext in [
            "rs", "py", "js", "ts", "tsx", "go", "java", "cs", "sh", "php",
        ] {
            let (language, tags) = grammar(ext).unwrap();
            let source = locals(ext).unwrap();
            if let Err(error) = Query::new(&language, source) {
                panic!("{ext} locals: {error}");
            }
            if let Err(error) = Query::new(&language, tags) {
                panic!("{ext} tags: {error}");
            }
        }
    }

    /// Resolves the `caret`th appearance of `name` in `source`, and answers each occurrence as the
    /// index of the appearance it is. Appearances in a comment or a string get no index in the answer.
    fn resolve(ext: &str, source: &str, name: &str, caret: usize) -> Option<Vec<(usize, Role)>> {
        let starts: Vec<usize> = source.match_indices(name).map(|(at, _)| at).collect();
        let local = resolve_local(source, ext, starts[caret] + 1)?;
        assert_eq!(local.name, name);
        for range in &local.definitions {
            assert!(local.occurrences.contains(&Occurrence {
                range: range.clone(),
                role: Role::Definition
            }));
        }
        Some(
            local
                .occurrences
                .iter()
                .map(|o| {
                    assert_eq!(&source[o.range.clone()], name);
                    let index = starts.iter().position(|s| *s == o.range.start).unwrap();
                    (index, o.role)
                })
                .collect(),
        )
    }

    use Role::{Definition as D, Reference as R};

    #[test]
    fn rust_parameter_resolves_and_shadowing_hides_the_outer_binding() {
        let source = "\
fn area(width: u32) -> u32 {
    // width is not code
    let s = \"width\";
    width * width
}

fn main() {
    let v = 1;
    {
        let v = 2;
        print(v);
    }
    print(v);
}
";
        let param = Some(vec![(0, D), (3, R), (4, R)]);
        assert_eq!(resolve("rs", source, "width", 3), param);
        // The caret on the definition itself.
        assert_eq!(resolve("rs", source, "width", 0), param);
        // `v` appears inside the names `print` too, so count only what the answer holds.
        let outer = resolve_local(source, "rs", source.rfind("(v)").unwrap() + 1).unwrap();
        let inner = resolve_local(source, "rs", source.find("(v)").unwrap() + 1).unwrap();
        assert_eq!(
            outer.definitions,
            vec![source.find("v = 1").unwrap()..source.find("v = 1").unwrap() + 1]
        );
        assert_eq!(
            inner.definitions,
            vec![source.find("v = 2").unwrap()..source.find("v = 2").unwrap() + 1]
        );
        assert_eq!(outer.occurrences.len(), 2);
        assert_eq!(inner.occurrences.len(), 2);
    }

    #[test]
    fn rust_function_name_lives_beside_the_function() {
        let source = "fn helper() {}\nfn main() { helper(); }\n";
        assert_eq!(
            resolve("rs", source, "helper", 1),
            Some(vec![(0, D), (1, R)])
        );
    }

    #[test]
    fn python_parameter_shadows_the_module_variable() {
        let source = "\
total = 0

def add(total, n):
    # total here is a comment
    return total + n

print(total)
";
        assert_eq!(
            resolve("py", source, "total", 3),
            Some(vec![(1, D), (3, R)])
        );
        assert_eq!(
            resolve("py", source, "total", 4),
            Some(vec![(0, D), (4, R)])
        );
    }

    #[test]
    fn javascript_parameter_resolves() {
        let source =
            "function grow(count) {\n  // count\n  return count + 1;\n}\nconst other = 'count';\n";
        assert_eq!(
            resolve("js", source, "count", 2),
            Some(vec![(0, D), (2, R)])
        );
    }

    #[test]
    fn typescript_parameter_resolves() {
        let source = "function grow(count: number): number {\n  const step = count;\n  return step + count;\n}\n";
        let want = Some(vec![(0, D), (1, R), (2, R)]);
        assert_eq!(resolve("ts", source, "count", 1), want);
        assert_eq!(resolve("tsx", source, "count", 1), want);
    }

    #[test]
    fn go_parameter_resolves() {
        let source = "package p\n\nfunc grow(count int) int {\n\t// count\n\treturn count + 1\n}\n";
        assert_eq!(
            resolve("go", source, "count", 2),
            Some(vec![(0, D), (2, R)])
        );
    }

    #[test]
    fn java_local_resolves_and_a_parameter_in_another_method_does_not_join() {
        let source = "\
class A {
    int one(int count) { return count; }
    int two() {
        int count = 2;
        return count + 1;
    }
}
";
        assert_eq!(
            resolve("java", source, "count", 3),
            Some(vec![(2, D), (3, R)])
        );
        assert_eq!(
            resolve("java", source, "count", 1),
            Some(vec![(0, D), (1, R)])
        );
    }

    #[test]
    fn csharp_parameters_of_two_methods_stay_apart() {
        let source = "\
class A {
    int One(int count) { return count; }
    int Two(int count) { return count * 2; }
}
";
        assert_eq!(
            resolve("cs", source, "count", 3),
            Some(vec![(2, D), (3, R)])
        );
    }

    #[test]
    fn bash_local_resolves() {
        let source = "greet() {\n  local who=\"x\"\n  # who\n  echo \"$who\" $who\n}\n";
        assert_eq!(
            resolve("sh", source, "who", 2),
            Some(vec![(0, D), (2, R), (3, R)])
        );
    }

    #[test]
    fn php_parameter_resolves() {
        let source = "<?php\nfunction grow($count) {\n  // $count\n  return $count + 1;\n}\n";
        assert_eq!(
            resolve("php", source, "count", 2),
            Some(vec![(0, D), (2, R)])
        );
        // The caret on the `$` still means the variable.
        let dollar = source.find("$count").unwrap();
        assert_eq!(resolve_local(source, "php", dollar).unwrap().name, "count");
    }

    #[test]
    fn a_name_the_locals_query_does_not_bind_falls_back_to_the_tags() {
        // JavaScript's locals query does not define function declarations.
        let source = "function helper() {}\n// helper\nhelper();\nconst s = \"helper\";\n";
        assert_eq!(
            resolve("js", source, "helper", 2),
            Some(vec![(0, D), (2, R)])
        );
        // No definition anywhere: nothing.
        assert_eq!(resolve_local("missing();\n", "js", 2), None);
        assert_eq!(resolve_local("missing", "xyz", 2), None);
    }

    #[test]
    fn an_oversized_buffer_is_not_parsed() {
        let huge = "fn a() {}\n".repeat(MAX_BYTES / 10 + 1);
        assert!(huge.len() > MAX_BYTES);
        assert!(extract(&huge, "rs").is_empty());
        assert_eq!(symbol_at(&huge, "rs", 3), None);
    }

    #[test]
    fn a_function_in_a_module_nests() {
        let source = "\
mod outer {
    fn inner() {
        let x = 1;
    }
}

fn top() {}
";
        let defs = extract(source, "rs");
        let shape: Vec<_> = defs
            .iter()
            .map(|d| (d.name.as_str(), d.parent, d.depth, d.line, d.end_line))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("outer", None, 0, 1, 5),
                ("inner", Some(0), 1, 2, 4),
                ("top", None, 0, 7, 7),
            ]
        );
    }

    #[test]
    fn a_python_class_owns_its_methods() {
        let source = "\
class Box:
    def open(self):
        pass

    def close(self):
        pass

def free():
    pass
";
        let defs = extract(source, "py");
        let shape: Vec<_> = defs
            .iter()
            .map(|d| (d.name.as_str(), d.parent, d.depth, d.end_line))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("Box", None, 0, 6),
                ("open", Some(0), 1, 3),
                ("close", Some(0), 1, 6),
                ("free", None, 0, 9),
            ]
        );
    }

    #[test]
    fn a_typescript_class_owns_its_methods() {
        let source = "\
class Box {
  open(): void {
  }
  close(): void {
  }
}
";
        let defs = extract(source, "ts");
        let shape: Vec<_> = defs
            .iter()
            .map(|d| (d.name.as_str(), d.parent, d.depth))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("Box", None, 0),
                ("open", Some(0), 1),
                ("close", Some(0), 1)
            ]
        );
    }

    #[test]
    fn enclosing_is_the_innermost_by_range() {
        let source = "\
mod outer {
    fn inner() {
        let x = 1;
    }

    const AFTER: u32 = 1;
}
";
        let defs = extract(source, "rs");
        let at = |line| enclosing(&defs, line).map(|d| d.name.as_str());
        assert_eq!(at(1), Some("outer"));
        assert_eq!(at(3), Some("inner"));
        // Blank line after `inner` ends: inside `outer`, not `inner`.
        assert_eq!(at(5), Some("outer"));
        assert_eq!(at(7), Some("outer"));
        // Past every range: the old fallback, the last definition above.
        assert!(at(99).is_some());
    }

    #[test]
    fn symbol_at_finds_the_identifier_under_the_offset() {
        let source = "fn alpha() { beta(); }\n";
        let at = source.find("beta").unwrap();
        let token = symbol_at(source, "rs", at + 1).unwrap();
        assert_eq!(
            token,
            Token {
                name: "beta".into(),
                start: at,
                end: at + 4
            }
        );
        // Just after the name still counts: that is where a caret sits.
        assert_eq!(symbol_at(source, "rs", at + 4).unwrap().name, "beta");
        // On the keyword, in nothing.
        assert_eq!(symbol_at(source, "rs", 0), None);
        assert_eq!(symbol_at(source, "xyz", 3), None);
    }

    #[test]
    fn symbol_at_works_in_python() {
        let source = "def run(x):\n    return helper(x)\n";
        let at = source.find("helper").unwrap();
        let token = symbol_at(source, "py", at + 2).unwrap();
        assert_eq!(
            (token.name.as_str(), token.start, token.end),
            ("helper", at, at + 6)
        );
    }

    fn def(name: &str, line: u32, parent: Option<usize>, depth: u32) -> Def {
        Def {
            name: name.into(),
            kind: DefKind::Function,
            line,
            start_line: line,
            end_line: line,
            parent,
            depth,
            facts: Facts::default(),
        }
    }

    fn tree() -> Vec<Def> {
        vec![
            def("Zed", 1, None, 0),
            def("run", 2, Some(0), 1),
            def("Alpha", 5, Some(0), 1),
            def("beta", 9, None, 0),
        ]
    }

    /// The names of the rows, all of which stand for a definition.
    fn names(defs: &[Def], rows: &[TreeRow]) -> Vec<String> {
        rows.iter()
            .map(|r| match r.item {
                Item::Def(index) => defs[index].name.clone(),
                ref other => panic!("not a definition: {other:?}"),
            })
            .collect()
    }

    /// The rows for a filter and an order, with no groups and no hidden kinds.
    fn rows_of(
        defs: &[Def],
        filter: &str,
        by_name: bool,
        folded: impl Fn(&(String, u32)) -> bool,
    ) -> Vec<TreeRow> {
        let options = TreeOptions {
            filter,
            by_name,
            by_kind: false,
            hidden: &HashSet::new(),
        };
        tree_rows(defs, &options, folded)
    }

    #[test]
    fn tree_rows_keep_source_order_and_report_children() {
        let defs = tree();
        let rows = rows_of(&defs, "", false, |_| false);
        assert_eq!(names(&defs, &rows), ["Zed", "run", "Alpha", "beta"]);
        assert!(rows[0].has_children && !rows[1].has_children);
    }

    #[test]
    fn tree_rows_hide_the_children_of_a_folded_node() {
        let defs = tree();
        let rows = rows_of(&defs, "", false, |key| *key == ("Zed".to_string(), 1));
        assert_eq!(names(&defs, &rows), ["Zed", "beta"]);
        assert!(rows[0].has_children && !rows[0].open);
    }

    #[test]
    fn tree_rows_sort_siblings_by_name_and_keep_nesting() {
        let defs = tree();
        let rows = rows_of(&defs, "", true, |_| false);
        assert_eq!(names(&defs, &rows), ["beta", "Zed", "Alpha", "run"]);
    }

    #[test]
    fn tree_rows_filter_keeps_ancestors_and_ignores_folds() {
        let defs = tree();
        let rows = rows_of(&defs, "ALPH", false, |_| true);
        assert_eq!(names(&defs, &rows), ["Zed", "Alpha"]);
        assert!(rows_of(&defs, "nothing", false, |_| false).is_empty());
    }

    #[test]
    fn jump_goes_to_one_definition_and_lists_several() {
        let source = "fn f(v: u32) -> u32 {\n    v + 1\n}\n";
        let use_site = source.rfind('v').unwrap();
        let local = resolve_local(source, "rs", use_site).unwrap();
        let def = source.find("v:").unwrap();
        assert_eq!(local.jump(use_site), Jump::To(def..def + 1));
        assert_eq!(local.jump(def), Jump::Occurrences);
        assert_eq!(
            local.occurrence_at(use_site).unwrap().range,
            use_site..use_site + 1
        );

        let mut several = local.clone();
        several.definitions.push(use_site..use_site + 1);
        assert_eq!(several.jump(0), Jump::Candidates);
    }

    #[test]
    fn nav_lines_number_trim_and_mark_each_occurrence() {
        let source = "fn f(v: u32) -> u32 {\n    v + 1\n}\n";
        let use_site = source.rfind('v').unwrap();
        let local = resolve_local(source, "rs", use_site).unwrap();
        let defs = extract(source, "rs");
        let rows = nav_lines(source, &local.name, &local.occurrences, &defs, 20);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            (
                rows[0].line,
                rows[0].role,
                rows[0].text.as_str(),
                rows[0].mark.clone()
            ),
            (1, Role::Definition, "fn f(v: u32) -> u32 {", 5..6)
        );
        assert_eq!(
            (
                rows[1].line,
                rows[1].role,
                rows[1].text.as_str(),
                rows[1].mark.clone()
            ),
            (2, Role::Reference, "v + 1", 0..1)
        );
        assert_eq!(
            nav_lines(source, "v", &local.occurrences, &defs, 1).len(),
            1
        );

        let named = nav_lines(
            source,
            "f",
            &[Occurrence {
                range: 3..4,
                role: Role::Definition,
            }],
            &defs,
            20,
        );
        assert_eq!(named[0].kind, Some(DefKind::Function));
    }

    #[test]
    fn members_fields_and_keyword_arguments_are_not_locals() {
        // Rust: a field access and a field initialiser are members. A shorthand field is the local.
        let rust = "\
struct P { qq: u32 }
fn f(qq: u32, p: P) -> W {
    let _ = p.qq;
    W { qq: 0 };
    W { qq }
}
";
        let param = Some(vec![(1, D), (4, R)]);
        assert_eq!(resolve("rs", rust, "qq", 1), param);
        assert_eq!(resolve("rs", rust, "qq", 4), param);
        for member in [0, 2, 3] {
            assert_eq!(resolve("rs", rust, "qq", member), None, "rust #{member}");
        }

        let python = "def f(qq, o):\n    g(qq=1)\n    o.qq = 2\n    return o.qq + qq\n";
        assert_eq!(resolve("py", python, "qq", 0), Some(vec![(0, D), (4, R)]));
        for member in [1, 2, 3] {
            assert_eq!(
                resolve("py", python, "qq", member),
                None,
                "python #{member}"
            );
        }

        let dotted = Some(vec![(0, D), (2, R)]);
        for (ext, source) in [
            ("js", "function f(qq, o) {\n  return o.qq + qq;\n}\n"),
            (
                "ts",
                "function f(qq: number, o: T) {\n  return o.qq + qq;\n}\n",
            ),
            (
                "go",
                "package p\nfunc f(qq int, o T) int {\n\treturn o.qq + qq\n}\n",
            ),
            (
                "cs",
                "class A {\n  int M(int qq, A o) { return o.qq + qq; }\n}\n",
            ),
            (
                "php",
                "<?php\nfunction f($qq, $o) {\n  return $o->qq + $qq;\n}\n",
            ),
        ] {
            assert_eq!(resolve(ext, source, "qq", 0), dotted, "{ext} parameter");
            assert_eq!(resolve(ext, source, "qq", 1), None, "{ext} member");
        }

        let java = "class A {\n  int qq;\n  void m(int qq) { this.qq = qq; }\n}\n";
        assert_eq!(resolve("java", java, "qq", 1), Some(vec![(1, D), (3, R)]));
        assert_ne!(resolve("java", java, "qq", 2), Some(vec![(1, D), (3, R)]));
        let php = "<?php\nclass A {\n  function m($qq) { return $this->qq + $qq; }\n}\n";
        assert_eq!(resolve("php", php, "qq", 1), None);
    }

    #[test]
    fn enclosing_reads_ranges_when_a_name_comes_last() {
        // `Foo_t` is named on line 3, after the `Foo` it contains, so the list is not in line order.
        let source =
            "typedef struct Foo {\n  int a;\n} Foo_t;\n\nint main(void) {\n  return 0;\n}\n";
        let defs = extract(source, "c");
        let at = |line| enclosing(&defs, line).map(|d| d.name.as_str());
        assert_eq!(at(1), Some("Foo"));
        assert_eq!(at(2), Some("Foo"));
        assert_eq!(at(3), Some("Foo"));
        assert_eq!(at(4), Some("Foo"));
        assert_eq!(at(6), Some("main"));
        assert_eq!(
            enclosing_index(&defs, 6),
            defs.iter().position(|d| d.name == "main")
        );
    }

    #[test]
    fn two_definitions_with_one_name_on_one_line_stay_two() {
        let defs = extract("fn x() { fn x() {} }\nstruct A; struct B;\n", "rs");
        assert_eq!(
            seen(&defs),
            vec![
                ("x", DefKind::Function, 1),
                ("x", DefKind::Function, 1),
                ("A", DefKind::Class, 2),
                ("B", DefKind::Class, 2),
            ]
        );
        assert_eq!(defs[1].parent, Some(0));
    }

    #[test]
    fn csharp_implicit_lambda_parameter_is_a_definition() {
        let source = "class A {\n  int M(int qq) { Func<int, int> g = qq => qq; return qq; }\n}\n";
        assert_eq!(resolve("cs", source, "qq", 2), Some(vec![(1, D), (2, R)]));
        assert_eq!(resolve("cs", source, "qq", 1), Some(vec![(1, D), (2, R)]));
        assert_eq!(resolve("cs", source, "qq", 3), Some(vec![(0, D), (3, R)]));
    }

    #[test]
    fn python_class_body_is_not_visible_from_its_methods() {
        let source = "x = 1\nclass K:\n    x = 2\n    y = x\n    def m(self):\n        return x\n";
        assert_eq!(resolve("py", source, "x", 3), Some(vec![(0, D), (3, R)]));
        assert_eq!(resolve("py", source, "x", 1), Some(vec![(1, D), (2, R)]));
    }

    #[test]
    fn the_tags_fallback_finds_a_definition_past_the_outline_cap() {
        let mut source = String::new();
        for i in 0..MAX_DEFS + 100 {
            source.push_str(&format!("function g{i}() {{}}\n"));
        }
        let name = format!("g{}", MAX_DEFS + 50);
        source.push_str(&format!("{name}();\n"));
        let call = source.rfind(&name).unwrap();
        let local = resolve_local(&source, "js", call + 1).unwrap();
        let def = source.find(&format!("{name}(")).unwrap();
        assert_eq!(local.definitions, vec![def..def + name.len()]);
    }

    #[test]
    fn bash_command_argument_is_not_an_occurrence() {
        let source = "qq() { :; }\nqq\necho qq\n";
        assert_eq!(resolve("sh", source, "qq", 1), Some(vec![(0, D), (1, R)]));
        assert_eq!(resolve("sh", source, "qq", 2), None);
    }

    #[test]
    fn markdown_headings_nest_by_level() {
        let source = "# A\n\ntext\n\n## B\n\nmore\n\n# C\n\nline one\nline two\n--------\n";
        let defs = extract(source, "md");
        let shape: Vec<_> = defs
            .iter()
            .map(|d| (d.name.as_str(), d.parent, d.line, d.end_line))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("A", None, 1, 8),
                ("B", Some(0), 5, 8),
                ("C", None, 9, 13),
                ("line one line two", Some(2), 11, 13),
            ]
        );
    }

    #[test]
    fn a_compiled_query_is_kept() {
        let (language, tags) = grammar("rs").unwrap();
        let first = compiled("rs", false, &language, tags).unwrap();
        let again = compiled("rs", false, &language, tags).unwrap();
        assert!(std::ptr::eq(first, again));
    }
}
