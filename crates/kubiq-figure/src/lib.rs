//! Agent figures: one static picture that an agent draws into its conversation.
//!
//! The agent states meaning and this crate computes the picture. A native format becomes a
//! [`kubiq_archify::scene::Scene`], whose colours are tokens. Every other format travels as its
//! source, and the interface draws it.
//!
//! [`model`] is what the wire and the store hold. The rest needs the `draw` feature, which only
//! the host turns on.

pub mod model;

#[cfg(feature = "draw")]
mod chart;
#[cfg(feature = "draw")]
mod checks;
#[cfg(feature = "draw")]
mod draw;
#[cfg(feature = "draw")]
mod graph;
#[cfg(feature = "draw")]
mod graph_scene;
#[cfg(feature = "draw")]
mod json;
#[cfg(feature = "draw")]
pub mod layout;
#[cfg(feature = "draw")]
mod limit;
#[cfg(feature = "draw")]
mod words;

#[cfg(feature = "draw")]
pub use draw::{Options, draw, help, help_with};
pub use kubiq_archify::scene;
pub use model::*;

#[cfg(all(test, feature = "draw"))]
mod tests;
