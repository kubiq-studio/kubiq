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

use kubiq_proto::bus::{ClientId, Mailbox, Voice};
use kubiq_proto::ext::ExtMessage;
use kubiq_proto::ids::PaneId;
use kubiq_proto::messages::Message;

use crate::pty::Program;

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
    /// The Kubiq connections that own a CLI sign-in ([`crate::connectors::own`]).
    #[cfg(feature = "listener")]
    pub connections: crate::connectors::own::OwnSignIns,
    /// Opens a terminal for the asking window.
    pub panes: PaneOpener,
}

/// A terminal a handler asks the host to open: a program, and the handler's own name for it.
pub struct PaneRequest {
    /// Given back in [`Handler::pane_opened`] and [`Handler::pane_ended`].
    pub tag: String,
    pub program: Program,
    pub cwd: Option<PathBuf>,
}

/// A [`PaneRequest`] on its way to the coordinator: the window it is for, and whose it is.
pub(crate) struct PaneAsk {
    pub client: ClientId,
    pub ext: String,
    pub request: PaneRequest,
}

/// Takes the terminals a handler asks for, for the window it answers. The coordinator opens each
/// one on its own thread, so a handler's worker thread may keep this and ask when it is ready.
#[derive(Clone)]
pub struct PaneOpener {
    pub(crate) client: ClientId,
    pub(crate) ext: String,
    pub(crate) asks: flume::Sender<PaneAsk>,
    pub(crate) voice: Voice,
}

impl PaneOpener {
    /// Ask for a terminal. The answer is [`Handler::pane_opened`]. A window that has gone gets
    /// none, and the handler hears nothing.
    pub fn open(&self, request: PaneRequest) {
        let ask = PaneAsk {
            client: self.client,
            ext: self.ext.clone(),
            request,
        };
        if self.asks.send(ask).is_ok() {
            // Wakes the run loop, which drains the asks after every event.
            self.voice.say(Message::ListTools { project_id: None });
        }
    }
}

/// A terminal that was opened, and its size in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenedPane {
    pub pane_id: PaneId,
    pub cols: u16,
    pub rows: u16,
}

/// One edition's handler for the messages of one extension id.
pub trait Handler: Send {
    /// The extension id this handler answers (`studio.pgadmin`).
    fn id(&self) -> &str;
    /// Answer one message. Runs on the coordinator's thread, so it must return at once.
    fn handle(&mut self, ctx: Ctx, message: ExtMessage);
    /// The terminal asked for as `tag` is open, or why it is not. Called before its first output,
    /// so a handler that tells its window here is in time. The message must name the pane
    /// ([`ExtMessage::pane_id`]): the window routes its keystrokes by it.
    fn pane_opened(&mut self, _ctx: Ctx, _tag: &str, _opened: Result<OpenedPane, String>) {}
    /// The terminal `pane` is gone: its program ended and the window closed it, the user closed
    /// it, or the window went. `code` is the exit code of a program that ended by itself.
    fn pane_ended(&mut self, _ctx: Ctx, _tag: &str, _pane: PaneId, _code: Option<i32>) {}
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
