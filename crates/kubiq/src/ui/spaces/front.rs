//! Which dialog of Kubiq is in front of a window.
//!
//! Two spaces can stand side by side, and each can bring a dialog of Kubiq or a card of permissions.
//! Only one of them is drawn at a time. Else a click on the one above could go on into the one under
//! it, which the user did not read.

use std::collections::HashMap;
use std::time::Instant;

use gpui::{App, EntityId, Global, WeakEntity, Window, WindowId};

/// When a dialog was drawn for the first time. The window keeps it for as long as each frame draws the
/// dialog, so it is gone after a frame without it.
pub type Shown = Option<Instant>;

#[derive(Default)]
struct Front(HashMap<WindowId, (EntityId, WeakEntity<Shown>)>);

impl Global for Front {}

/// The dialog in front, and the space that it belongs to.
pub fn holder(window: &Window, cx: &App) -> Option<(EntityId, WeakEntity<Shown>)> {
    let front = cx.try_global::<Front>()?;
    let held = front.0.get(&window.window_handle().window_id())?;
    held.1.upgrade().is_some().then(|| held.clone())
}

/// Is one in front? A native web view would cover it.
pub fn taken(window: &Window, cx: &App) -> bool {
    holder(window, cx).is_some()
}

pub fn take(space: EntityId, shown: WeakEntity<Shown>, window: &Window, cx: &mut App) {
    let front = cx.default_global::<Front>();
    front.0.retain(|_, (_, shown)| shown.upgrade().is_some());
    let window = window.window_handle().window_id();
    front.0.insert(window, (space, shown));
}
