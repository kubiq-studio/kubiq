//! The components a space has over the A2UI catalogue: agents, tasks and work.
//!
//! They are drawn through the extension point of the A2UI renderer, with its tokens and its
//! primitives. A property is whatever a script sent, so each one reads anything and never fails.
//! `limits.rs` counts what each one costs.

mod cards;
mod diff;
mod meter;
mod parts;
mod steps;
mod timeline;

#[cfg(test)]
mod tests;

use std::sync::Once;

use crate::ui::a2ui::registry::{self, Draw};

pub use meter::PARTS;

/// The most items `Steps`, and a `Timeline` with no height of its own, draw. They say how many are
/// left out.
pub const DRAWN: usize = 100;

const COMPONENTS: &[(&str, Draw)] = &[
    ("AgentCard", cards::agent),
    ("Callout", meter::callout),
    ("Diff", diff::draw),
    ("Meter", meter::draw),
    ("Steps", steps::draw),
    ("TaskCard", cards::task),
    ("Timeline", timeline::draw),
];

/// Give the renderer these components. Each window may ask, and the first one does it.
pub fn register() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| registry::register(COMPONENTS));
}
