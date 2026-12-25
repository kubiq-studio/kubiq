//! The window's half of the extension seams (`D265`): an edition's panels (`ext::panel`) opened
//! and closed, and its `Message::Ext` traffic sent and received (`ext::message`).
//!
//! An edition's code reaches the host only through [`AppState::send_ext`], so its interface half
//! keeps the rule every base family keeps: the window and the host talk through messages alone.

use super::*;
use kubiq_proto::ext::ExtMessage;

impl AppState {
    /// Open the extension panel named `key` in the centre, or bring it forward when it is open.
    /// A key whose spec this build lacks opens nothing, and neither does a window with no project.
    ///
    /// The panel belongs to the project and the rail mode on screen: it comes back there, and
    /// nowhere else, until it is closed or the process ends. Opening the same key in a second
    /// place adds that place.
    pub fn open_ext_panel(&mut self, key: impl Into<String>, cx: &mut Context<Self>) {
        let key = key.into();
        if crate::ext::panel::spec(&key).is_none() {
            tracing::warn!("no extension panel is registered for {key}");
            return;
        }
        let Some(place) = self.place(cx) else {
            return;
        };
        self.ext_places
            .entry(key.clone())
            .or_default()
            .insert(place);
        // `Reveal` alone: it adds a panel the dock does not hold. The window can have the panel of
        // a key and no place for it in the tree, after a switch took it out.
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::Extension(key)));
        cx.notify();
    }

    /// Whether the dock may hold this panel in the place on screen. `false` for an extension panel
    /// that was not opened here, and for a browser tab of another project. Every other kind has
    /// rules of its own.
    ///
    /// The lenses share one arrangement, so this asks about the arrangement.
    /// [`Self::ext_open_here`] then hides the panel in a lens it was not opened in.
    pub(super) fn belongs_here(&self, kind: &PanelKind, cx: &App) -> bool {
        if let Some(key) = kind.browser_key() {
            return self
                .open_project(cx)
                .is_some_and(|open| open.browser.tab(key).is_some());
        }
        let Some(key) = kind.ext_key() else {
            return true;
        };
        let Some((root, mode)) = self.place(cx) else {
            return false;
        };
        self.ext_places.get(key).is_some_and(|places| {
            places
                .iter()
                .any(|(id, at)| *id == root && at.layout_slot() == mode.layout_slot())
        })
    }

    /// Whether the extension panel named `key` was opened in the project and the rail mode on
    /// screen.
    pub(super) fn ext_open_here(&self, key: &str, cx: &App) -> bool {
        self.place(cx).is_some_and(|place| {
            self.ext_places
                .get(key)
                .is_some_and(|places| places.contains(&place))
        })
    }

    /// The user closed an extension panel: its spec is told, and the window forgets the panel in
    /// every place. The saved layouts that still name it do not bring it back.
    pub(crate) fn closed_ext_panel(&mut self, kind: &PanelKind, cx: &mut Context<Self>) {
        if let Some(key) = kind.ext_key()
            && let Some(closed) = crate::ext::panel::spec(key).and_then(|spec| spec.closed)
        {
            closed(self, key, cx);
        }
        if let Some(key) = kind.ext_key() {
            self.ext_places.remove(key);
        }
        self.panels.remove(kind);
        cx.notify();
    }

    /// A project left this window: its extension panels are no longer open in it. A panel that is
    /// open nowhere else closes, and its spec is told, as after a click on its ×.
    pub(super) fn close_ext_panels_of(&mut self, root: ProjectId, cx: &mut Context<Self>) {
        let mut closed = Vec::new();
        self.ext_places.retain(|key, places| {
            places.retain(|(id, _)| *id != root);
            if places.is_empty() {
                closed.push(key.clone());
            }
            !places.is_empty()
        });
        for key in closed {
            self.close_ext_panel(PanelKind::Extension(key), cx);
        }
    }

    /// Close an extension panel in every place, on screen or not. Its spec is told, as after a click
    /// on its ×.
    pub fn close_ext_panel(&mut self, kind: PanelKind, cx: &mut Context<Self>) {
        let panel = self.panels.get(&kind).cloned();
        self.closed_ext_panel(&kind, cx);
        // The tree still has the panel, and it leaves through a `Window`. The spec was told
        // above, so this removal is not one more close.
        if let Some(panel) = panel.filter(|panel| panel.read(cx).attached()) {
            panel.update(cx, |panel, _| panel.displace());
            self.panels.insert(kind.clone(), panel);
            self.pending_panels.push(PanelEdit::Close(kind));
        }
    }

    /// Send an edition's message to the host that serves its project (the window's active host
    /// when it names none). The host answers with a refusal ([`ExtMessage::refused`]) when it has
    /// no handler for the id, or the handler fails.
    pub fn send_ext(&self, message: ExtMessage) {
        self.bus.send(Message::Ext(message));
    }

    /// Adopt a pane the edition's host half opened (`kubiq_host::ext::PaneOpener`): its emulator is
    /// built and takes the keyboard. The edition draws it with `ui::terminal::pane`, in one place,
    /// and drops it with [`Self::close_ext_terminal`]. The pane gets no dock panel.
    pub fn open_ext_terminal(
        &mut self,
        pane_id: PaneId,
        cols: u16,
        rows: u16,
        cx: &mut Context<Self>,
    ) {
        self.ext_terminals.insert(pane_id);
        self.open_terminal(pane_id, cols, rows, theme::content_base(), cx);
        self.pending_focus = Some(pane_id);
        self.bus.send(Message::Focus { pane_id });
        cx.notify();
    }

    /// Stop drawing an edition's pane, and stop what runs in it. Its host half then hears that the
    /// pane ended. Safe on a pane that has already ended.
    pub fn close_ext_terminal(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        if !self.ext_terminals.remove(&pane_id) {
            return;
        }
        self.terminals.remove(&pane_id);
        if self.pending_focus == Some(pane_id) {
            self.pending_focus = None;
        }
        self.bus.send(Message::CloseWorkspace { pane_id });
        cx.notify();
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
