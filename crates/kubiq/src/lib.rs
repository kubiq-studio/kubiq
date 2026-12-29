// Kubiq: GPUI-based agent harness multiplexer
//
// Module structure:
// - app: AppState and main Render impl
// - ui: UI components and layout
// - state: State management and event handling
// - theme: Color tokens and theme definitions
// - ext: the extension spine — SlotId and the generic Registry<T> (D177, D178)

// One engine per build (D340): two engines in one binary register the same Objective-C classes, and
// the second registration panics before `main`.
#[cfg(all(feature = "gpui-pre", feature = "gpui-fast"))]
compile_error!("features `gpui-pre` and `gpui-fast` are exclusive: name one engine");
#[cfg(not(any(feature = "gpui-pre", feature = "gpui-fast")))]
compile_error!("no engine: name the feature `gpui-pre` or `gpui-fast`");

// GPUI Fast under the name of GPUI (D340). Every path of the crate then reads the engine that the
// `gpui-fast` feature selects.
#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

pub mod app;
pub mod devtools;
pub mod ext;
pub mod state;
pub mod theme;
pub mod ui;
pub mod version;
pub mod web_export;

pub use app::AppState;
pub use theme::Theme;
