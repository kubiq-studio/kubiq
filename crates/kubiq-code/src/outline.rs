//! What the outline draws for one file: the definitions of [`super::extract`], and more.

use std::cmp::Reverse;
use std::collections::HashSet;

use tree_sitter::{Node, Query, QueryCursor, StreamingIterator};

use super::{Def, DefKind, MAX_BYTES, MAX_DEFS, compiled, language_of, nest, parse};

/// Who can use a definition, where the language states it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Visibility {
    Public,
    Protected,
    /// The package, the module or the crate: Java's default, C#'s `internal`, Rust's `pub(crate)`.
    Package,
    Private,
}

impl Visibility {
    /// The one character drawn before the name, as in a UML class diagram.
    pub fn mark(self) -> &'static str {
        match self {
            Visibility::Public => "+",
            Visibility::Protected => "#",
            Visibility::Package => "~",
            Visibility::Private => "\u{2212}",
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Visibility::Public => "public",
            Visibility::Protected => "protected",
            Visibility::Package => "package",
            Visibility::Private => "private",
        }
    }
}

/// What a definition states about itself, beyond its name and its kind.
///
/// Only [`outline`] fills it. A fact the text does not state is absent, never guessed.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Facts {
    /// The level of a heading. 0 for anything else.
    pub level: u8,
    /// The words of a heading's own text, which ends at the next heading. Fenced code is not text.
    pub words: u32,
    /// The `TODO` and `FIXME` marks in that same text.
    pub todos: u32,
    /// The text between the parentheses, on one line. Java and C# give the types only, except for
    /// the components of a record. `Some("")` for no parameters.
    pub params: Option<String>,
    /// The return type, or the type of a field, a constant or a property.
    pub returns: Option<String>,
    pub visibility: Option<Visibility>,
    pub is_static: bool,
    pub is_abstract: bool,
    pub is_async: bool,
    pub is_synchronized: bool,
    /// The annotations, the decorators or the attributes, each as written, on one line.
    pub annotations: Vec<String>,
    /// Whether the language lets two definitions share a name and differ in their parameters. Two
    /// methods of two Rust `impl` blocks are siblings here and are not overloads.
    pub overloads: bool,
}

/// The queries that name what only the outline lists, by grammar id. Each has a cache id of its
/// own, so it never takes the place of the tags query.
///
/// `None` for Bash, whose tags query already names everything worth a row.
fn outline_query(id: &str) -> Option<(&'static str, &'static str)> {
    const TYPESCRIPT: &str = include_str!("../queries/typescript/outline.scm");
    Some(match id {
        "rs" => ("rs/outline", include_str!("../queries/rust/outline.scm")),
        "py" => ("py/outline", include_str!("../queries/python/outline.scm")),
        "js" => (
            "js/outline",
            include_str!("../queries/javascript/outline.scm"),
        ),
        "ts" => ("ts/outline", TYPESCRIPT),
        "tsx" => ("tsx/outline", TYPESCRIPT),
        "go" => ("go/outline", include_str!("../queries/go/outline.scm")),
        "java" => ("java/outline", include_str!("../queries/java/outline.scm")),
        "c" => ("c/outline", include_str!("../queries/c/outline.scm")),
        "cs" => ("cs/outline", include_str!("../queries/c_sharp/outline.scm")),
        "swift" => (
            "swift/outline",
            include_str!("../queries/swift/outline.scm"),
        ),
        "md" => (
            "md/outline",
            include_str!("../queries/markdown/outline.scm"),
        ),
        "php" => ("php/outline", include_str!("../queries/php/outline.scm")),
        _ => return None,
    })
}

/// The kind a capture of an outline query names. The kinds the tags queries fold together, such as
/// a class and an enum, stay apart here.
fn kind_of(capture: &str) -> DefKind {
    match capture.rsplit('.').next().unwrap_or_default() {
        "enum" => DefKind::Enum,
        "record" => DefKind::Record,
        "constructor" => DefKind::Constructor,
        "field" => DefKind::Field,
        "variable" => DefKind::Variable,
        "entry" => DefKind::Entry,
        "code" => DefKind::Code,
        "table" => DefKind::Table,
        _ => DefKind::of(capture),
    }
}

/// A definition before nesting.
struct Found<'t> {
    /// The node that states the definition: its modifiers, its parameters and its body.
    node: Node<'t>,
    /// The name, or the whole node for a block of a document.
    name: Node<'t>,
    kind: DefKind,
    label: String,
    /// The byte range the definition covers. Wider than `node` for a decorated one.
    start: usize,
    end: usize,
    start_line: u32,
    end_line: u32,
}

/// The rows of the outline for one buffer, in reading order.
///
/// Everything [`super::extract`] answers is here, under the same limits and with the same nesting,
/// except what the tags query names wrongly. On top come the definitions nobody jumps to by name,
/// such as fields and constructors, and the [`Facts`] of each one.
pub fn outline(text: &str, ext: &str) -> Vec<Def> {
    if text.len() > MAX_BYTES {
        return Vec::new();
    }
    let Some((lang, language, tags)) = language_of(&ext.to_ascii_lowercase()) else {
        return Vec::new();
    };
    let Some(tree) = parse(&language, text) else {
        return Vec::new();
    };
    let root = tree.root_node();
    let source = Source {
        lang,
        bytes: text.as_bytes(),
    };
    let mut found: Vec<Found> = Vec::new();
    // The outline's own patterns first. The sort is stable, so they win over the tags query when
    // both name one thing.
    if let Some((id, query)) = outline_query(lang)
        && let Some(query) = compiled(id, false, &language, query)
    {
        source.collect(query, root, kind_of, &mut found);
    }
    if let Some(query) = compiled(lang, false, &language, tags) {
        source.collect(query, root, DefKind::of, &mut found);
    }
    // One thing is one name node, as in `nested_within`. The dedup comes before the sort, because
    // two patterns can give one thing two ranges.
    if lang == "md" {
        // A heading in a section matches twice, and the section is the one to keep.
        found.sort_by_key(|f| (f.start, Reverse(f.end)));
    }
    let mut seen = HashSet::new();
    found.retain(|f| seen.insert(f.name.byte_range()));
    found.sort_by_key(|f| (f.start, Reverse(f.end)));

    let mut facts: Vec<Facts> = match lang {
        "md" => heading_facts(text, &found),
        _ => Vec::new(),
    };
    found.truncate(MAX_DEFS);
    if lang != "md" {
        facts = found.iter().map(|f| source.facts(f)).collect();
    }

    let spans: Vec<_> = found.iter().map(|f| (f.start, f.end)).collect();
    let mut placed = nest(&spans);
    if lang == "md" {
        under_setext_headings(&found, &mut placed);
    }
    found
        .into_iter()
        .zip(facts)
        .zip(placed)
        .map(|((f, facts), (parent, depth))| Def {
            line: f.name.start_position().row as u32 + 1,
            name: f.label,
            kind: f.kind,
            start_line: f.start_line,
            end_line: f.end_line,
            parent,
            depth,
            facts,
        })
        .collect()
}

