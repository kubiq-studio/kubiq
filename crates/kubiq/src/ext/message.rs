//! The extension receiver container (`D265`): what a window does with an inbound
//! [`Message::Ext`](kubiq_proto::messages::Message::Ext), by extension id.
//!
//! The interface half of the envelope whose host half is `kubiq_host::ext`. A receiver keeps
//! whatever it reads in state of its own (a `gpui::Global`, as every contribution does) and asks
//! for a redraw. The base holds only the kitchen sink's demo receiver. A message whose id has no
//! receiver is dropped and logged.
//!
//! The order is resolved **once** and cached for the process, never walked in a draw path.

use std::sync::OnceLock;

use gpui::Context;
use kubiq_proto::ext::ExtMessage;

use super::{Registry, SlotId, Slotted, ids};
use crate::app::AppState;

/// The one group a receiver is registered in.
pub const GROUPS: &[SlotId] = &[ids::EXT_RECEIVER];

/// One extension's receiver. Its id is the extension id the host half answers with.
pub struct ExtReceiverSpec {
    pub id: SlotId,
    /// Take one inbound message. Runs on the window's thread.
    pub receive: fn(&mut AppState, ExtMessage, &mut Context<AppState>),
}

impl Slotted for ExtReceiverSpec {
    fn id(&self) -> SlotId {
        self.id
    }
}

/// Registers a receiver. The one way in.
pub fn register(reg: &mut Registry<ExtReceiverSpec>, spec: ExtReceiverSpec) {
    reg.insert(ids::EXT_RECEIVER, spec);
}

/// The base's own receivers: the kitchen sink's demo receiver only. See
/// `crate::ui::sink::ext_demo`.
pub fn base_registry() -> Registry<ExtReceiverSpec> {
    let mut reg = Registry::new();
    crate::ui::sink::ext_demo::receiver(&mut reg);
    reg
}

static RESOLVED: OnceLock<Vec<&'static ExtReceiverSpec>> = OnceLock::new();

/// Installs the composed registry, before the first window. The base binary installs its empty
/// one.
///
/// # Panics
/// If the order has already been resolved.
pub fn install(reg: Registry<ExtReceiverSpec>) {
    if RESOLVED.set(resolve(reg)).is_err() {
        panic!("ext::message: the receiver container was already resolved before install");
    }
}

fn resolve(reg: Registry<ExtReceiverSpec>) -> Vec<&'static ExtReceiverSpec> {
    let reg: &'static mut Registry<ExtReceiverSpec> = Box::leak(Box::new(reg));
    Registry::resolve(reg, GROUPS)
}

/// The receiver registered under `ext`.
pub fn receiver(ext: &str) -> Option<&'static ExtReceiverSpec> {
    RESOLVED
        .get_or_init(|| resolve(base_registry()))
        .iter()
        .copied()
        .find(|spec| spec.id.0 == ext)
}
