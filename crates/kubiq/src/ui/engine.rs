//! What GPUI and GPUI Fast spell differently.
//!
//! The crate compiles against either engine (`gpui-fast`, `D340`), and the rest of the interface
//! does not know which. A call that the two spell differently gets one function here, and its
//! callers use that function. One difference stays where it is: a match on `ScrollDelta` needs an
//! arm for the `Pages` that only GPUI Fast has.

use gpui::{Bounds, Pixels, Window};

/// Paint one layer. GPUI Fast records a layer by its bounds, and GPUI takes none.
pub fn paint_layer<R>(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    paint: impl FnOnce(&mut Window) -> R,
) -> R {
    #[cfg(feature = "gpui-fast")]
    return window.paint_layer(bounds, paint);
    #[cfg(not(feature = "gpui-fast"))]
    {
        let _ = bounds;
        window.paint_layer(paint)
    }
}
