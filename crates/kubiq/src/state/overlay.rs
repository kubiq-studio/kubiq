//! The window's overlay stack, as an order.
//!
//! **An outside click belongs to the topmost layer.** `on_mouse_down_out` is a capture-phase
//! handler over one panel's own bounds, and a layer painted above that panel is outside it: a
//! click in the higher layer reads to every layer below as a click outside *them*, and no
//! `stop_propagation` from above can undo it, because capture runs back to front. Left alone,
//! one gesture peels the whole stack.
//!
//! So a dismissal asks what is above it first. [`Layer`] is the rung each overlay occupies,
//! declared bottom-up in `ui::shell`'s paint order, and `AppState::covered` answers with the
//! derived `Ord`: while anything sits above, the click is not this layer's and the layer stays
//! up. `AppState::cancel_dialog` reads the same order from the top for Escape — one gesture,
//! one layer, either way.
//!
//! **Adding an overlay is a rung here and an arm in `AppState::top_layer`, and nothing else.**
//! Every layer below it is protected from it without being touched, which is the whole point of
//! one order rather than a guard per pair.

use crate::state::settings::Status;

/// One rung of the window's overlay stack, bottom first.
///
/// The order is `ui::shell`'s paint order — the `.children(...)` list at the window root, read
/// top to bottom — and the `Ord` derived from it is what every dismissal consults. A layer
/// painted inside another's element (the New agent modal's name prompt) gets its own rung
/// straight above the one it is drawn over.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    /// The project settings page.
    ProjectSettings,
    /// The password a database connection asked for.
    DbPassword,
    /// The Maintenance dialog of an advanced PostgreSQL connection, and its lock confirm.
    DbMaintenance,
    /// The Import / Export dialog of an advanced PostgreSQL connection.
    DbCopy,
    /// The Backup or Restore dialog of an advanced PostgreSQL connection, and the restore confirm.
    DbUtility,
    /// The "Analyze a plan" dialog of the plan analyzer.
    DbPlanDialog,
    /// The name question of a new database or schema of an advanced PostgreSQL connection.
    DbCreate,
    /// A question of the API mode: a secret for a new host, a protected send, a name, a delete.
    ApiDialog,
    /// The password a protected wiki asks for (`D206`), over the explorer or the settings page.
    KbPassword,
    /// The application settings page.
    Settings,
    /// The New agent modal.
    NewAgent,
    /// Its "Save agent" name prompt, painted over it.
    NewAgentNaming,
    /// The new-mission dialog, raised from the tasks board's toolbar.
    NewMission,
    /// The extra-folders dialog, painted over the New agent modal or the definition editor.
    NewAgentFolders,
    /// The restart confirm of *Update agent settings*, painted over its dialog.
    AgentSettingsRestart,
    /// The SSH-profile form.
    SshForm,
    /// The clone modal.
    Clone,
    /// The New workspace and Remove workspace dialogs (D249). One rung: only one of
    /// the two is up at a time.
    Workspace,
    /// The dialogs of the spaces: a new space, a copy, a publish. Raised from the list of spaces and
    /// from the menu of a space that runs.
    SpaceDialog,
    /// The task-import dialog: what the binding's filter currently offers, to tick. Above the
    /// project settings page because the copy settings raise it, and raisable from the board
    /// as well, which is why it is a rung of its own rather than a part of that page.
    TaskImport,
    /// The *Add project provider* dialog, raised by the project settings page.
    ProviderAdd,
    /// The Explore dialog of one project provider. Above the project settings page, which raises
    /// it.
    ProviderExplore,
    /// A dialog of the work items and the pull requests in Tasks mode, and the browser of work
    /// items. One rung: only one of them is up at a time.
    Items,
    /// The discovery start dialog: raised from the test explorer, its stale banner and the
    /// navigator.
    Discovery,
    /// One agent's chat panel in focus mode — the same conversation view, near full-window.
    ChatFocus,
    /// The feedback modal.
    Feedback,
    /// The picture editor the feedback modal opens over itself.
    FeedbackEdit,
    /// The About modal. Beside the feedback modal on its terms: raised from the titlebar, over
    /// whatever is already up.
    About,
    /// The Tools dialog. Raised from the titlebar like About, and painted just after it.
    Devtools,
    /// An agent's question to the user. Above the feedback modal on the same terms — it is raised
    /// from the transcript, and from the host at any moment — and it is the one modal that is
    /// never raised over another: an ask arriving while anything is up leaves a notification and
    /// a transcript entry instead.
    Ask,
    /// The "All projects" modal.
    AllProjects,
    /// One mission's full view, framed as a modal — raised from the side panel's `⤢` outside IDE
    /// mode (§6.2). Below the plan, because the full view's *Plan & docs* tab is one of the
    /// places that raises the plan surface over it.
    Mission,
    /// The note dialog a mission asks words of the user with: reject, fail, replan, redo.
    MissionNote,
    /// The image/diagram zoom modal (T-185) — raised from a corner button on a scaled-down
    /// picture in a markdown preview, wherever one is drawn, so it sits above both the standard
    /// viewer's tab and the plan surface's own rendered markdown.
    ImageZoom,
    /// What one ACP harness said it can do (`T-207`) — raised from the harnesses settings section
    /// and from a conversation's info modal. Above both, because it is a reading raised *over*
    /// whichever of them asked for it, and Escape means "put the reading away" while it is up.
    Capabilities,
    /// A permission request read in full, with its answers — raised from the inline prompt's
    /// expand button. A modal over the workbench like the rest; closes itself when the request is
    /// resolved elsewhere.
    PermissionDialog,
    /// The file question — new, rename, save-as and the rest, and the plan modal's own Export
    /// prompt, painted over it on the same terms `FileDialog` already sits over everything else
    /// that can raise it.
    FileDialog,
    /// The size preset's name prompt. Above the settings page because the Size section raises it,
    /// and it is drawn at the window root because the status bar's popover raises the same one.
    SizeNaming,
    /// The browser tab's custom viewport width question, raised from its `⋯` menu.
    BrowserWidth,
    /// A browser page's HTTP sign-in question, raised by the page itself — over the width
    /// question, which only the `⋯` menu raises.
    BrowserAuth,
    /// The theme's **New theme…** name prompt. Above the settings page, because the Appearance
    /// section raises it. The theme editor is a drill-in page of that dialog, not a layer.
    ThemeNaming,
    /// The terminal tab's Close confirm.
    ClosePane,
    /// An origin carrier's question (`ext::origin::OriginConfirm`) — raised while a project is
    /// opened, so at the window root on the pane Close's footing.
    OriginConfirm,
    /// The chat tab's Close confirm.
    EndConversation,
    /// The Control screen's Stop confirm.
    StopAgent,
    /// The document-ownership question: reassign a bound document to the agent that asked?
    DocConflict,
    /// The Git screen's destructive-write confirm — a forced checkout, a discard, a reset or
    /// deleting a ref (`T-270`). On the same footing as the pane's and the conversation's above
    /// it: Escape should be the easiest answer a destructive confirm can be given.
    GitConfirm,
    /// The file picker dialog.
    FilePicker,
    /// A context or chevron menu at the window root.
    Menu,
    /// The remote-hosts manager.
    RemoteManager,
    /// The remote-connect modal, over that manager.
    RemoteConnect,
    /// The "Configure drone mode" dialog.
    DroneModes,
    /// The bell's list, painted last of the window's overlays.
    Notifications,
    /// Any dropdown a form keeps open on its own state — a picker inside a modal is painted above
    /// every modal, so it is the top rung whatever raised it.
    Dropdown,
    /// The onboarding wizard's dialog — only while it is on screen. Above every dialog and
    /// dropdown because it is raised over whatever the window was showing at launch or on a mode
    /// switch, and closes only through its own navigation: Escape is swallowed here rather than
    /// handed down. A step that highlights a place on the screen steps the dialog aside, and the
    /// rung goes with it — the window is meant to be used then.
    Onboarding,
    /// In-place help's targeting mode, above every other rung in the window.
    ///
    /// **Deliberately the top, and the one layer that is not a dialog.** Everything below is
    /// something the user is *doing*; this one is a question about what they are looking at, and
    /// a dialog's own controls are exactly the things hardest to name — so the mode has to be
    /// able to cover one and point at it, the way a browser's inspector inspects its own page
    /// furniture. The consequences fall out of the order for free: Escape peels it before any
    /// modal under it, and no layer below can dismiss itself on a click that happened up here.
    HelpTarget,
}

