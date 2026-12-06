//! What the project tier of code navigation needs from one file: its symbols with their
//! containers, the supertypes each type names, and what each occurrence of a name is.
//!
//! The host builds its symbol table from [`symbols`] and [`supertypes`], and classifies the hits of
//! a whole-word search with [`classify`]. Every answer is still text and an extension in, and
//! nothing else.

use std::collections::HashSet;
use std::ops::Range;

use tree_sitter::Node;

use super::{
    DefKind, PROJECT_MAX_BYTES, PROJECT_MAX_DEFS, Role, compiled, is_identifier, language_of,
    nested_within, parse, tagged,
};

/// One definition, placed for a jump into another file.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Symbol {
    pub name: String,
    pub kind: DefKind,
    /// The line of the name, one-based.
    pub line: u32,
    /// The column of the name, a zero-based byte offset into its line.
    pub col: u32,
    /// The name of what holds it: the enclosing definition, or the type of an `impl` block or of a
    /// Go method's receiver. `None` at the top level.
    pub container: Option<String>,
}

/// The supertypes one type names, by name: `extends`, `implements`, a base list, Rust's
/// `impl Trait for Foo` and a trait's bounds, Go's embedded types, Python's base classes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Supertypes {
    pub name: String,
    pub supers: Vec<String>,
}

/// The definitions in one buffer, in reading order, each with its container.
///
/// The same definitions [`super::extract`] finds, under the project tier's limits: a buffer up to
/// [`PROJECT_MAX_BYTES`], and at most [`PROJECT_MAX_DEFS`] definitions, counted in reading order
/// after duplicates are removed.
pub fn symbols(text: &str, ext: &str) -> Vec<Symbol> {
    let raws = nested_within(text, ext, PROJECT_MAX_BYTES, None, PROJECT_MAX_DEFS);
    raws.iter()
        .map(|raw| Symbol {
            name: raw.def.name.clone(),
            kind: raw.def.kind,
            line: raw.def.line,
            col: raw.col,
            container: raw
                .owner
                .clone()
                .or_else(|| raw.def.parent.map(|parent| raws[parent].def.name.clone())),
        })
        .collect()
}

/// The type a definition node belongs to when its parents do not say: the type of the nearest
/// enclosing Rust `impl` block, or the receiver type of a Go method.
pub(crate) fn owner_of(node: Node, bytes: &[u8]) -> Option<String> {
    if node.kind() == "method_declaration"
        && let Some(receiver) = node.child_by_field_name("receiver")
    {
        let mut cursor = receiver.walk();
        let parameter = receiver
            .named_children(&mut cursor)
            .find(|child| child.kind() == "parameter_declaration")?;
        return heads(parameter.child_by_field_name("type")?, bytes)
            .into_iter()
            .next();
    }
    let mut at = node.parent();
    while let Some(parent) = at {
        match parent.kind() {
            "impl_item" => {
                return heads(parent.child_by_field_name("type")?, bytes)
                    .into_iter()
                    .next();
            }
            // A function nested in a method belongs to the method, not to the type.
            "function_item" => return None,
            _ => at = parent.parent(),
        }
    }
    None
}

/// Child kinds that hold the supertypes of a type declaration, across the grammars.
const HERITAGE: &[&str] = &[
    // Java.
    "superclass",
    "super_interfaces",
    "extends_interfaces",
    // C#.
    "base_list",
    // JavaScript and TypeScript.
    "class_heritage",
    "extends_type_clause",
    // PHP.
    "base_clause",
    "class_interface_clause",
];

