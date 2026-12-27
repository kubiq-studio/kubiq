//! How an agent starts for a space: the dialog where the user reads the prompt and sets the harness,
//! the account, the model and the permission mode.
//!
//! This is the place for it. It is not built yet, and the engine refuses a request that needs it, so
//! no script opens this. The dialog ends with [`SpaceView::answer_setup`].

use gpui::{AnyElement, Context, IntoElement, Window};
use kubiq_spaces::proto::SetupAsk;

use crate::ui::kit;
use crate::ui::spaces::view::SpaceView;

/// The body of the dialog. `pick::dialog` puts the frame, the tick, Cancel and Escape around it.
pub fn body(_: &SpaceView, _: &SetupAsk, _: &mut Window, _: &mut Context<SpaceView>) -> AnyElement {
    kit::modal_note("This dialog is not built yet.").into_any_element()
}