/// One fire-and-forget result: "Copied", "Cleared history". It takes no click and no key, so it
/// is not a [`Layer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    pub id: u64,
    pub kind: Status,
    pub text: String,
}

/// How long a toast stays up, in milliseconds.
pub const TOAST_MS: u64 = 3000;

/// The window's toast queue. Oldest first; the newest few are drawn.
#[derive(Default)]
pub struct Toasts {
    next: u64,
    pub queue: Vec<Toast>,
}

impl Toasts {
    /// Queue a toast and answer its id, which [`Toasts::dismiss`] takes when its time is up.
    pub fn push(&mut self, kind: Status, text: impl Into<String>) -> u64 {
        self.next += 1;
        self.queue.push(Toast {
            id: self.next,
            kind,
            text: text.into(),
        });
        self.next
    }

    pub fn dismiss(&mut self, id: u64) {
        self.queue.retain(|toast| toast.id != id);
    }
}

#[cfg(test)]
mod toast_tests {
    use super::*;

    #[test]
    fn push_queues_and_dismiss_removes_one() {
        let mut toasts = Toasts::default();
        let a = toasts.push(Status::Ok, "Copied");
        let b = toasts.push(Status::Error, "Failed");
        assert_ne!(a, b);
        toasts.dismiss(a);
        assert_eq!(toasts.queue.len(), 1);
        assert_eq!(toasts.queue[0].id, b);
    }
}
