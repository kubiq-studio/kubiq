//! The host half of the extension envelope (`D265`): the handlers an edition registers for its own
//! [`Message::Ext`] traffic.
//!
//! A host service like [`crate::runbook`]'s providers: the binary hands the [`Registry`] to the
//! coordinator before it starts, and the base registers none. The coordinator hands each inbound
//! [`ExtMessage`] to the handler registered under its `ext` id, with the addresses to answer to.
//! **A handler never blocks the coordinator**: slow work goes to a thread of its own, which keeps
//! the mailboxes it was handed.
//!
//! [`Message::Ext`]: kubiq_proto::messages::Message::Ext

use std::path::PathBuf;

use kubiq_proto::bus::{ClientId, Mailbox};
use kubiq_proto::ext::ExtMessage;

/// Where to answer, and what the host knows that a handler needs.
pub struct Ctx {
    /// The window that sent the message.
    pub client: ClientId,
    /// The window that sent the message, as an address.
    pub asker: Mailbox,
    /// Every window.
    pub everyone: Mailbox,
    /// The folder of the message's project. Empty when the message names no project, or the
    /// catalogue does not know it.
    pub project_path: PathBuf,
    /// The project's saved database connections, read-only, with their sealed passwords and their
    /// tunnels (`crate::db::DbReach`). Host side only: nothing it gives crosses the bus.
    #[cfg(feature = "db")]
    pub db: crate::db::DbReach,
}

/// One edition's handler for the messages of one extension id.
pub trait Handler: Send {
    /// The extension id this handler answers (`studio.pgadmin`).
    fn id(&self) -> &str;
    /// Answer one message. Runs on the coordinator's thread, so it must return at once.
    fn handle(&mut self, ctx: Ctx, message: ExtMessage);
}

/// The handlers this build registered, by extension id. Empty in the base.
#[derive(Default)]
pub struct Registry {
    handlers: Vec<Box<dyn Handler>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register `handler`. A second handler under the same id substitutes the first.
    pub fn register(&mut self, handler: Box<dyn Handler>) {
        self.handlers.retain(|held| held.id() != handler.id());
        self.handlers.push(handler);
    }

    /// The handler registered under `id`.
    pub fn get_mut(&mut self, id: &str) -> Option<&mut (dyn Handler + 'static)> {
        self.handlers
            .iter_mut()
            .find(|held| held.id() == id)
            .map(|held| held.as_mut())
    }

    pub fn len(&self) -> usize {
        self.handlers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.handlers.is_empty()
    }
}
