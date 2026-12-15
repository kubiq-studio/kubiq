//! The window's half of the extension seams (`D265`): an edition's panels (`ext::panel`) opened
//! and closed, and its `Message::Ext` traffic sent and received (`ext::message`).
//!
//! An edition's code reaches the host only through [`AppState::send_ext`], so its interface half
//! keeps the rule every base family keeps: the window and the host talk through messages alone.

use super::*;
use kubiq_proto::ext::ExtMessage;

impl AppState {
    /// Open the extension panel named `key` in the centre, or bring it forward when it is open.
    /// A key whose spec this build lacks opens nothing. The panel belongs to the project on
    /// screen: it is drawn only while that project is (`PanelKind::is_drawn`).
    pub fn open_ext_panel(&mut self, key: impl Into<String>, cx: &mut Context<Self>) {
        let key = key.into();
        if crate::ext::panel::spec(&key).is_none() {
            tracing::warn!("no extension panel is registered for {key}");
            return;
        }
        if let Some(project) = self.project(cx) {
            self.ext_projects.insert(key.clone(), project);
        }
        let kind = PanelKind::Extension(key);
        if !self.panels.contains_key(&kind) {
            self.pending_panels.push(PanelEdit::Open(kind.clone()));
        }
        self.pending_panels.push(PanelEdit::Reveal(kind));
        cx.notify();
    }

    /// The user closed an extension panel: its spec is told, and the window forgets the panel.
    pub(crate) fn closed_ext_panel(&mut self, kind: &PanelKind, cx: &mut Context<Self>) {
        if let Some(key) = kind.ext_key()
            && let Some(closed) = crate::ext::panel::spec(key).and_then(|spec| spec.closed)
        {
            closed(self, key, cx);
        }
        if let Some(key) = kind.ext_key() {
            self.ext_projects.remove(key);
        }
        self.panels.remove(kind);
        cx.notify();
    }

    /// Send an edition's message to the host that serves its project (the window's active host
    /// when it names none). The host answers with a refusal ([`ExtMessage::refused`]) when it has
    /// no handler for the id, or the handler fails.
    pub fn send_ext(&self, message: ExtMessage) {
        self.bus.send(Message::Ext(message));
    }

    /// An inbound `Message::Ext`: the receiver registered under its id takes it.
    pub(super) fn receive_ext(
        &mut self,
        message: Message,
        cx: &mut Context<Self>,
    ) -> Option<Message> {
        let Message::Ext(ext) = message else {
            return Some(message);
        };
        match crate::ext::message::receiver(&ext.ext) {
            Some(spec) => (spec.receive)(self, ext, cx),
            None => tracing::warn!("no extension receiver is registered for {}", ext.ext),
        }
        None
    }
}
