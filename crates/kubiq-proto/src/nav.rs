//! The code navigation contract: what a definition, a symbol and an occurrence look like on the
//! wire.
//!
//! The nav family's message variants live in [`crate::messages`]; this module owns the types that
//! travel inside them. Every path is project-relative and forward-slashed where the host can make
//! it so, the way a search hit's is. Lines are one-based; columns and ranges are byte offsets.

use serde::{Deserialize, Serialize};

/// What the identifier at the gesture is used as, so the host can prefer the matching kinds.
///
/// A preference, not a filter: when no definition of the preferred kinds exists, every definition
/// with the name answers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum KindHint {
    /// A call site. Functions, methods and macros first.
    Call,
    /// A type position. Classes, interfaces and types first.
    Type,
    /// Nothing is known.
    #[default]
    Any,
}

/// What a definition is. The host's own copy of the code engine's kinds, so the contract names no
/// parser crate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SymbolKind {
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
    Other,
}

/// One definition somewhere in a project: where it is, what it is, and what holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NavTarget {
    /// Project-relative.
    pub path: String,
    /// The line of the name, one-based.
    pub line: u32,
    /// The column of the name, a zero-based byte offset into its line.
    pub col: u32,
    pub name: String,
    pub kind: SymbolKind,
    /// The enclosing definition, or the type of an `impl` block or a Go receiver.
    pub container: Option<String>,
}

/// What one occurrence of a name is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NavRole {
    /// The name where a definition declares it.
    Definition,
    /// Any other identifier with the name.
    Reference,
    /// The name inside a comment or a string, or in a file with no grammar.
    Text,
}

/// One occurrence of a name in a project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NavHit {
    /// Project-relative.
    pub path: String,
    /// One-based.
    pub line: u32,
    /// A zero-based byte offset into the line. `line_text[col..col + name.len()]` is the name.
    pub col: u32,
    /// The occurrence as a byte range of the whole file.
    pub range: (u32, u32),
    /// The whole line, without its line ending.
    pub line_text: String,
    pub role: NavRole,
}