/// Text on one line, with each run of white space as one space.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn children<'t>(node: Node<'t>) -> impl Iterator<Item = Node<'t>> {
    // Through a cursor: `Node::child` looks from the first child each time, and a table has as many
    // children as it has rows.
    let list: Vec<_> = node.children(&mut node.walk()).collect();
    list.into_iter()
}

/// Whether a node is a function written as a value.
fn is_function_value(node: &Node) -> bool {
    matches!(
        node.kind(),
        "arrow_function" | "function_expression" | "generator_function"
    )
}

/// One parsed buffer.
struct Source<'a> {
    /// The id of the grammar.
    lang: &'static str,
    bytes: &'a [u8],
}

impl Source<'_> {
    fn text(&self, node: Node) -> String {
        one_line(node.utf8_text(self.bytes).unwrap_or_default())
    }

    /// The text from one byte to another, on one line, without the comments directly in `node`.
    fn between(&self, node: Node, start: usize, end: usize) -> String {
        let mut text = String::new();
        let mut at = start;
        for comment in children(node).filter(|child| child.kind().ends_with("comment")) {
            if comment.start_byte() >= at && comment.end_byte() <= end {
                text.push_str(&String::from_utf8_lossy(
                    &self.bytes[at..comment.start_byte()],
                ));
                text.push(' ');
                at = comment.end_byte();
            }
        }
        if at < end {
            text.push_str(&String::from_utf8_lossy(&self.bytes[at..end]));
        }
        // A list with one parameter on each line often ends in a comma.
        one_line(&text).trim_end_matches([',', ' ']).to_string()
    }

    /// Adds the definitions one query names, with the outline's kinds.
    fn collect<'t>(
        &self,
        query: &Query,
        root: Node<'t>,
        kind_of: impl Fn(&str) -> DefKind,
        found: &mut Vec<Found<'t>>,
    ) {
        let names = query.capture_names();
        let mut cursor = QueryCursor::new();
        let mut matches = cursor.matches(query, root, self.bytes);
        while let Some(m) = matches.next() {
            let capture = |wanted: fn(&str) -> bool| {
                m.captures()
                    .iter()
                    .find(|c| wanted(names[c.index as usize]))
                    .map(|c| (c.node, names[c.index as usize]))
            };
            let Some((node, kind)) = capture(|name| name.starts_with("definition.")) else {
                continue;
            };
            let kind = kind_of(kind);
            let name = match capture(|name| name == "name") {
                Some((name, _)) => name,
                None if matches!(kind, DefKind::Code | DefKind::Table) => node,
                None => continue,
            };
            let node = self.whole(node);
            let Some(kind) = self.refine(kind, node, name) else {
                continue;
            };
            let label = match kind {
                DefKind::Entry => "if __name__ == \"__main__\"".to_string(),
                DefKind::Code => self.code_name(node),
                DefKind::Table => self.table_name(node),
                // Swift: the only name the tags query finds in a subscript is its parameter's.
                _ if node.kind() == "subscript_declaration" => "subscript".to_string(),
                _ => self.text(name),
            };
            // `_` is the name of nothing: Rust's `const _`, Go's `var _ I = T{}`.
            if label.is_empty() || label == "_" {
                continue;
            }
            // A decorator belongs to what it decorates.
            let cover = node
                .parent()
                .filter(|parent| parent.kind() == "decorated_definition")
                .unwrap_or(node);
            let (first, last) = (cover.start_position().row, cover.end_position());
            // A node that swallows its trailing newline ends in column 0 of the next row.
            let last = if last.column == 0 && last.row > first {
                last.row - 1
            } else {
                last.row
            };
            found.push(Found {
                node,
                name,
                kind,
                label,
                start: cover.start_byte(),
                end: cover.end_byte(),
                start_line: first as u32 + 1,
                end_line: last as u32 + 1,
            });
        }
    }

    /// The whole of a definition. C's tags query captures a function's declarator only, without its
    /// type and its body.
    fn whole<'t>(&self, node: Node<'t>) -> Node<'t> {
        if self.lang != "c" || node.kind() != "function_declarator" {
            return node;
        }
        let mut at = node;
        while let Some(parent) = at.parent() {
            match parent.kind() {
                "function_definition" | "declaration" => return parent,
                "pointer_declarator" => at = parent,
                _ => break,
            }
        }
        node
    }

    /// The kind the outline gives a definition, from what the node says beyond its capture. `None`
    /// for a node that defines nothing.
    fn refine(&self, kind: DefKind, node: Node, name: Node) -> Option<DefKind> {
        Some(match (self.lang, node.kind()) {
            ("rs", "enum_item") => DefKind::Enum,
            ("rs", "type_item") => DefKind::Type,
            ("c", "enum_specifier") => {
                // `enum Color c` uses the type, and does not define it.
                node.child_by_field_name("body")?;
                DefKind::Enum
            }
            ("go", "type_spec") => match node.child_by_field_name("type").map(|t| t.kind()) {
                Some("struct_type") => DefKind::Class,
                Some("interface_type") => DefKind::Interface,
                _ => kind,
            },
            ("java", "field_declaration") => {
                let (words, _) = self.modifiers(node);
                constant_when(has(&words, "static") && has(&words, "final"))
            }
            ("cs", "field_declaration") => {
                let (words, _) = self.modifiers(node);
                constant_when(
                    has(&words, "const") || (has(&words, "static") && has(&words, "readonly")),
                )
            }
            ("php", "method_declaration") => {
                match self.text(name).eq_ignore_ascii_case("__construct") {
                    true => DefKind::Constructor,
                    false => DefKind::Method,
                }
            }
            ("swift", "class_declaration") => {
                match node
                    .child_by_field_name("declaration_kind")
                    .map(|k| k.kind())
                {
                    Some("enum") => DefKind::Enum,
                    _ => kind,
                }
            }
            ("js" | "ts" | "tsx", "method_definition") => {
                let (words, _) = self.modifiers(node);
                if has(&words, "get") || has(&words, "set") {
                    DefKind::Property
                } else if self.text(name) == "constructor" && !has(&words, "static") {
                    DefKind::Constructor
                } else {
                    DefKind::Method
                }
            }
            // `save = () => { … }` in a class body is a method in all but its syntax.
            ("js" | "ts" | "tsx", "field_definition" | "public_field_definition") => {
                match node.child_by_field_name("value") {
                    Some(value) if is_function_value(&value) => DefKind::Method,
                    _ => DefKind::Field,
                }
            }
            ("py", "assignment") if kind != DefKind::Field => {
                let text = self.text(name);
                match text.chars().any(char::is_uppercase) && !text.chars().any(char::is_lowercase)
                {
                    true => DefKind::Constant,
                    false => DefKind::Variable,
                }
            }
            ("py", "function_definition") => {
                let (_, decorators) = self.modifiers(node);
                if decorators.iter().any(|d| is_property(d)) {
                    DefKind::Property
                } else if in_python_class(node) {
                    DefKind::Method
                } else {
                    DefKind::Function
                }
            }
            ("py", "if_statement") => {
                let test = self.text(name).replace('\'', "\"").replace(' ', "");
                if test != "__name__==\"__main__\"" && test != "\"__main__\"==__name__" {
                    return None;
                }
                DefKind::Entry
            }
            _ => kind,
        })
    }

    /// The words that modify a definition, and its annotations, each as written.
    fn modifiers(&self, node: Node) -> (Vec<String>, Vec<String>) {
        let mut words = Vec::new();
        let mut notes = Vec::new();
        for child in children(node) {
            match child.kind() {
                "modifiers" => {
                    for modifier in children(child) {
                        match modifier.kind() {
                            "marker_annotation" | "annotation" | "attribute" => {
                                notes.push(self.text(modifier));
                            }
                            kind if kind.ends_with("comment") => {}
                            _ => words.push(self.text(modifier)),
                        }
                    }
                }
                "modifier"
                | "visibility_modifier"
                | "accessibility_modifier"
                | "static_modifier"
                | "abstract_modifier"
                | "storage_class_specifier"
                | "async"
                | "static"
                | "abstract"
                | "get"
                | "set" => words.push(self.text(child)),
                "function_modifiers" => {
                    words.extend(self.text(child).split(' ').map(str::to_string));
                }
                "decorator" => notes.push(self.text(child)),
                // PHP wraps each `#[…]` in a group. C# has one list for each `[…]`.
                "attribute_list" if self.lang == "php" => {
                    notes.extend(children(child).map(|group| self.text(group)));
                }
                "attribute_list" => notes.push(self.text(child)),
                _ => {}
            }
        }
        // An annotation outside the node it is for: beside it, or in a node around both.
        let mut before = Vec::new();
        let mut at = node.prev_sibling();
        while let Some(sibling) = at {
            match sibling.kind() {
                "attribute_item" if self.lang == "rs" => before.push(self.text(sibling)),
                "decorator" => before.push(self.text(sibling)),
                // `@Component() export class Page {}`.
                "export" | "default" => {}
                kind if kind.ends_with("comment") => {}
                _ => break,
            }
            at = sibling.prev_sibling();
        }
        before.reverse();
        before.retain(|note| !is_doc_attribute(note));
        // The siblings of an exported class hold its decorators. For a decorated Python function
        // the same walk finds them.
        before.append(&mut notes);
        (words, before)
    }

    /// Everything the outline shows about one definition of a program.
    fn facts(&self, found: &Found) -> Facts {
        let node = found.node;
        // A function bound to a name states its parameters in the value.
        let callable = ["value", "right"]
            .iter()
            .filter_map(|field| node.child_by_field_name(field))
            .find(is_function_value)
            .unwrap_or(node);
        let (mut words, annotations) = self.modifiers(node);
        if callable != node {
            words.extend(self.modifiers(callable).0);
        }
        let decorated = |name: &str| self.lang == "py" && annotations.iter().any(|a| a == name);
        Facts {
            params: self.params(callable),
            returns: self.returns(callable, found.name).filter(|t| !t.is_empty()),
            visibility: self.visibility(node, found.name, &words),
            // Swift's `class func` is a static method that a subclass can override.
            // Rust's `static` is an item, not a modifier.
            is_static: (self.lang != "rs" && has(&words, "static"))
                || (self.lang == "swift" && has(&words, "class"))
                || decorated("@staticmethod"),
            is_abstract: has(&words, "abstract")
                || self.is_unwritten(node)
                || decorated("@abstractmethod")
                || decorated("@abc.abstractmethod"),
            is_async: has(&words, "async") || children(node).any(|c| c.kind() == "async"),
            is_synchronized: has(&words, "synchronized"),
            overloads: matches!(self.lang, "java" | "cs" | "ts" | "tsx" | "swift")
                && matches!(
                    found.kind,
                    DefKind::Method | DefKind::Function | DefKind::Constructor
                ),
            annotations,
            ..Facts::default()
        }
    }

    /// Whether a node is a method that an interface or a trait declares without a body.
    fn is_unwritten(&self, node: Node) -> bool {
        match self.lang {
            "rs" => {
                node.kind() == "function_signature_item" && container(node) == Some("trait_item")
            }
            "java" | "cs" | "php" => {
                node.kind() == "method_declaration"
                    && container(node) == Some("interface_declaration")
                    && node.child_by_field_name("body").is_none()
            }
            _ => false,
        }
    }

    /// The text between the parentheses of a function, a method, a constructor or a record.
    fn params(&self, node: Node) -> Option<String> {
        if self.lang == "swift" {
            return self.swift_params(node);
        }
        let list = match (self.lang, node.kind()) {
            ("c", "function_definition" | "declaration") => {
                c_function(node)?.child_by_field_name("parameters")?
            }
            ("cs", "record_declaration") => {
                children(node).find(|child| child.kind() == "parameter_list")?
            }
            _ => match node.child_by_field_name("parameters") {
                Some(list) => list,
                // JavaScript's `a => a`.
                None => return Some(self.text(node.child_by_field_name("parameter")?)),
            },
        };
        match (self.lang, node.kind()) {
            // The components of a record are its fields, so their names stay.
            ("java", "record_declaration") | ("cs", "record_declaration") => {}
            ("java", _) => return Some(self.java_types(list)),
            ("cs", _) => return Some(self.c_sharp_types(list)),
            _ => {}
        }
        let (start, end) = (list.start_byte(), list.end_byte());
        let text = &self.bytes[start..end];
        if !text.starts_with(b"(") || !text.ends_with(b")") || text.len() < 2 {
            return None;
        }
        Some(self.between(list, start + 1, end - 1))
    }

    fn swift_params(&self, node: Node) -> Option<String> {
        if !matches!(
            node.kind(),
            "function_declaration"
                | "protocol_function_declaration"
                | "init_declaration"
                | "subscript_declaration"
        ) {
            return None;
        }
        let open = children(node).find(|child| child.kind() == "(")?;
        let close = children(node)
            .take_while(|child| child.kind() != "->" && !child.kind().ends_with("body"))
            .filter(|child| child.kind() == ")")
            .last()?;
        (open.end_byte() <= close.start_byte())
            .then(|| self.between(node, open.end_byte(), close.start_byte()))
    }

    /// The types of a Java parameter list, without the names, the annotations and `final`.
    fn java_types(&self, list: Node) -> String {
        let mut types = Vec::new();
        for parameter in children(list) {
            match parameter.kind() {
                "formal_parameter" => {
                    let mut text = parameter
                        .child_by_field_name("type")
                        .map(|t| self.text(t))
                        .unwrap_or_default();
                    if let Some(dimensions) = parameter.child_by_field_name("dimensions") {
                        text.push_str(&self.text(dimensions));
                    }
                    types.push(text);
                }
                "spread_parameter" => {
                    let kind = children(parameter)
                        .filter(|child| child.is_named())
                        .find(|child| {
                            !matches!(child.kind(), "modifiers" | "variable_declarator")
                                && !child.kind().ends_with("comment")
                        });
                    types.extend(kind.map(|kind| format!("{}...", self.text(kind))));
                }
                _ => {}
            }
        }
        types.join(", ")
    }

    /// The types of a C# parameter list, with `ref`, `out`, `in`, `this` and `params`.
    fn c_sharp_types(&self, list: Node) -> String {
        let mut types = Vec::new();
        // The grammar puts a `params` parameter directly in the list, without a node of its own.
        let mut params = false;
        for child in children(list) {
            match child.kind() {
                "parameter" => {
                    let mut parts: Vec<String> = children(child)
                        .filter(|part| part.kind() == "modifier")
                        .map(|part| self.text(part))
                        .collect();
                    parts.extend(child.child_by_field_name("type").map(|t| self.text(t)));
                    types.push(parts.join(" "));
                }
                "params" => params = true,
                kind if params
                    && child.is_named()
                    && kind != "attribute_list"
                    && !kind.ends_with("comment") =>
                {
                    types.push(format!("params {}", self.text(child)));
                    params = false;
                }
                _ => {}
            }
        }
        types.join(", ")
    }

    /// The return type, or the type of a field, a constant or a property.
    fn returns(&self, node: Node, name: Node) -> Option<String> {
        let field = |field: &str| node.child_by_field_name(field);
        let text = |node: Node| self.text(node);
        // TypeScript's annotation holds its own colon.
        let annotation = |node: Node| text(node).trim_start_matches(':').trim_start().to_string();
        match (self.lang, node.kind()) {
            (
                "java",
                kind @ ("method_declaration" | "field_declaration" | "constant_declaration"),
            ) => {
                // `int a[]` puts a part of the type after the name.
                let after = match kind {
                    "method_declaration" => field("dimensions"),
                    _ => name.parent()?.child_by_field_name("dimensions"),
                };
                Some(text(field("type")?) + &after.map(text).unwrap_or_default())
            }
            ("cs", "method_declaration") => field("returns").map(text),
            ("cs", "property_declaration" | "delegate_declaration") => field("type").map(text),
            ("cs", "field_declaration") => {
                let declaration = name.parent()?.parent()?;
                declaration.child_by_field_name("type").map(text)
            }
            ("py", "function_definition") => field("return_type").map(text),
            ("py", "assignment") => field("type").map(text),
            ("rs", "function_item" | "function_signature_item") => field("return_type").map(text),
            ("rs", "const_item" | "static_item" | "field_declaration") => field("type").map(text),
            ("go", "function_declaration" | "method_declaration" | "method_elem") => {
                field("result").map(text)
            }
            ("go", "const_spec" | "var_spec" | "field_declaration") => field("type").map(text),
            ("php", "function_definition" | "method_declaration") => field("return_type").map(text),
            ("php", "property_declaration" | "const_declaration") => field("type").map(text),
            ("ts" | "tsx", _) => field("return_type")
                .or_else(|| field("type").filter(|t| t.kind() == "type_annotation"))
                .map(annotation),
            ("swift", "property_declaration" | "protocol_property_declaration") => name
                .parent()?
                .next_named_sibling()
                .filter(|next| next.kind() == "type_annotation")
                .map(annotation),
            ("swift", _) => children(node)
                .find(|child| child.kind() == "->")?
                .next_named_sibling()
                .map(text),
            ("c", "function_definition" | "declaration" | "field_declaration") => {
                self.c_type(node, name)
            }
            _ => None,
        }
    }

    /// The type C gives a name: the type of the declaration, then the stars and the brackets
    /// around the name. `None` for a type that wraps the name, such as a pointer to a function.
    fn c_type(&self, node: Node, name: Node) -> Option<String> {
        let mut text = Vec::new();
        for child in children(node) {
            if child.kind() == "type_qualifier" {
                text.push(self.text(child));
            }
        }
        let base = node.child_by_field_name("type")?;
        // A struct written in place is a whole definition, not a type to show.
        if base.child_by_field_name("body").is_some() {
            return None;
        }
        text.push(self.text(base));
        let mut suffix = String::new();
        let mut at = name.parent()?;
        // The declarator of a function holds its name, and says nothing about its return type.
        if at.kind() == "function_declarator" && node.kind() != "field_declaration" {
            at = at.parent()?;
        }
        while at != node {
            match at.kind() {
                "pointer_declarator" => suffix.insert(0, '*'),
                "array_declarator" => {
                    let from = at.child_by_field_name("declarator")?.end_byte();
                    suffix.push_str(&self.between(at, from, at.end_byte()));
                }
                _ => return None,
            }
            at = at.parent()?;
        }
        if !suffix.is_empty() {
            text.push(suffix);
        }
        Some(text.join(" "))
    }

    /// Who can use a definition. `None` where the language does not say, and where another
    /// definition decides it.
    fn visibility(&self, node: Node, name: Node, words: &[String]) -> Option<Visibility> {
        use Visibility::{Package, Private, Protected, Public};
        let has = |word: &str| has(words, word);
        let parent = node.parent().map(|parent| parent.kind());
        match self.lang {
            "java" => {
                if has("public") {
                    Some(Public)
                } else if has("protected") {
                    Some(Protected)
                } else if has("private") {
                    Some(Private)
                } else if node.kind() == "enum_constant" {
                    Some(Public)
                } else {
                    match parent? {
                        "interface_body" | "annotation_type_body" => Some(Public),
                        // Nothing but the enum itself calls its constructor.
                        "enum_body_declarations" if node.kind() == "constructor_declaration" => {
                            Some(Private)
                        }
                        "class_body" | "enum_body_declarations" | "program" => Some(Package),
                        // A type local to a method.
                        _ => None,
                    }
                }
            }
            "cs" => {
                let elsewhere = has("partial")
                    || children(node).any(|c| c.kind() == "explicit_interface_specifier")
                    || (node.kind() == "constructor_declaration" && has("static"));
                if has("public") {
                    Some(Public)
                } else if has("protected") {
                    Some(Protected)
                } else if has("internal") {
                    Some(Package)
                } else if has("private") || has("file") {
                    Some(Private)
                } else if elsewhere || node.kind().contains("namespace") {
                    None
                } else if parent == Some("compilation_unit") {
                    Some(Package)
                } else {
                    match container(node)? {
                        "interface_declaration" | "enum_declaration" => Some(Public),
                        "class_declaration" | "struct_declaration" | "record_declaration" => {
                            Some(Private)
                        }
                        "namespace_declaration" => Some(Package),
                        _ => None,
                    }
                }
            }
            "php" => {
                if has("private") {
                    Some(Private)
                } else if has("protected") {
                    Some(Protected)
                } else {
                    matches!(parent?, "declaration_list" | "enum_declaration_list")
                        .then_some(Public)
                }
            }
            "ts" | "tsx" => {
                if has("private") || name.kind() == "private_property_identifier" {
                    Some(Private)
                } else if has("protected") {
                    Some(Protected)
                } else {
                    // Not the members of an object type, `type T = { … }`.
                    matches!(parent?, "class_body" | "interface_body").then_some(Public)
                }
            }
            "swift" => {
                let stated = |words: &[String]| {
                    words.iter().find_map(|word| match word.as_str() {
                        "public" | "open" => Some(Public),
                        "internal" | "package" => Some(Package),
                        "private" | "fileprivate" => Some(Private),
                        _ => None,
                    })
                };
                stated(words).or_else(|| {
                    if node.kind() == "enum_entry" {
                        return None;
                    }
                    let parent = node.parent()?;
                    match parent.kind() {
                        // `private extension A` decides for its members.
                        "class_body" => stated(&self.modifiers(parent.parent()?).0)
                            .filter(|_| {
                                parent
                                    .parent()
                                    .and_then(|p| p.child_by_field_name("declaration_kind"))
                                    .is_some_and(|k| k.kind() == "extension")
                            })
                            .or(Some(Package)),
                        "enum_class_body" | "source_file" => Some(Package),
                        _ => None,
                    }
                })
            }
            "rs" => {
                if let Some(word) = words.iter().find(|w| w.starts_with("pub")) {
                    return Some(match word.replace(' ', "").as_str() {
                        "pub" => Public,
                        "pub(self)" => Private,
                        _ => Package,
                    });
                }
                // A macro has no visibility of its own, and a trait decides for its items.
                let private = node.kind() != "macro_definition"
                    && match parent? {
                        "source_file" | "field_declaration_list" => true,
                        "declaration_list" => match container(node)? {
                            "mod_item" => true,
                            "impl_item" => node
                                .parent()?
                                .parent()?
                                .child_by_field_name("trait")
                                .is_none(),
                            _ => false,
                        },
                        _ => false,
                    };
                private.then_some(Private)
            }
            _ => None,
        }
    }

    /// The name of a fenced code block: the first word of its info string.
    fn code_name(&self, node: Node) -> String {
        children(node)
            .find(|child| child.kind() == "info_string")
            .and_then(|info| self.text(info).split(' ').next().map(str::to_string))
            .filter(|word| !word.is_empty())
            .unwrap_or_else(|| "code".to_string())
    }

    /// The name of a table: its first header cell with text, and the number of its body rows.
    fn table_name(&self, node: Node) -> String {
        let count = children(node)
            .filter(|child| child.kind() == "pipe_table_row")
            .count();
        let cell = children(node)
            .find(|child| child.kind() == "pipe_table_header")
            .and_then(|header| {
                children(header)
                    .filter(|child| child.kind() == "pipe_table_cell")
                    .map(|cell| self.text(cell))
                    .find(|text| !text.is_empty())
            })
            .unwrap_or_else(|| "table".to_string());
        format!("{cell} · {count} row{}", if count == 1 { "" } else { "s" })
    }
}