/// The supertypes every type in one buffer names. One entry for each type, in reading order, and
/// only for a type that names at least one.
///
/// Best effort, from the syntax only: a supertype is the last segment of its name, without type
/// arguments. Empty for an extension with no grammar and for a buffer past [`PROJECT_MAX_BYTES`].
///
/// The phase-2 languages only: Rust, Go, Java, C#, JavaScript, TypeScript, PHP and Python. Swift's
/// and C++'s base lists are not read.
pub fn supertypes(text: &str, ext: &str) -> Vec<Supertypes> {
    if text.len() > PROJECT_MAX_BYTES {
        return Vec::new();
    }
    let Some((_, language, _)) = language_of(&ext.to_ascii_lowercase()) else {
        return Vec::new();
    };
    let Some(tree) = parse(&language, text) else {
        return Vec::new();
    };
    let bytes = text.as_bytes();
    let mut found: Vec<Supertypes> = Vec::new();
    let mut add = |name: String, supers: Vec<String>| {
        if supers.is_empty() {
            return;
        }
        let entry = match found.iter_mut().position(|entry| entry.name == name) {
            Some(at) => &mut found[at],
            None => {
                found.push(Supertypes {
                    name,
                    supers: Vec::new(),
                });
                found.last_mut().expect("just pushed")
            }
        };
        for name in supers {
            if !entry.supers.contains(&name) {
                entry.supers.push(name);
            }
        }
    };
    let mut cursor = tree.root_node().walk();
    'walk: loop {
        let node = cursor.node();
        if let Some((name, supers)) = declared(node, bytes) {
            add(name, supers);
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
    found
}

/// The type a node declares and the supertypes it names, when it is a type declaration.
fn declared(node: Node, bytes: &[u8]) -> Option<(String, Vec<String>)> {
    let text = |node: Node| node.utf8_text(bytes).ok().map(str::to_string);
    // Rust: `impl Trait for Foo` makes `Trait` a supertype of `Foo`.
    if node.kind() == "impl_item" {
        let target = heads(node.child_by_field_name("type")?, bytes)
            .into_iter()
            .next()?;
        let supers = heads(node.child_by_field_name("trait")?, bytes);
        return Some((target, supers));
    }
    // Go: a type's embedded fields and embedded interfaces.
    if node.kind() == "type_spec" {
        let name = text(node.child_by_field_name("name")?)?;
        let body = node.child_by_field_name("type")?;
        let mut supers = Vec::new();
        let mut cursor = body.walk();
        let mut stack = vec![body];
        while let Some(at) = stack.pop() {
            match at.kind() {
                "field_declaration" if at.child_by_field_name("name").is_none() => {
                    if let Some(kind) = at.child_by_field_name("type") {
                        supers.extend(heads(kind, bytes));
                    }
                }
                "type_elem" => supers.extend(heads(at, bytes)),
                "struct_type" | "interface_type" | "field_declaration_list" => {
                    // Reversed, so the stack pops them in reading order.
                    let children: Vec<_> = at.named_children(&mut cursor).collect();
                    stack.extend(children.into_iter().rev());
                }
                _ => {}
            }
        }
        return Some((name, supers));
    }
    // JavaScript and TypeScript: `const Dog = class extends Animal {}` names the class through the
    // variable it is bound to. A named class expression is also read on its own, under its name.
    if node.kind() == "variable_declarator"
        && let Some(value) = node.child_by_field_name("value")
        && value.kind() == "class"
    {
        let name = node.child_by_field_name("name")?;
        if !is_identifier(name) {
            return None;
        }
        let mut supers = Vec::new();
        let mut cursor = value.walk();
        for child in value.named_children(&mut cursor) {
            if HERITAGE.contains(&child.kind()) {
                supers.extend(heads(child, bytes));
            }
        }
        return Some((text(name)?, supers));
    }
    let name = node.child_by_field_name("name")?;
    if !is_identifier(name) {
        return None;
    }
    let name = text(name)?;
    let mut supers = Vec::new();
    // Python names its bases in a field, as call arguments.
    if node.kind() == "class_definition"
        && let Some(bases) = node.child_by_field_name("superclasses")
    {
        supers.extend(heads(bases, bytes));
    }
    // Rust's trait bounds sit in a field too.
    if node.kind() == "trait_item"
        && let Some(bounds) = node.child_by_field_name("bounds")
    {
        supers.extend(heads(bounds, bytes));
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if HERITAGE.contains(&child.kind()) {
            supers.extend(heads(child, bytes));
        }
    }
    Some((name, supers))
}

/// The type names a node mentions, outside any type arguments: `Base<T>` is `Base`, `a.b.Base`
/// and `a::Base` are `Base`, and `metaclass=Meta` is nothing.
fn heads(node: Node, bytes: &[u8]) -> Vec<String> {
    let kind = node.kind();
    // A qualified name stands for its last segment. Checked first: several of these kinds end in
    // `identifier` themselves.
    let qualified = matches!(
        kind,
        "scoped_type_identifier"
            | "scoped_identifier"
            | "qualified_name"
            | "qualified_type"
            | "nested_type_identifier"
            | "member_expression"
            | "attribute"
    );
    if !qualified && (kind.ends_with("identifier") || kind == "name") {
        return node
            .utf8_text(bytes)
            .ok()
            .map(|text| vec![text.to_string()])
            .unwrap_or_default();
    }
    // Python's `Generic[T]` and `Base[int]`: the subscripted name, never its arguments.
    if kind == "subscript" {
        return node
            .child_by_field_name("value")
            .map(|value| heads(value, bytes))
            .unwrap_or_default();
    }
    if matches!(
        kind,
        "type_arguments"
            | "type_argument_list"
            | "type_parameters"
            | "keyword_argument"
            | "lifetime"
            | "comment"
    ) {
        return Vec::new();
    }
    let mut cursor = node.walk();
    let mut names: Vec<String> = node
        .named_children(&mut cursor)
        .flat_map(|child| heads(child, bytes))
        .collect();
    if qualified {
        names = names.pop().into_iter().collect();
    }
    names
}

/// What each occurrence of a name in a buffer is, one [`Role`] for each range given.
///
/// A range is a `Definition` when the tags query names a definition at exactly that range, a
/// `Reference` when it is any other identifier node, and `Text` otherwise: inside a comment or a
/// string, or not an identifier at all. An extension with no grammar gives `Text` for every range.
/// A buffer past [`PROJECT_MAX_BYTES`] is not parsed and gives `Reference` for every range: an
/// occurrence that cannot be checked is shown rather than hidden.
///
/// A PHP variable's range may cover its `$` or not; both classify the same.
pub fn classify(text: &str, ext: &str, ranges: &[Range<usize>]) -> Vec<Role> {
    let Some((id, language, tags)) = language_of(&ext.to_ascii_lowercase()) else {
        return vec![Role::Text; ranges.len()];
    };
    if text.len() > PROJECT_MAX_BYTES {
        return vec![Role::Reference; ranges.len()];
    }
    let Some(tree) = parse(&language, text) else {
        return vec![Role::Reference; ranges.len()];
    };
    let root = tree.root_node();
    let names: HashSet<&str> = ranges
        .iter()
        .filter_map(|range| text.get(range.clone()))
        .collect();
    let mut definitions: HashSet<Range<usize>> = HashSet::new();
    if let Some(query) = compiled(id, false, &language, tags) {
        for name in names {
            definitions.extend(
                tagged(query, root, text, Some(name), None)
                    .into_iter()
                    .map(|raw| raw.name),
            );
        }
    }
    ranges
        .iter()
        .map(|range| {
            let Some(mut node) = root.named_descendant_for_byte_range(range.start, range.end)
            else {
                return Role::Text;
            };
            // PHP's `$name` is a `variable_name` around a `name`. Either range is the variable:
            // the interface sends the name without its `$`, and `$name` is accepted too.
            let outer = node.byte_range();
            if node.kind() == "variable_name"
                && let Some(inner) = node.named_child(0)
            {
                node = inner;
            }
            if (node.byte_range() != *range && outer != *range) || !is_identifier(node) {
                Role::Text
            } else if definitions.contains(range) || definitions.contains(&node.byte_range()) {
                Role::Definition
            } else {
                Role::Reference
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn supers(source: &str, ext: &str) -> Vec<(String, Vec<String>)> {
        supertypes(source, ext)
            .into_iter()
            .map(|entry| (entry.name, entry.supers))
            .collect()
    }

    fn pair(name: &str, supers: &[&str]) -> (String, Vec<String>) {
        (
            name.to_string(),
            supers.iter().map(|s| s.to_string()).collect(),
        )
    }

    #[test]
    fn java_names_its_superclass_and_interfaces() {
        let source = "class Dog extends Animal implements Pet, java.io.Serializable {}\n\
                      interface Pet extends Named<String> {}\n";
        assert_eq!(
            supers(source, "java"),
            vec![
                pair("Dog", &["Animal", "Pet", "Serializable"]),
                pair("Pet", &["Named"]),
            ]
        );
    }

    #[test]
    fn c_sharp_names_its_base_list() {
        let source = "class Dog : Animal, IPet<int> {}\n";
        assert_eq!(supers(source, "cs"), vec![pair("Dog", &["Animal", "IPet"])]);
    }

    #[test]
    fn typescript_names_extends_and_implements() {
        let source = "class Dog extends Animal<number> implements Pet, ns.Named {}\n\
                      interface Pet extends Named {}\n";
        assert_eq!(
            supers(source, "ts"),
            vec![
                pair("Dog", &["Animal", "Pet", "Named"]),
                pair("Pet", &["Named"]),
            ]
        );
    }

    #[test]
    fn javascript_names_its_superclass() {
        let source = "class Dog extends zoo.Animal {}\n";
        assert_eq!(supers(source, "js"), vec![pair("Dog", &["Animal"])]);
    }

    #[test]
    fn rust_names_trait_impls_and_bounds() {
        let source = "struct Dog;\n\
                      impl Pet for Dog {}\n\
                      impl<T> std::fmt::Display for Dog {}\n\
                      impl Dog {}\n\
                      trait Pet: Named + Clone {}\n";
        assert_eq!(
            supers(source, "rs"),
            vec![
                pair("Dog", &["Pet", "Display"]),
                pair("Pet", &["Named", "Clone"]),
            ]
        );
    }

    #[test]
    fn go_names_embedded_types() {
        let source = "package zoo\n\n\
                      type Dog struct {\n\tAnimal\n\t*pets.Pet\n\tname string\n}\n\n\
                      type Walker interface {\n\tMover\n\tWalk()\n}\n";
        assert_eq!(
            supers(source, "go"),
            vec![pair("Dog", &["Animal", "Pet"]), pair("Walker", &["Mover"])]
        );
    }

    #[test]
    fn python_names_its_bases_without_keywords() {
        let source = "class Dog(Animal, zoo.Pet, metaclass=Meta):\n    pass\n";
        assert_eq!(supers(source, "py"), vec![pair("Dog", &["Animal", "Pet"])]);
    }

    #[test]
    fn python_subscripted_bases_name_only_the_base() {
        let source = "class Box(Generic[T], typing.Mapping[str, int]):\n    pass\n";
        assert_eq!(
            supers(source, "py"),
            vec![pair("Box", &["Generic", "Mapping"])]
        );
    }

    #[test]
    fn a_class_expression_bound_to_a_variable_names_its_superclass() {
        let source = "const Dog = class extends Animal {};\n";
        assert_eq!(supers(source, "js"), vec![pair("Dog", &["Animal"])]);
        let source = "const Dog = class extends Animal<number> implements Pet {};\n";
        assert_eq!(supers(source, "ts"), vec![pair("Dog", &["Animal", "Pet"])]);
    }

    #[test]
    fn project_symbols_keep_definitions_past_the_outline_cap() {
        let mut source = String::new();
        for i in 0..crate::MAX_DEFS + 100 {
            source.push_str(&format!(
                "struct S{i};\nimpl S{i} {{\n    fn m{i}(&self) {{}}\n}}\n"
            ));
        }
        // Past the outline's byte limit, inside the project's.
        while source.len() <= crate::MAX_BYTES {
            source.push_str("// padding padding padding padding padding padding padding\n");
        }
        let found = symbols(&source, "rs");
        let last = format!("m{}", crate::MAX_DEFS + 99);
        assert!(found.iter().any(|s| s.name == last));
        // A method is one symbol, not a method and a function.
        assert_eq!(found.len(), 2 * (crate::MAX_DEFS + 100));
        assert!(!supertypes("impl Pet for Dog {}\n", "rs").is_empty());
    }

    #[test]
    fn php_names_its_base_and_interfaces() {
        let source = "<?php\nclass Dog extends Animal implements \\Zoo\\Pet, Named {}\n";
        assert_eq!(
            supers(source, "php"),
            vec![pair("Dog", &["Animal", "Pet", "Named"])]
        );
    }

    #[test]
    fn symbols_carry_their_container() {
        let source = "struct Dog;\n\nimpl Dog {\n    fn bark(&self) {}\n}\n\nfn main() {}\n";
        let found: Vec<_> = symbols(source, "rs")
            .into_iter()
            .map(|s| (s.name, s.line, s.col, s.container))
            .collect();
        assert_eq!(
            found,
            vec![
                ("Dog".to_string(), 1, 7, None),
                ("bark".to_string(), 4, 7, Some("Dog".to_string())),
                ("main".to_string(), 7, 3, None),
            ]
        );

        let java = "class Dog {\n  void bark() {}\n}\n";
        let bark = symbols(java, "java")
            .into_iter()
            .find(|s| s.name == "bark")
            .unwrap();
        assert_eq!(bark.container.as_deref(), Some("Dog"));

        let go = "package zoo\n\nfunc (d *Dog) Bark() {}\n";
        let bark = symbols(go, "go")
            .into_iter()
            .find(|s| s.name == "Bark")
            .unwrap();
        assert_eq!(bark.container.as_deref(), Some("Dog"));
    }

    /// The byte ranges of every whole-word `name` in `text`.
    fn words(text: &str, name: &str) -> Vec<Range<usize>> {
        let word = |c: char| c.is_alphanumeric() || c == '_';
        text.match_indices(name)
            .filter(|(at, _)| {
                !text[..*at].chars().next_back().is_some_and(word)
                    && !text[at + name.len()..].chars().next().is_some_and(word)
            })
            .map(|(at, _)| at..at + name.len())
            .collect()
    }

    #[test]
    fn classify_tells_definitions_references_and_text_apart() {
        let source =
            "// bark loudly\nfn bark() {}\nfn main() {\n    bark();\n    let s = \"bark\";\n}\n";
        let ranges = words(source, "bark");
        assert_eq!(
            classify(source, "rs", &ranges),
            vec![Role::Text, Role::Definition, Role::Reference, Role::Text]
        );
    }

    #[test]
    fn classify_reads_members_and_php_variables() {
        let source = "class Dog {\n  bark() {}\n}\nnew Dog().bark();\n";
        assert_eq!(
            classify(source, "ts", &words(source, "bark")),
            vec![Role::Definition, Role::Reference]
        );

        let php = "<?php\n$dog = 1;\necho $dog; # dog\n";
        assert_eq!(
            classify(php, "php", &words(php, "dog")),
            vec![Role::Reference, Role::Reference, Role::Text]
        );
        // The same variables, with the `$` inside the range.
        assert_eq!(
            classify(php, "php", &[6..10, 21..25]),
            vec![Role::Reference, Role::Reference]
        );
    }

    #[test]
    fn classify_without_a_grammar_is_text() {
        let whole = 0..4;
        assert_eq!(
            classify("bark", "txt", std::slice::from_ref(&whole)),
            vec![Role::Text]
        );
    }
}