fn has(words: &[String], word: &str) -> bool {
    words.iter().any(|w| w == word)
}

fn constant_when(constant: bool) -> DefKind {
    if constant {
        DefKind::Constant
    } else {
        DefKind::Field
    }
}

/// The kind of the declaration whose body holds a node directly.
fn container<'a>(node: Node<'a>) -> Option<&'a str> {
    Some(node.parent()?.parent()?.kind())
}

/// C's declarator with the parameters, under the pointers of the return type.
fn c_function(node: Node) -> Option<Node> {
    children(node).find_map(|child| {
        let mut at = child;
        while at.kind() == "pointer_declarator" {
            at = at.child_by_field_name("declarator")?;
        }
        (at.kind() == "function_declarator").then_some(at)
    })
}

/// Rust's `#[doc = "…"]` and `#[doc(hidden)]`, which are documentation.
fn is_doc_attribute(note: &str) -> bool {
    note.strip_prefix("#[")
        .and_then(|rest| rest.trim_start().strip_prefix("doc"))
        .is_some_and(|rest| rest.trim_start().starts_with(['=', '(', ']']))
}

/// Whether a Python decorator makes a function read like a field.
fn is_property(decorator: &str) -> bool {
    let name = decorator.trim_start_matches('@').trim();
    matches!(
        name,
        "property" | "cached_property" | "functools.cached_property" | "abc.abstractproperty"
    ) || [".setter", ".getter", ".deleter"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

/// Whether a Python function is directly in the body of a class.
fn in_python_class(node: Node) -> bool {
    let outer = node
        .parent()
        .filter(|parent| parent.kind() == "decorated_definition")
        .unwrap_or(node);
    container(outer) == Some("class_definition")
}

/// The heading node of a heading definition, which is a whole section or the heading alone.
fn heading_of(node: Node) -> Node {
    match node.kind() {
        "section" => node.child(0).unwrap_or(node),
        _ => node,
    }
}

/// The level of each heading, and what its own text holds. That text ends at the next heading.
///
/// `found` is the whole document in reading order, before any cap.
fn heading_facts(text: &str, found: &[Found]) -> Vec<Facts> {
    let headings: Vec<Node> = found
        .iter()
        .filter(|f| f.kind == DefKind::Heading)
        .map(|f| heading_of(f.node))
        .collect();
    let fences: Vec<_> = found
        .iter()
        .filter(|f| f.kind == DefKind::Code)
        .map(|f| f.node.byte_range())
        .collect();
    let mut index = 0;
    found
        .iter()
        .map(|f| {
            if f.kind != DefKind::Heading {
                return Facts::default();
            }
            let heading = headings[index];
            index += 1;
            let level = children(heading)
                .find_map(|child| {
                    let digit = child.kind().strip_prefix("atx_h");
                    let digit = digit.or_else(|| child.kind().strip_prefix("setext_h"))?;
                    digit.get(..1)?.parse().ok()
                })
                .unwrap_or(0);
            // A setext heading opens no section, so its text runs to the end of the one around it.
            let around = match f.node.kind() {
                "section" => Some(f.node),
                _ => f.node.parent(),
            };
            let mut at = heading.end_byte();
            let end = around
                .map_or(text.len(), |node| node.end_byte())
                .min(headings.get(index).map_or(text.len(), |n| n.start_byte()))
                .max(at);
            let (mut words, mut todos) = (0, 0);
            let mut count = |part: &str| {
                words += part
                    .split_whitespace()
                    .filter(|word| word.chars().any(char::is_alphanumeric))
                    .count() as u32;
                todos += part
                    .split(|c: char| !c.is_alphanumeric() && c != '_')
                    .filter(|word| matches!(*word, "TODO" | "FIXME"))
                    .count() as u32;
            };
            let first = fences.partition_point(|fence| fence.start < at);
            for fence in fences[first..].iter().take_while(|f| f.start < end) {
                count(&text[at..fence.start]);
                at = fence.end.min(end);
            }
            count(&text[at..end]);
            Facts {
                level,
                words,
                todos,
                ..Facts::default()
            }
        })
        .collect()
}

/// Puts a code block or a table under the setext heading above it.
///
/// A setext heading opens no section, so its range does not hold what follows it. Its own place and
/// the place of every other heading stay as they are.
fn under_setext_headings(found: &[Found], placed: &mut [(Option<usize>, u32)]) {
    let mut above: Option<usize> = None;
    for (index, f) in found.iter().enumerate() {
        if f.kind == DefKind::Heading {
            above = (f.node.kind() == "setext_heading").then_some(index);
        } else if let Some(heading) = above
            && placed[index].0 == placed[heading].0
        {
            placed[index] = (Some(heading), placed[heading].1 + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{enclosing_index, extract, grammar};

    /// The shape of the design's `NoticeService.java`.
    const JAVA: &str = "\
@Service
public class NoticeService {
    private static final Logger LOG = LoggerFactory.getLogger(NoticeService.class);

    private final NoticeRepository noticeRepository;
    int retries, limits[];

    public NoticeService(NoticeRepository noticeRepository, final Clock clock) {
        this.noticeRepository = noticeRepository;
    }

    private static Actor system() { return null; }

    @Transactional(readOnly = true)
    public StatusDomain getStatusDomain(
        NoticeId id
    ) { return null; }

    private static AuditRef of(Notice notice) { return null; }
    private static AuditRef of(NoticeId id, String... titles) { return null; }

    private synchronized void writeDispatch(List<Long> ids) {}

    protected abstract void check();

    public enum Channel { EMAIL, PEC; Channel() {} }

    private record AuditRef(long id, String title) {}

    @FunctionalInterface
    public interface DispatchListener {
        int MAX = 1;
        void onDispatched(Notice notice);
        default void onNothing() {}
    }
}
";

    fn find<'a>(defs: &'a [Def], name: &str, kind: DefKind) -> &'a Def {
        defs.iter()
            .find(|d| d.name == name && d.kind == kind)
            .unwrap_or_else(|| panic!("no {kind:?} {name}"))
    }

    fn kinds(defs: &[Def]) -> Vec<(&str, DefKind, u32)> {
        defs.iter()
            .map(|d| (d.name.as_str(), d.kind, d.depth))
            .collect()
    }

    #[test]
    fn every_outline_query_compiles_against_its_pinned_grammar() {
        for ext in [
            "rs", "py", "js", "ts", "tsx", "go", "java", "c", "cs", "swift", "md", "php",
        ] {
            let (language, _) = grammar(ext).unwrap();
            let (_, source) = outline_query(ext).unwrap();
            if let Err(error) = Query::new(&language, source) {
                panic!("{ext} outline: {error}");
            }
        }
    }

    #[test]
    fn a_java_class_lists_all_its_members() {
        use DefKind::*;
        let defs = outline(JAVA, "java");
        assert_eq!(
            kinds(&defs),
            vec![
                ("NoticeService", Class, 0),
                ("LOG", Constant, 1),
                ("noticeRepository", Field, 1),
                ("retries", Field, 1),
                ("limits", Field, 1),
                ("NoticeService", Constructor, 1),
                ("system", Method, 1),
                ("getStatusDomain", Method, 1),
                ("of", Method, 1),
                ("of", Method, 1),
                ("writeDispatch", Method, 1),
                ("check", Method, 1),
                ("Channel", Enum, 1),
                ("EMAIL", Constant, 2),
                ("PEC", Constant, 2),
                ("Channel", Constructor, 2),
                ("AuditRef", Record, 1),
                ("DispatchListener", Interface, 1),
                ("MAX", Constant, 2),
                ("onDispatched", Method, 2),
                ("onNothing", Method, 2),
            ]
        );
    }

    #[test]
    fn java_facts_are_the_ones_the_text_states() {
        use Visibility::*;
        let defs = outline(JAVA, "java");
        let get = |name, kind| &find(&defs, name, kind).facts;

        let service = get("NoticeService", DefKind::Class);
        assert_eq!(service.annotations, ["@Service"]);
        assert_eq!(
            (service.params.as_deref(), service.visibility),
            (None, Some(Public))
        );
        let log = get("LOG", DefKind::Constant);
        assert_eq!(log.returns.as_deref(), Some("Logger"));
        assert!(log.is_static && log.visibility == Some(Private));
        // No modifier is the package.
        assert_eq!(get("retries", DefKind::Field).visibility, Some(Package));
        assert_eq!(
            get("limits", DefKind::Field).returns.as_deref(),
            Some("int[]")
        );

        let new = get("NoticeService", DefKind::Constructor);
        assert_eq!(new.params.as_deref(), Some("NoticeRepository, Clock"));
        assert_eq!(new.returns, None);
        let system = get("system", DefKind::Method);
        assert_eq!(system.params.as_deref(), Some(""));
        assert_eq!(system.returns.as_deref(), Some("Actor"));
        let status = get("getStatusDomain", DefKind::Method);
        assert_eq!(status.params.as_deref(), Some("NoticeId"));
        assert_eq!(status.annotations, ["@Transactional(readOnly = true)"]);
        assert_eq!(
            defs.iter()
                .filter(|d| d.name == "of")
                .nth(1)
                .unwrap()
                .facts
                .params
                .as_deref(),
            Some("NoticeId, String...")
        );
        assert!(get("writeDispatch", DefKind::Method).is_synchronized);
        let check = get("check", DefKind::Method);
        assert!(check.is_abstract && check.visibility == Some(Protected));

        // The members of an interface and the constants of an enum are public without a word.
        assert_eq!(get("EMAIL", DefKind::Constant).visibility, Some(Public));
        assert_eq!(
            get("Channel", DefKind::Constructor).visibility,
            Some(Private)
        );
        assert_eq!(get("MAX", DefKind::Constant).visibility, Some(Public));
        let abstracted = get("onDispatched", DefKind::Method);
        assert!(abstracted.is_abstract && abstracted.visibility == Some(Public));
        assert!(!get("onNothing", DefKind::Method).is_abstract);
        assert_eq!(
            get("AuditRef", DefKind::Record).params.as_deref(),
            Some("long id, String title")
        );
    }

    /// Go to definition reads [`extract`]. A constructor there would be a second candidate for its
    /// class.
    #[test]
    fn extract_does_not_see_what_only_the_outline_lists() {
        use DefKind::*;
        let defs = extract(JAVA, "java");
        assert_eq!(
            kinds(&defs),
            vec![
                ("NoticeService", Class, 0),
                ("system", Method, 1),
                ("getStatusDomain", Method, 1),
                ("of", Method, 1),
                ("of", Method, 1),
                ("writeDispatch", Method, 1),
                ("check", Method, 1),
                ("DispatchListener", Interface, 1),
                ("onDispatched", Method, 2),
                ("onNothing", Method, 2),
            ]
        );
        assert!(defs.iter().all(|d| d.facts == Facts::default()));
        let python = extract("limit = 1\nclass A:\n    b = 2\n", "py");
        assert_eq!(
            kinds(&python),
            vec![("limit", Constant, 0), ("A", Class, 0)]
        );
    }

    /// The shape of the design's `main.py`.
    const PYTHON: &str = "\
logger = logging.getLogger(__name__)
_DEFAULT_WORKERS: int = 4

async def _consume_loop(
    queue: asyncio.Queue[Ticket],
    workers: int,
) -> None:
    def _on_task_done(task): pass

def main() -> None:
    pass

@dataclass(frozen=True)
class PollConfig:
    interval_seconds: float
    workers = _DEFAULT_WORKERS

    @property
    def interval_ms(self) -> int:
        return 1

    @classmethod
    def from_env(cls) -> \"PollConfig\":
        return cls()

if workers == 1:
    pass

if __name__ == '__main__':
    main()
";

    #[test]
    fn a_python_module_lists_its_names_and_its_entry_point() {
        use DefKind::*;
        let defs = outline(PYTHON, "py");
        assert_eq!(
            kinds(&defs),
            vec![
                ("logger", Variable, 0),
                ("_DEFAULT_WORKERS", Constant, 0),
                ("_consume_loop", Function, 0),
                ("_on_task_done", Function, 1),
                ("main", Function, 0),
                ("PollConfig", Class, 0),
                ("interval_seconds", Field, 1),
                ("workers", Field, 1),
                ("interval_ms", Property, 1),
                ("from_env", Method, 1),
                ("if __name__ == \"__main__\"", Entry, 0),
            ]
        );
        let get = |name, kind| &find(&defs, name, kind).facts;
        assert_eq!(
            get("_DEFAULT_WORKERS", Constant).returns.as_deref(),
            Some("int")
        );
        let consume = get("_consume_loop", Function);
        assert!(consume.is_async);
        assert_eq!(
            consume.params.as_deref(),
            Some("queue: asyncio.Queue[Ticket], workers: int")
        );
        assert_eq!(consume.returns.as_deref(), Some("None"));
        assert_eq!(get("main", Function).params.as_deref(), Some(""));
        assert_eq!(
            get("PollConfig", Class).annotations,
            ["@dataclass(frozen=True)"]
        );
        assert_eq!(get("from_env", Method).annotations, ["@classmethod"]);
        assert!(defs.iter().all(|d| d.facts.visibility.is_none()));
    }

    #[test]
    fn a_decorator_is_inside_what_it_decorates() {
        let defs = outline(PYTHON, "py");
        let class = find(&defs, "PollConfig", DefKind::Class);
        assert_eq!((class.start_line, class.line), (13, 14));
        let at = |line| enclosing_index(&defs, line).map(|i| defs[i].name.as_str());
        assert_eq!(at(13), Some("PollConfig"));
        assert_eq!(at(18), Some("interval_ms"));
        assert_eq!(at(20), Some("interval_ms"));
    }

    #[test]
    fn markdown_blocks_sit_under_their_heading() {
        use DefKind::*;
        let source = "\
# Design

Two words, and a TODO here.

```sql title
-- TODO not this one
```

## Model

| Name | Type |
|------|------|
| a    | b    |
| c    | d    |

FIXME

Under
-----

~~~
plain
~~~

## Next
";
        let defs = outline(source, "md");
        assert_eq!(
            kinds(&defs),
            vec![
                ("Design", Heading, 0),
                ("sql", Code, 1),
                ("Model", Heading, 1),
                ("Name · 2 rows", Table, 2),
                ("Under", Heading, 2),
                ("code", Code, 3),
                ("Next", Heading, 1),
            ]
        );
        let counts: Vec<_> = defs
            .iter()
            .filter(|d| d.kind == Heading)
            .map(|d| (d.facts.level, d.facts.words, d.facts.todos))
            .collect();
        assert_eq!(counts, vec![(1, 6, 1), (2, 7, 1), (2, 0, 0), (2, 0, 0)]);
        assert_eq!((defs[1].line, defs[1].end_line), (5, 7));

        // The headings are the ones `extract` answers, in the same places.
        let place = |d: &Def| (d.name.clone(), d.line, d.start_line, d.end_line, d.depth);
        let headings: Vec<_> = defs
            .iter()
            .filter(|d| d.kind == Heading)
            .map(place)
            .collect();
        let before: Vec<_> = extract(source, "md").iter().map(place).collect();
        assert_eq!(headings, before);
    }

    #[test]
    fn rust_kinds_and_facts() {
        use DefKind::*;
        let source = "\
/// Doc.
#[derive(Debug)]
#[doc(hidden)]
pub enum Mode { On, Off }
type Alias = u8;
pub(crate) const LIMIT: usize = 1;
struct Widget {
    pub size: u32,
}
impl Widget {
    pub async fn grow(&mut self, by: u32) -> Result<(), Error> { Ok(()) }
    fn new() -> Self { todo!() }
}
trait Shape { fn area(&self) -> f32; }
";
        let defs = outline(source, "rs");
        assert_eq!(
            kinds(&defs),
            vec![
                ("Mode", Enum, 0),
                ("On", Constant, 1),
                ("Off", Constant, 1),
                ("Alias", Type, 0),
                ("LIMIT", Constant, 0),
                ("Widget", Class, 0),
                ("size", Field, 1),
                ("grow", Method, 0),
                ("new", Method, 0),
                ("Shape", Interface, 0),
                ("area", Method, 1),
            ]
        );
        let get = |name, kind| &find(&defs, name, kind).facts;
        assert_eq!(get("Mode", Enum).annotations, ["#[derive(Debug)]"]);
        assert_eq!(get("LIMIT", Constant).visibility, Some(Visibility::Package));
        assert_eq!(get("LIMIT", Constant).returns.as_deref(), Some("usize"));
        let grow = get("grow", Method);
        assert!(grow.is_async && grow.visibility == Some(Visibility::Public));
        assert_eq!(grow.params.as_deref(), Some("&mut self, by: u32"));
        assert_eq!(grow.returns.as_deref(), Some("Result<(), Error>"));
        assert_eq!(get("new", Method).visibility, Some(Visibility::Private));
        // A trait decides who sees its methods.
        let area = get("area", Method);
        assert!(area.is_abstract && area.visibility.is_none());
    }

    #[test]
    fn typescript_kinds_and_facts() {
        use DefKind::*;
        let source = "\
@Component({ a: 1 })
export abstract class Page {
  private static readonly size: number = 1;
  #secret = 2;
  constructor(readonly a: string) {}
  protected abstract draw(at: Point): void;
  get wide(): boolean { return true; }
  save = async (id: number): Promise<void> => {};
}
enum Mode { On, Off = 2 }
type Id = string;
";
        for ext in ["ts", "tsx"] {
            let defs = outline(source, ext);
            assert_eq!(
                kinds(&defs),
                vec![
                    ("Page", Class, 0),
                    ("size", Field, 1),
                    ("#secret", Field, 1),
                    ("constructor", Constructor, 1),
                    ("draw", Method, 1),
                    ("wide", Property, 1),
                    ("save", Method, 1),
                    ("Mode", Enum, 0),
                    ("On", Constant, 1),
                    ("Off", Constant, 1),
                    ("Id", Type, 0),
                ]
            );
            let get = |name, kind| &find(&defs, name, kind).facts;
            assert_eq!(get("Page", Class).annotations, ["@Component({ a: 1 })"]);
            let size = get("size", Field);
            assert_eq!(size.returns.as_deref(), Some("number"));
            assert!(size.is_static && size.visibility == Some(Visibility::Private));
            assert_eq!(get("#secret", Field).visibility, Some(Visibility::Private));
            let draw = get("draw", Method);
            assert!(draw.is_abstract && draw.visibility == Some(Visibility::Protected));
            let save = get("save", Method);
            assert!(save.is_async);
            assert_eq!(save.params.as_deref(), Some("id: number"));
            assert_eq!(save.returns.as_deref(), Some("Promise<void>"));
        }
    }

    #[test]
    fn csharp_kinds_and_facts() {
        use DefKind::*;
        let source = "\
[Serializable]
class Store {
    const int Max = 1;
    protected List<int> items;
    public Store(ref int a, params string[] rest) {}
    public string Name { get; set; }
    internal async Task<int> Load(int id = 3) { return 1; }
    void IStore.Drop() {}
}
enum Mode { On }
record Point(int X, int Y);
";
        let defs = outline(source, "cs");
        assert_eq!(
            kinds(&defs),
            vec![
                ("Store", Class, 0),
                ("Max", Constant, 1),
                ("items", Field, 1),
                ("Store", Constructor, 1),
                ("Name", Property, 1),
                ("Load", Method, 1),
                ("Drop", Method, 1),
                ("Mode", Enum, 0),
                ("On", Constant, 1),
                ("Point", Record, 0),
            ]
        );
        let get = |name, kind| &find(&defs, name, kind).facts;
        let store = get("Store", Class);
        assert_eq!(store.annotations, ["[Serializable]"]);
        // A type with no modifier is internal, and a member with none is private.
        assert_eq!(store.visibility, Some(Visibility::Package));
        assert_eq!(get("Max", Constant).visibility, Some(Visibility::Private));
        assert_eq!(get("items", Field).returns.as_deref(), Some("List<int>"));
        assert_eq!(
            get("Store", Constructor).params.as_deref(),
            Some("ref int, params string[]")
        );
        let load = get("Load", Method);
        assert!(load.is_async);
        assert_eq!(load.returns.as_deref(), Some("Task<int>"));
        assert_eq!(get("Drop", Method).visibility, None);
        assert_eq!(get("Point", Record).params.as_deref(), Some("int X, int Y"));
    }

    #[test]
    fn go_c_php_and_swift_state_their_signatures() {
        let signature = |source: &str, ext: &str, name: &str, kind: DefKind| {
            let defs = outline(source, ext);
            let facts = find(&defs, name, kind).facts.clone();
            (
                facts.params.unwrap_or_else(|| "-".into()),
                facts.returns.unwrap_or_else(|| "-".into()),
            )
        };
        let is = |params: &str, returns: &str| (params.to_string(), returns.to_string());

        let go = "package p\nconst A = 1\nvar b int\ntype S struct { c *T }\nfunc (s *S) F(a int) (int, error) { return }\n";
        assert_eq!(
            signature(go, "go", "F", DefKind::Method),
            is("a int", "(int, error)")
        );
        assert_eq!(signature(go, "go", "c", DefKind::Field), is("-", "*T"));
        assert_eq!(signature(go, "go", "b", DefKind::Variable), is("-", "int"));
        assert_eq!(signature(go, "go", "S", DefKind::Class), is("-", "-"));

        let c = "const char *name(int a) { return 0; }\nenum E { X };\nvoid use(enum E e);\nstruct S { char b[3]; };\n";
        assert_eq!(
            signature(c, "c", "name", DefKind::Function),
            is("int a", "const char *")
        );
        assert_eq!(signature(c, "c", "b", DefKind::Field), is("-", "char [3]"));
        // The use of an enum is not a second definition of it.
        assert_eq!(outline(c, "c").iter().filter(|d| d.name == "E").count(), 1);

        let php = "<?php\nclass A {\n  private ?int $n;\n  function __construct() {}\n  function m(int $x): ?string {}\n}\n";
        assert_eq!(signature(php, "php", "n", DefKind::Field), is("-", "?int"));
        assert_eq!(
            signature(php, "php", "m", DefKind::Method),
            is("int $x", "?string")
        );
        assert_eq!(
            signature(php, "php", "__construct", DefKind::Constructor),
            is("", "-")
        );

        let swift = "class A {\n  init(a: Int) {}\n  func f(_ b: Int) async -> [Int] { [] }\n}\nenum E { case x }\n";
        assert_eq!(
            signature(swift, "swift", "init", DefKind::Constructor),
            is("a: Int", "-")
        );
        assert_eq!(
            signature(swift, "swift", "f", DefKind::Method),
            is("_ b: Int", "[Int]")
        );
        // The tags query gives a member the lines of its class.
        let defs = outline(swift, "swift");
        let f = find(&defs, "f", DefKind::Method);
        assert_eq!((f.start_line, f.end_line, f.parent), (3, 3, Some(0)));
        assert_eq!(find(&defs, "x", DefKind::Constant).depth, 1);
    }

    #[test]
    fn a_broken_buffer_still_answers() {
        // Cut at every character, as a buffer is while it is typed.
        let cs = "class A { public A(params int[] a) {} int P { get; } }";
        let swift = "class A { init(a: Int = (1)) {} func f() -> Int { 1 } }";
        let c = "static int *f(int a) { } struct S { int (*cb)(int); };";
        for (source, ext) in [
            (JAVA, "java"),
            (PYTHON, "py"),
            (cs, "cs"),
            (swift, "swift"),
            (c, "c"),
            ("# A\n```x\n```\n| a |\n|---|\n", "md"),
        ] {
            for end in (0..=source.len()).filter(|end| source.is_char_boundary(*end)) {
                outline(&source[..end], ext);
            }
        }
        assert!(outline("anything", "xyz").is_empty());
        assert!(outline(&"fn a() {}\n".repeat(MAX_BYTES / 10 + 1), "rs").is_empty());
        assert_eq!(
            outline(&"fn a() {}\n".repeat(MAX_DEFS + 5), "rs").len(),
            MAX_DEFS
        );
    }
}
