//! The window's arrangement: a dock of movable panels, and the adapter that makes one.
//!
//! Every area of the workbench is a **panel** in a tree the user rearranges by dragging — tabs
//! come from the middle of a group, rows and columns from its edges. The tree, the drag, the drop
//! indicators and the serialisation are the component library's; what Kubiq owns is which panels
//! exist, where each may sit, and how they are drawn ([`skin`]).
//!
//! **A panel is a view, and `AppState` is the only owner of state.** The library requires a panel
//! to be an entity that renders, focuses and emits, which is the half of `D17` this reverses. The
//! half that stays is the one that mattered: [`WorkbenchPanel`] holds a weak `AppState` handle and
//! a [`PanelKind`], and its render delegates straight to the area functions that exist. Adding a
//! panel is an arm of a `match`, not a new owner of state.
//!
//! The three facts beside them are not an exception to that. They are what the library asks a panel
//! *outside* a render — whether it is drawn, whether it is in the tree, and what a file panel
//! writes into the saved arrangement — and each is pushed to the panel rather than read back,
//! because the dock asks them while the window is mid-update and reading the window there is a
//! panic rather than a stale answer.
//!
//! **In IDE mode each open file is a panel.** Its tab therefore belongs to the group it sits in,
//! which is what lets a file be dragged beside another, and the centre panel steps aside for as
//! long as one is open. The tab key travels in the panel's payload rather than in its name, because
//! a name is a `&'static str` and is the same for every file.
//!
//! **Moving a panel does not rebuild it.** A dragged tab is re-parented by id, so a dragged
//! terminal is the same `TerminalView`, on the same stream, under the same harness — and it is
//! laid out in its new rectangle, measures itself, and posts `TerminalResize`. *A move is a
//! resize*, and nothing here has to arrange that.

pub mod skin;

use std::collections::HashSet;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, ExternalPaths, FocusHandle,
    Focusable, InteractiveElement, IntoElement, ParentElement as _, Pixels, Render, Rgba,
    SharedString, Styled, WeakEntity, Window, div, px,
};
use gpui_component::dock::{
    BasePanel, BasePanelView, DockArea, DockLayout, DockPlacement, InsertTarget, PaneRef, Panel,
    PanelEvent, PanelId, PanelInfo, PanelState, TabGroup, panel_handle,
};

use kubiq_proto::ids::{PaneId, TaskId};

use crate::app::AppState;
use crate::state::RailMode;
use crate::state::dock::{ChatId, PanelKind, Region};
use crate::state::editor::ViewLayout;
use crate::state::git::{CHANGES_WIDTH, SIDEBAR_WIDTH};
use crate::state::item::ItemKey;
use crate::state::settings::TabClose;
use crate::theme;
use crate::ui::{
    agents, board, browser, chat, db, editor, empty, explorer, git, help, item, logs, mission,
    outline, rail, references, search, terminal,
};

/// The version a saved layout is written under. It travels with the preferences schema, because
/// the layout blob is one field of the same document.
pub const LAYOUT_VERSION: usize = crate::state::prefs::SCHEMA as usize;

/// Kubiq's region as the library's placement, and back. The two enums are the same four values;
/// keeping our own is what stops `state/` naming a widget library.
pub fn placement_of(region: Region) -> DockPlacement {
    match region {
        Region::Centre => DockPlacement::Center,
        Region::Left => DockPlacement::Left,
        Region::Right => DockPlacement::Right,
        Region::Bottom => DockPlacement::Bottom,
    }
}

pub fn region_of(placement: DockPlacement) -> Region {
    match placement {
        DockPlacement::Center => Region::Centre,
        DockPlacement::Left => Region::Left,
        DockPlacement::Right => Region::Right,
        DockPlacement::Bottom => Region::Bottom,
    }
}

/// One movable panel: what it is, and the window it reads.
///
/// It holds no state of its own beyond the kind that identifies it — a pane id, a tab key, or
/// nothing at all.
/// Everything it draws comes from `AppState`, which is why a panel can be dragged, tabbed and
/// rebuilt from a saved layout without anything being lost.
pub struct WorkbenchPanel {
    kind: PanelKind,
    /// The window this panel is a view of, weakly: the state owns the dock, the dock owns this,
    /// and a strong handle back would be a cycle the window never gets out of.
    app: WeakEntity<AppState>,
    /// Where the keyboard rests for a panel that is not a terminal. A terminal answers with its
    /// emulator's handle instead, which is what puts keystrokes on the harness.
    focus_handle: FocusHandle,
    /// A terminal panel's emulator handle — **pushed by the window, never read back from it**, for
    /// `visible`'s reason: the dock asks a panel for its focus handle while it is removing one
    /// (`DockArea::remove_panel` checks whether the panel held focus, then hands focus on), which
    /// happens inside the window's own update. Reading `AppState` there was the crash on a pane's
    /// exit. Kept current by `AppState::settle_visibility`.
    terminal_focus: Option<FocusHandle>,
    /// Whether the panel is drawn at all — **pushed by the window, never read back from it.**
    ///
    /// The dock asks this question while it is reconciling a tree, and it reconciles from inside
    /// the window's own update: a toggled region, an added panel, a layout written down. Reading
    /// `AppState` there would be reading an entity that is already leased, which is a panic rather
    /// than a stale answer. So the one fact the dock needs of a panel out of band is the one fact
    /// the window keeps current, in `AppState::settle_visibility`.
    visible: bool,
    /// Whether the panel is in the dock's tree. What tells a terminal panel the user closed —
    /// which kills its harness, and a file panel's which closes its tab — from one displaced by a
    /// whole arrangement being installed over it, which must not.
    attached: bool,
    /// Set when the **window** took this panel out of the tree and deliberately did not put it
    /// back. `attached` alone cannot say so: it reads the same as a tab the user closed, because
    /// the library reports both the same way and the only thing that tells them apart is a
    /// displaced panel being re-added in the same edit.
    ///
    /// A chat tab, a mission panel, an extension panel and a browser tab of another project are
    /// what the settle drops on purpose — `D156`'s rule that a switch places none — keeping the entity and dropping only the placement, so
    /// nothing re-adds them and [`BasePanel::on_removed`] was reading the sweep as the user
    /// closing the tab: `closed_chat_tab` then took the tab out of the project and the panel out
    /// of `AppState::panels`, and the mode's own blob could never rebuild the leaf again (`T-52`).
    /// Consumed by the deferred close, so it can only ever swallow the removal it was set for.
    displaced: bool,
    /// Which of its viewer's layouts a file panel's file is in — **pushed by the window** for the
    /// same reason `visible` is, and for one more: [`BasePanel::dump`] is reached from inside the
    /// window's own update, so the payload a panel writes has to be a fact it already holds.
    layout: ViewLayout,
}

impl WorkbenchPanel {
    pub fn new(kind: PanelKind, app: WeakEntity<AppState>, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self {
            kind,
            app,
            focus_handle: cx.focus_handle(),
            terminal_focus: None,
            visible: true,
            attached: false,
            displaced: false,
            layout: ViewLayout::default(),
        })
    }

    /// Tell the panel whether it is drawn. Answers whether that changed, so the window only
    /// redraws when it did.
    pub fn set_visible(&mut self, visible: bool) -> bool {
        let changed = self.visible != visible;
        self.visible = visible;
        changed
    }

    /// Whether the panel is drawn, as [`Self::set_visible`] last said.
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Tell a terminal panel which emulator handle is its keyboard — see [`Self::terminal_focus`].
    pub fn set_terminal_focus(&mut self, handle: Option<FocusHandle>) {
        self.terminal_focus = handle;
    }

    pub fn kind(&self) -> &PanelKind {
        &self.kind
    }

    /// Whether the panel is in the dock's tree. What stops a panel already restored from a saved
    /// arrangement being added to it a second time.
    pub fn attached(&self) -> bool {
        self.attached
    }

    /// Say that the window is about to leave this panel out of the tree on purpose — see
    /// [`Self::displaced`]. Called by `AppState::settle_layout` and `AppState::sweep_strangers` for
    /// a panel they take out without putting back, and only for a panel that was in the tree, so
    /// the flag is always consumed by the removal it was set for.
    pub fn displace(&mut self) {
        self.displaced = true;
    }

    /// Tell a file panel which layout its file is in, for the payload it writes down. Answers
    /// whether that changed, like [`WorkbenchPanel::set_visible`].
    pub fn set_layout(&mut self, layout: ViewLayout) -> bool {
        let changed = self.layout != layout;
        self.layout = layout;
        changed
    }

    /// The handle a dock hands a panel, carrying its title across the renderer seam.
    pub fn handle(panel: &Entity<Self>) -> Arc<dyn BasePanelView> {
        panel_handle(panel.clone())
    }

    /// What the tab says and how it is drawn.
    pub fn tab(&self, cx: &App) -> TabInfo {
        let Some(app) = self.app.upgrade() else {
            return TabInfo {
                label: SharedString::from(self.kind.name()),
                ..TabInfo::default()
            };
        };
        let app = app.read(cx);
        match &self.kind {
            PanelKind::Terminal(pane_id) => {
                let pane = app.pane(*pane_id);
                let label = app.pane_label(*pane_id);
                let dot = match pane.map(|pane| pane.running) {
                    Some(true) => theme::success(),
                    _ => theme::text_faint(),
                };
                let (label, tooltip) = match label {
                    Some(label) => tab_label(&label),
                    None => (SharedString::from("pane"), None),
                };
                TabInfo {
                    label,
                    dot_colour: Some(dot),
                    tooltip,
                    pinned: app.tab_pinned(&self.kind, cx),
                    ..TabInfo::default()
                }
            }
            PanelKind::Logs => {
                let dot = kubiq_proto::log::logs()
                    .loudest()
                    .filter(|level| *level >= kubiq_proto::log::LogLevel::Warn)
                    .map(logs::level_colour);
                TabInfo {
                    label: "Logs".into(),
                    dot_colour: dot,
                    ..TabInfo::default()
                }
            }
            PanelKind::Search => TabInfo {
                label: "Search".into(),
                ..TabInfo::default()
            },
            PanelKind::References => TabInfo {
                label: "References".into(),
                ..TabInfo::default()
            },
            PanelKind::Outline => TabInfo {
                label: "Outline".into(),
                ..TabInfo::default()
            },
            PanelKind::Tests => TabInfo {
                label: "Tests".into(),
                dot_colour: crate::ui::tests::tab_dot(app, cx),
                ..TabInfo::default()
            },
            PanelKind::TestResults => TabInfo {
                label: "Test results".into(),
                ..TabInfo::default()
            },
            PanelKind::Discovery => TabInfo {
                label: "Discovery".into(),
                ..TabInfo::default()
            },
            PanelKind::Help => TabInfo {
                label: "Help".into(),
                ..TabInfo::default()
            },
            PanelKind::Extension(key) if crate::ui::spaces::docks::is_space(key) => {
                crate::ui::spaces::docks::tab(app, key, cx)
            }
            // An edition's panel names itself; a key with no spec shows the key.
            PanelKind::Extension(key) => TabInfo {
                label: crate::ext::panel::spec(key)
                    .map_or_else(|| key.clone().into(), |spec| (spec.title)(app, key, cx)),
                ..TabInfo::default()
            },
            // A mission's tab names the mission the way a file's names its file: the project's
            // own word for one (M18) and the anchor task's key, which is what the reader knows it
            // by. A window no longer holding the task falls back to the term alone.
            PanelKind::Mission(task_id) => {
                let key = app
                    .work(cx)
                    .and_then(|work| work.task(*task_id))
                    .and_then(|task| task.key.clone());
                let term = app.mission_term(cx);
                TabInfo {
                    label: match key {
                        Some(key) => SharedString::from(format!("{term} {key}")),
                        None => SharedString::from(term),
                    },
                    ..TabInfo::default()
                }
            }
            // The document tab says the same thing the side panel's does, because it is the same
            // mission — the shape is which region it is in, not a different name.
            PanelKind::MissionView(task_id) => {
                let key = app
                    .work(cx)
                    .and_then(|work| work.task(*task_id))
                    .and_then(|task| task.key.clone());
                let term = app.mission_term(cx);
                TabInfo {
                    label: match key {
                        Some(key) => SharedString::from(format!("{term} {key}")),
                        None => SharedString::from(term),
                    },
                    ..TabInfo::default()
                }
            }
            // The explorer is named for what the lens on screen shows: the one section's own name,
            // or "Explorer" over several.
            PanelKind::Explorer => TabInfo {
                label: explorer::title(app, cx).into(),
                ..TabInfo::default()
            },
            // A chat tab's label names what it is attached to, the way a file's names what it
            // holds — an unattached tab says so rather than repeating "Chat" on every tab.
            PanelKind::Chat(id) => {
                let attached = app
                    .open_project(cx)
                    .and_then(|open| open.chats.iter().find(|tab| tab.id == *id))
                    .and_then(|tab| tab.attached);
                // The record is read through `teams_agent` rather than `work()`: the tab is the
                // project on screen's, but under `TeamsSpan::Window` what it is attached to may
                // be another held project's agent (`T-149`), and the active project's projection
                // has no row for it — the tab would read "New chat" over a live conversation.
                let agent = attached.and_then(|agent| app.teams_agent(agent, cx));
                // The agent's title, cut to the same length a terminal's is, and the standard
                // tooltip. A rename of an attached tab is the agent's (`RenameConversation`), so
                // it is already the title; only a tab attached to nothing keeps a name of its own.
                let (label, tooltip) = match (agent, app.tab_name(&self.kind)) {
                    (Some(agent), _) => tab_label(&app.agent_label(agent)),
                    (None, Some(name)) => truncate_tab_title(&name),
                    (None, None) => (SharedString::from("New chat"), None),
                };
                // The hexagon the agents column's tab wears too (T-99/T-102), from the one
                // vocabulary both read — a reader scanning the tab row is asking which
                // conversation wants them, and the label alone does not answer it. A tab attached
                // to nothing wears no mark — there is no conversation there to have a state. The
                // conversation is read the way the record is, through its owning project: the
                // active project's alone misses another held project's agent and falls back to
                // the record, which is not the conversation the panel below is drawing.
                let status = agent.map(|agent| {
                    crate::state::status::agent_status(agent, app.teams_conversation(agent.id, cx))
                });
                TabInfo {
                    label,
                    tooltip,
                    dot_status: status,
                    icon: attached
                        .filter(|id| app.kubiq_agent(cx) == Some(*id))
                        .map(|_| crate::ui::kit::KUBIQ_AGENT_ICON.into()),
                    pinned: app.tab_pinned(&self.kind, cx),
                    ..TabInfo::default()
                }
            }
            PanelKind::Centre => TabInfo {
                label: centre_title(app.workbench.rail_mode).into(),
                mode_tabs: Some(app.rail_tabs(app.workbench.rail_mode, cx))
                    .filter(|tabs| tabs.len() > 1)
                    .map(|tabs| (app.workbench.rail_mode, tabs)),
                ..TabInfo::default()
            },
            // A file's tab is the file's own report — its name, what it is looking at and whether
            // it is dirty — which is `ui/editor.rs`'s to say.
            // A query store file's tab is its SQL tab's report, under the file's name.
            PanelKind::Item(item) if item.is_store_query() => {
                db::sql::query_tab_info(app, item, cx)
            }
            // A tab that reads from another workspace wears the branch mark before its name
            // (§11), and takes its git colour from that workspace's tree.
            PanelKind::Item(item) if item.is_foreign() => {
                let name = crate::state::editor::from_tab_key(&item.tab).0;
                let mark = app.item_branch_mark(item, cx);
                let file = app.item_file(item, cx);
                let label = file.map_or_else(|| SharedString::from(name.clone()), editor::label);
                let label = match &mark {
                    Some(branch) => {
                        SharedString::from(format!("\u{2387} {branch} \u{00b7} {label}"))
                    }
                    None => label,
                };
                let explorer = app.item_explorer(item, cx);
                TabInfo {
                    label,
                    title_colour: match (file, explorer) {
                        (Some(file), Some(explorer)) => editor::git_colour(file, explorer),
                        _ => theme::text_muted(),
                    },
                    dot_colour: file.and_then(|file| save_dot(file, app.item_unsaved(item, cx))),
                    tooltip: mark
                        .map(|branch| SharedString::from(format!("{name} in \u{2387} {branch}"))),
                    pinned: file.is_some_and(|file| file.pinned),
                    ..TabInfo::default()
                }
            }
            PanelKind::Item(item @ ItemKey { tab: key, .. }) if !item.is_doc() => {
                match app.file(key, cx) {
                    Some(file) => {
                        let explorer = app.explorer(cx);
                        TabInfo {
                            label: editor::label(file),
                            title_colour: explorer
                                .map(|explorer| editor::git_colour(file, explorer))
                                .unwrap_or_else(theme::text_muted),
                            dot_colour: save_dot(file, app.item_unsaved(item, cx)),
                            dot_pulse: false,
                            dot_status: None,
                            temporary: file.temporary,
                            tooltip: None,
                            bookmarks: app.bookmark_count(key, cx),
                            pinned: file.pinned,
                            icon: None,
                            mode_tabs: None,
                        }
                    }
                    // The tab of a file this window no longer holds. It is hidden rather than drawn,
                    // so this is the name it keeps its slot under.
                    None => TabInfo {
                        label: SharedString::from(crate::state::editor::from_tab_key(key).0),
                        ..TabInfo::default()
                    },
                }
            }
            PanelKind::GitRefs => TabInfo {
                label: "Branches".into(),
                ..TabInfo::default()
            },
            PanelKind::GitChanges => TabInfo {
                label: "Changes".into(),
                ..TabInfo::default()
            },
            PanelKind::GitHistory => TabInfo {
                label: "History".into(),
                ..TabInfo::default()
            },
            PanelKind::GitDiff => TabInfo {
                label: "Diff".into(),
                ..TabInfo::default()
            },
            // A document's tab is the document's own report, from the same two functions a file's
            // tab uses — it is the same `OpenFile`. There is no git colour: a source is not the
            // project, and the explorer has nothing to say about a path inside one.
            PanelKind::Item(ItemKey { tab: key, .. }) => match app.kb_doc(key, cx) {
                Some(doc) => TabInfo {
                    label: editor::label(doc),
                    title_colour: theme::text_muted(),
                    dot_colour: save_dot(doc, doc.dirty()),
                    tooltip: Some(SharedString::from(doc.path.clone())),
                    pinned: doc.pinned,
                    ..TabInfo::default()
                },
                // The tab of a document this window no longer holds, keeping its slot.
                None => TabInfo {
                    label: SharedString::from(
                        crate::state::KbDocKey::from_tab_key(key)
                            .map(|key| key.name().to_string())
                            .unwrap_or_else(|| key.clone()),
                    ),
                    ..TabInfo::default()
                },
            },
            // The two database tabs report themselves, as a file's tab does: their label, their
            // dirty dot and their running pulse are the panel packages' to say.
            PanelKind::DbItem(key) => db::item::tab(app, key, cx),
            PanelKind::DbSql(key) => db::sql::tab(app, key),
            PanelKind::DbAdmin(key) => db::admin::tab(app, key, cx),
            PanelKind::DbPlan(key) => db::analyzer::tab(app, key),
            PanelKind::DbDocs(key) => db::docs::tab(app, key, cx),
            PanelKind::DbJobs => db::jobs::tab(app, cx),
            PanelKind::StoreListing(key) => crate::ui::store::listing::tab(app, key, cx),
            PanelKind::StorePreview(key) => crate::ui::store::preview::tab(app, key, cx),
            PanelKind::ApiRequest(key) => crate::ui::api::tab::tab(app, key, cx),
            PanelKind::Browser(key) => browser::tab(app, key, cx),
            // One slot, two things in it: the tab says which, the way a file's tab says what it is
            // looking at.
            PanelKind::Task => TabInfo {
                label: match crate::ui::items::side_label(app, cx) {
                    Some(label) => label.into(),
                    None if app.board(cx).is_some_and(|board| board.draft) => "New task".into(),
                    None => "Task".into(),
                },
                ..TabInfo::default()
            },
            PanelKind::AgentsExplorer => TabInfo {
                label: "Agents".into(),
                ..TabInfo::default()
            },
            PanelKind::KubiqAgent => TabInfo {
                label: "Kubiq agent".into(),
                icon: Some(crate::ui::kit::KUBIQ_AGENT_ICON.into()),
                ..TabInfo::default()
            },
            PanelKind::Work(key) => crate::ui::items::tab(app, key),
            // A named board's tab is the board's own name, beside the default board's "Tasks".
            PanelKind::Board(key) => TabInfo {
                label: app
                    .board(cx)
                    .and_then(|board| board.boards.list.iter().find(|b| b.id.as_str() == key))
                    .map(|b| SharedString::from(b.name.clone()))
                    .unwrap_or_else(|| SharedString::from(key.clone())),
                ..TabInfo::default()
            },
        }
    }
}

/// A pane's title, shortened for the tab. Past fifteen characters it is cut down to fifteen and
/// marked with a hyphen — the first fifteen for a plain title, the *last* fifteen when there is an
/// `@`, because that is the half a `user@host` or a prompt's path keeps its meaning in. The full
/// title comes back as the tooltip so nothing is actually lost, only hidden until hovered.
const TAB_TITLE_KEEP: usize = 15;

/// An agent's or a pane's tab: its title cut by [`truncate_tab_title`], and the standard agent
/// tooltip — led by the full title when the cut took some of it away.
fn tab_label(label: &crate::state::work::AgentLabel) -> (SharedString, Option<SharedString>) {
    let (short, cut) = truncate_tab_title(&label.title);
    let lines: Vec<&str> = cut
        .as_ref()
        .map(|full| full.as_ref())
        .into_iter()
        .chain((!label.tooltip.is_empty()).then_some(label.tooltip.as_ref()))
        .collect();
    let tooltip = (!lines.is_empty()).then(|| SharedString::from(lines.join("\n")));
    (short, tooltip)
}

fn truncate_tab_title(title: &str) -> (SharedString, Option<SharedString>) {
    if title.chars().count() <= TAB_TITLE_KEEP {
        return (SharedString::from(title.to_string()), None);
    }
    let label = if title.contains('@') {
        let tail: String = title
            .chars()
            .rev()
            .take(TAB_TITLE_KEEP)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("-{tail}")
    } else {
        let head: String = title.chars().take(TAB_TITLE_KEEP).collect();
        format!("{head}-")
    };
    (
        SharedString::from(label),
        Some(SharedString::from(title.to_string())),
    )
}

/// The dirty/save indicator appears only while the file has something to say — a dot on a
/// clean, idle tab would be furniture, not information. `unsaved` is the tab's answer and not the
/// buffer's: the edits of a notebook are in the host's document.
fn save_dot(file: &crate::state::OpenFile, unsaved: bool) -> Option<gpui::Rgba> {
    let shown = unsaved
        || matches!(
            (&file.save, &file.body),
            (
                crate::state::SaveState::Failed(_) | crate::state::SaveState::Saving(_),
                _
            ) | (
                _,
                crate::state::FileBody::Failed(_) | crate::state::FileBody::Loading
            )
        );
    shown.then(|| editor::dirty_colour(file, unsaved))
}

/// What the centre's tab is called. It follows the rail mode, because the centre is what the rail
/// selects between.
fn centre_title(mode: RailMode) -> &'static str {
    match mode {
        RailMode::IDE | RailMode::EXPLORER => "Editor",
        // The centre is one document, not the mode, so the tab says what it holds.
        RailMode::KB => "Document",
        RailMode::DB => "Table",
        RailMode::SINK => "Kitchen sink",
        other => other.label(),
    }
}

/// Everything a tab's skin needs to draw it: the label, the title's colour, whether a status dot
/// sits at the row's right edge and what it says, and whether the tab is a temporary preview.
#[derive(Clone)]
pub struct TabInfo {
    pub label: SharedString,
    pub title_colour: Rgba,
    pub dot_colour: Option<Rgba>,
    /// Whether that dot fades in and out. A conversation that is working or wants the reader is
    /// the only thing that asks for it — a terminal's running dot and a file's dirty dot are
    /// states, not activity, and `false` is what leaves them still.
    pub dot_pulse: bool,
    /// A chat tab's own mark, drawn as the hexagon [`skin`] wears in place of [`Self::dot_colour`]
    /// (T-99/T-102) — the lifecycle and activity pair the agents column's tab reads off the same
    /// vocabulary. `None` for every other kind, and for a chat tab attached to nothing: a plain
    /// dot answers "is something going on", which a terminal or a log tab still needs; a
    /// conversation's tab answers the richer question the hexagon was built for instead.
    pub dot_status: Option<crate::state::status::Status>,
    pub temporary: bool,
    /// The untruncated title, shown on hover when [`Self::label`] is a trimmed version of it.
    pub tooltip: Option<SharedString>,
    /// How many bookmarks the file holds, so a tab says so while their lines are off screen.
    /// Zero everywhere else, and zero is drawn as nothing.
    pub bookmarks: usize,
    /// Protected from close. Drawn as a small glyph before the label; `false` for every kind that
    /// offers no pin at all.
    pub pinned: bool,
    /// A glyph drawn before the label: the browser's tab, the tab of a space and the tabs of the
    /// Kubiq agent have one.
    pub icon: Option<gpui_component::Icon>,
    /// The mode on screen and every tab of its rail entry, in order (`D316`). The strip draws one
    /// tab for each: this panel's own for the mode on screen, and a press on another goes to that
    /// mode. `None` for every kind but the centre, and for a mode that shares its entry with none.
    pub mode_tabs: Option<(RailMode, Vec<RailMode>)>,
}

impl Default for TabInfo {
    fn default() -> Self {
        Self {
            label: SharedString::default(),
            title_colour: theme::text(),
            dot_colour: None,
            dot_pulse: false,
            dot_status: None,
            temporary: false,
            tooltip: None,
            bookmarks: 0,
            pinned: false,
            icon: None,
            mode_tabs: None,
        }
    }
}

impl BasePanel for WorkbenchPanel {
    fn panel_name(&self) -> &'static str {
        self.kind.name()
    }

    /// A panel that has nothing to show is hidden rather than removed: it keeps its place in the
    /// tree and its tab slot, and comes back where it was left. What decides it is
    /// [`crate::state::dock::PanelKind`]'s own rule, applied by the window — see the field.
    fn visible(&self, _: &App) -> bool {
        self.visible
    }

    /// Pinned is what suppresses a tab's × — the pin is read through the weak `app` handle, the
    /// way an overridden label is, since it is a fact this panel does not keep itself.
    fn closable(&self, cx: &App) -> bool {
        let held = self.app.upgrade().is_some_and(|app| {
            let app = app.read(cx);
            let fixed = |key: &str| !crate::ui::spaces::docks::closable(app, key, cx);
            app.tab_pinned(&self.kind, cx) || self.kind.ext_key().is_some_and(fixed)
        });
        self.kind.closable() && !held
    }

    /// The dock is where focus is decided, and `AppState` learns it from here rather than the other
    /// way round. A terminal panel becoming the displayed tab is what sends `Focus`; any other
    /// panel becoming it clears the focused pane, so no pane receives keystrokes.
    /// **The answer waits a turn, for the reason [`BasePanel::on_removed`] does.**
    ///
    /// This arrives while the dock is reconciling, which is *inside this panel's own update*. What
    /// the window does about it ends in writing the arrangement down, and writing it down reads
    /// every panel in the tree — including this one, which is still leased. Doing it here is
    /// therefore not a race but a certainty, so it is deferred to after the lease has ended.
    fn set_active(&mut self, active: bool, _window: &mut Window, cx: &mut Context<Self>) {
        if !active {
            return;
        }
        let kind = self.kind.clone();
        let app = self.app.clone();
        cx.defer(move |cx| {
            _ = app.update(cx, |app, cx| {
                app.panel_displayed(kind, cx);
            });
        });
    }

    fn on_added_to(&mut self, _: WeakEntity<TabGroup>, _: &mut Window, _: &mut Context<Self>) {
        self.attached = true;
    }

    /// **Closing a terminal or chat panel does what the settings say the × means, closing a file
    /// panel closes its tab, and being displaced does neither.**
    ///
    /// The × has two honest readings — take the tab away, or end what it was looking at — and
    /// `UiSettings::terminal_close`, `agent_terminal_close` and `agent_chat_close` are where the
    /// user says which. `Hide` is what this always did.
    ///
    /// `Close` is the destructive one, and the two kinds do not treat it alike. A terminal's takes
    /// effect: the pane is the harness, ending it is what the setting says, and it is a gesture
    /// the user asked to mean that. A chat tab's asks first, through the conversation's own Delete
    /// confirm — **a transcript is never deleted unasked**, because the conversation is the host's
    /// and outlives every view of it, this one included.
    ///
    /// The three settings are told apart by `AppState::pane_is_agent`, which matches the pane's
    /// resolved `agent_type` against the harness catalogue the host sent — a plain shell's is a
    /// program name and matches nothing.
    ///
    /// The library reports both the same way: a panel is told it left the dock whether the user
    /// closed its tab or a whole arrangement was installed over it. The two have to be told apart,
    /// because one of them takes a harness off the screen. So the answer waits a turn — a
    /// displaced panel is put back in the same edit, and hears [`BasePanel::on_added_to`] again
    /// before this runs.
    ///
    /// Waiting is also what makes it safe: this arrives while the dock is reconciling, which is
    /// inside the window's own update, and a pane's fate is the window's to decide.
    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.attached = false;
        let kind = self.kind.clone();
        if kind.pane().is_none()
            && kind.tab_key().is_none()
            && kind.kb_key().is_none()
            && kind.db_key().is_none()
            && kind.store_key().is_none()
            && kind.api_key().is_none()
            && kind.browser_key().is_none()
            && kind.chat_id().is_none()
            && kind.ext_key().is_none()
            && kind.work_key().is_none()
        {
            return;
        }
        let app = self.app.clone();
        let panel = cx.weak_entity();
        cx.defer(move |cx| {
            // Two ways this is not a close: the panel was displaced and put back in the same edit,
            // and the window took it out on purpose and kept the entity (`WorkbenchPanel::displace`).
            // The flag is taken rather than read, so it answers once and only for this removal —
            // and taken unconditionally, because a `||` that short-circuited on `attached` would
            // leave it set for the next one.
            let closed = panel
                .update(cx, |panel, _| {
                    let displaced = std::mem::take(&mut panel.displaced);
                    !panel.attached && !displaced
                })
                .unwrap_or(false);
            if !closed {
                return;
            }
            // Every arm calls `AppState` directly. This already runs inside `app.update`, so
            // reaching for `close_panel` here — which takes a second lease to get at the dock —
            // would be a circular lease and a panic, not a close.
            _ = app.update(cx, |app, cx| match &kind {
                PanelKind::Terminal(pane_id) => {
                    let ui = &app.workbench.settings.ui;
                    let setting = if app.pane_is_agent(*pane_id) {
                        ui.agent_terminal_close
                    } else {
                        ui.terminal_close
                    };
                    match setting {
                        // `close_pane` queues the `PanelEdit::Close` itself, so it is not preceded
                        // by a `detach_pane` that would queue a second one for the same panel.
                        TabClose::Close => app.close_pane(*pane_id, cx),
                        TabClose::Hide => app.detach_pane(*pane_id, cx),
                    }
                }
                PanelKind::Item(item) => {
                    // A closed tab forgets the facet it was on: reopened, it starts on its default.
                    app.item_facets.remove(item);
                    // A query file's SQL tab goes with it: what a store file holds is written
                    // first, and a store file's panel goes there too. A project file with unsaved
                    // changes asks first, and its SQL tab goes only if the close goes on.
                    match (item.is_doc(), item.is_store_query()) {
                        (true, _) => app.closed_kb_panel(&item.tab, cx),
                        (false, true) => app.closed_query_item(item, cx),
                        (false, false) => app.closed_project_item(item, cx),
                    }
                }
                PanelKind::DbItem(_)
                | PanelKind::DbSql(_)
                | PanelKind::DbAdmin(_)
                | PanelKind::DbPlan(_)
                | PanelKind::DbDocs(_) => app.closed_db_panel(&kind, cx),
                PanelKind::StoreListing(_) | PanelKind::StorePreview(_) => {
                    app.closed_store_panel(&kind, cx)
                }
                PanelKind::ApiRequest(_) => app.closed_api_panel(&kind, cx),
                PanelKind::Browser(_) => app.closed_browser_panel(&kind, cx),
                PanelKind::Extension(_) => app.closed_ext_panel(&kind, cx),
                PanelKind::Work(_) => app.closed_work_panel(&kind, cx),
                PanelKind::Chat(id) => {
                    // The agent has to be read before the tab goes: `closed_chat_tab` takes the
                    // tab out of the project, and the attachment goes with it.
                    let agent = (app.workbench.settings.ui.agent_chat_close == TabClose::Close)
                        .then(|| app.chat_tab_agent(*id, cx))
                        .flatten();
                    app.closed_chat_tab(*id, cx);
                    if let Some(agent) = agent {
                        app.workbench.confirm_end_conversation = Some(agent);
                        cx.notify();
                    }
                }
                _ => {}
            });
        });
    }

    /// What a saved layout carries for this panel: **what it is looking at, never what it drew.**
    ///
    /// Two panels write more than their name, because their name is the same for every one of
    /// them. A file writes its tab key — and only that, never the view mode it was left in
    /// (T-202, see [`file_payload`]); a terminal writes its pane's id, which is what lets the
    /// arrangement put a pane back where the user left it when the window still holds it. Never a
    /// parsed scene, a computed diff or a rendered diagram: those are functions of bytes the host
    /// will send again.
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.kind.name());
        if let Some(key) = self
            .kind
            .tab_key()
            .or_else(|| self.kind.kb_key())
            .or_else(|| {
                self.kind
                    .item_key()
                    .filter(|item| item.is_store_query())
                    .map(|item| item.tab.as_str())
            })
            .or_else(|| self.kind.db_key())
            .or_else(|| self.kind.store_key())
            .or_else(|| self.kind.api_key())
            .or_else(|| self.kind.board_key())
            .or_else(|| self.kind.work_key())
            .or_else(|| self.kind.ext_key())
            .or_else(|| self.kind.browser_key())
        {
            state.info = PanelInfo::panel(file_payload(key));
        }
        // A tab that reads from another workspace keeps that workspace (§11).
        if let Some(item) = self.kind.item_key().filter(|item| item.is_foreign()) {
            state.info = PanelInfo::panel(item_payload(item));
        }
        if let Some(pane_id) = self.kind.pane() {
            state.info = PanelInfo::panel(pane_payload(pane_id));
        }
        if let Some(id) = self.kind.chat_id() {
            state.info = PanelInfo::panel(chat_payload(id));
        }
        if let Some(task_id) = self.kind.mission_id() {
            state.info = PanelInfo::panel(mission_payload(task_id));
        }
        state
    }
}

impl Panel for WorkbenchPanel {
    fn title(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let TabInfo { label, .. } = self.tab(cx);
        div().child(label)
    }

    /// The dock's own padding would inset the coloured left edge every surface is identified by,
    /// which `D18` says has to sit on the boundary. Every panel here draws its own frame.
    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl EventEmitter<PanelEvent> for WorkbenchPanel {}

impl Focusable for WorkbenchPanel {
    /// A terminal panel's keyboard *is* its emulator's, so focusing the panel puts keystrokes on
    /// the harness with nothing in between. Every other panel answers with its own handle, which
    /// is how "when the focused panel is not a terminal, no pane holds the keyboard" is true by
    /// construction rather than by a rule someone has to remember.
    ///
    /// Never reads `AppState`: the dock asks this from inside the window's own update.
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.terminal_focus
            .clone()
            .unwrap_or_else(|| self.focus_handle.clone())
    }
}

impl Render for WorkbenchPanel {
    /// **The panel renders by updating `AppState` from inside its own render**, which is sound
    /// because a child view's render runs in the layout pass, after the parent's has returned: the
    /// state is not leased at this point. That is what lets every area module keep the
    /// `fn(&AppState, &mut Context<AppState>)` signature it already has — the adapter is a
    /// `match`, and nothing under `ui/` was rewritten to become a panel.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kind = self.kind.clone();
        self.app
            .update(cx, |app, cx| match &kind {
                // A board tab draws its own board; the default board is the centre's.
                PanelKind::Board(key) => crate::state::board::with_view_board(
                    kubiq_proto::work::BoardId(key.clone()),
                    || body(&kind, app, window, cx),
                ),
                PanelKind::Centre if app.workbench.rail_mode == crate::state::RailMode::TASKS => {
                    crate::state::board::with_view_board(
                        kubiq_proto::work::BoardId::DEFAULT,
                        || body(&kind, app, window, cx),
                    )
                }
                _ => body(&kind, app, window, cx),
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}

/// One panel's body, drawn by the area module that already owned it.
///
/// Every arm is a call into `ui/` with the signature those modules already have, which is what
/// makes the adapter a `match` rather than a rewrite.
fn body(
    kind: &PanelKind,
    app: &AppState,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    match kind {
        PanelKind::Terminal(pane_id) => terminal::pane(app, *pane_id, cx),
        PanelKind::Logs => logs::render(app, window, cx),
        PanelKind::Search => search::render(app, window, cx),
        PanelKind::References => references::render(app, window, cx),
        PanelKind::Outline => outline::render(app, window, cx),
        PanelKind::Tests => crate::ui::tests::explorer(app, window, cx),
        PanelKind::TestResults => crate::ui::tests::results(app, window, cx),
        PanelKind::Discovery => crate::ui::discovery::view(app, window, cx),
        PanelKind::Explorer => explorer::render_sections(app, window, cx),
        PanelKind::Chat(id) => {
            chat::render(app, crate::state::ChatHost::Tab(*id), window, cx).into_any_element()
        }
        PanelKind::Centre => drop_target(centre(app, window, cx), cx),
        // Every item tab — a file or a document — draws its facets (`ui::item`).
        PanelKind::Item(item) => drop_target(item::render(app, item, window, cx), cx),
        PanelKind::GitRefs => git::refs::render(app, window, cx).into_any_element(),
        PanelKind::GitChanges => git::changes::render(app, window, cx).into_any_element(),
        PanelKind::GitHistory => git::history::render(app, window, cx).into_any_element(),
        PanelKind::GitDiff => git::diff::render(app, cx).into_any_element(),
        PanelKind::DbItem(key) => db::item::render(app, key, window, cx),
        PanelKind::DbSql(key) => db::sql::render(app, key, cx),
        PanelKind::DbAdmin(key) => db::admin::render(app, key, window, cx),
        PanelKind::DbPlan(key) => db::analyzer::render(app, key, window, cx),
        PanelKind::DbDocs(key) => db::docs::render(app, key, window, cx),
        PanelKind::DbJobs => db::jobs::render(app, window, cx),
        PanelKind::StoreListing(key) => crate::ui::store::listing::render(app, key, window, cx),
        PanelKind::StorePreview(key) => crate::ui::store::preview::render(app, key, cx),
        PanelKind::ApiRequest(key) => crate::ui::api::tab::render(app, key, window, cx),
        PanelKind::Browser(key) => browser::render(app, key, window, cx),
        PanelKind::Task => {
            crate::ui::items::side(app, window, cx).unwrap_or_else(|| board::panel(app, window, cx))
        }
        PanelKind::Work(key) => crate::ui::items::render(app, key, window, cx),
        PanelKind::Board(_) => drop_target(centre(app, window, cx), cx),
        PanelKind::AgentsExplorer => agents::sidebar::render(app, cx).into_any_element(),
        PanelKind::KubiqAgent => crate::ui::stats::kubiq_agent::render(app, window, cx),
        PanelKind::Mission(task_id) => mission::render(app, *task_id, window, cx),
        PanelKind::MissionView(task_id) => mission::full::tab(app, *task_id, window, cx),
        PanelKind::Help => help::render(app, window, cx),
        PanelKind::Extension(key) => match crate::ext::panel::spec(key) {
            Some(spec) => (spec.render)(app, key, window, cx),
            None => gpui::div().into_any_element(),
        },
    }
}

/// Catch a file or folder dropped from outside the app onto the centre panel or a file tab.
///
/// Only these two: the explorer, the chat and the terminal are sibling panels with their own drop
/// behaviour (move/copy, an attachment), and wrapping them here too would make both gestures
/// half-happen underneath whichever one the drop actually lands on.
fn drop_target(body: AnyElement, cx: &mut Context<AppState>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .size_full()
        .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
            this.deliver_paths(paths.paths(), cx);
            cx.stop_propagation();
        }))
        .drag_over::<ExternalPaths>(|style, _, _, _| style.bg(theme::accent_soft()))
        .child(body)
        .into_any_element()
}

/// The centre region's one panel. Which screen it is is the rail's answer, which is what the rail
/// has always decided; what has changed is that the screen is now a panel like any other.
fn centre(app: &AppState, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let wb = &app.workbench;
    let has_project = app.project(cx).is_some();

    let mode = wb.rail_mode;
    let Some(spec) = mode.spec() else {
        // Nothing is registered under the mode the window is standing in — a second edition
        // removed it while a blob still named it. The empty page says so rather than a blank.
        return not_built(mode);
    };

    // The three questions the old match asked, in the order it asked them. A mode that is about
    // the application rather than about a project answers whether or not one is open: the sink
    // draws its own fixtures, and Control reports on the host, which is running either way. Every
    // other mode is a project's, as the rail says by putting it under `PROJECT`, and with none
    // open there is no work to draw — so it says what the editor says.
    if spec.needs_project && !has_project {
        return empty::no_project(cx);
    }
    match spec.centre {
        Some(centre) => centre(app, window, cx),
        None => not_built(mode),
    }
}

/// A rail mode with no screen behind it. A stated gap, not an error state.
fn not_built(mode: RailMode) -> AnyElement {
    empty::empty_page(
        mode.label(),
        mode.note(),
        rail::mode_icon(mode),
        Some(empty::not_built()),
    )
    .into_any_element()
}

// ── Building the arrangement ────────────────────────────────────────

/// The arrangement a window opens in, and the one a discarded layout falls back to: the explorer
/// on the left border, the chat on the right, the centre above an empty bottom region.
///
/// **Nothing is in the bottom region and it opens closed.** A pane exists because the coordinator
/// says it does, so its panel arrives with `WorkspaceSpawned`; the console is opened from the
/// new-pane control's menu. What the region gives a fresh window is its size and its strip, so
/// there is somewhere for the first of either to land.
pub fn default_layout(
    dock: &Entity<DockArea>,
    panel: &mut impl FnMut(PanelKind, &mut App) -> Option<Entity<WorkbenchPanel>>,
    window: &mut Window,
    cx: &mut App,
    rail_mode: RailMode,
) {
    // The mode's own, or the IDE's (`D184`). This used to be a `_ =>` arm, which is exactly the
    // shape that gives a contributed mode a plausible-looking wrong default rather than an error:
    // `None` on the spec now *says* "the IDE's" instead of falling into it.
    let layout = rail_mode
        .spec()
        .and_then(|spec| spec.default_layout)
        .unwrap_or(default_ide_layout);
    layout(dock, panel, window, cx);
}

/// Default layout for IDE mode: explorer on the left, centre in the middle, the right region
/// empty and shut until a persistent agent or the user asks for a chat.
pub(crate) fn default_ide_layout(
    dock: &Entity<DockArea>,
    panel: &mut dyn FnMut(PanelKind, &mut App) -> Option<Entity<WorkbenchPanel>>,
    window: &mut Window,
    cx: &mut App,
) {
    // **No chat tab is minted here.** The right region opens empty, the way the bottom does: a
    // scaffold tab would be an agent panel attached to nothing, in a region nobody asked to see,
    // and `AppState::sync_chat_panels` would only swap it for the project's own empty tab. What
    // puts a chat on screen is an attachment or the user — see `AppState::settle_panels`.
    //
    // Only a terminal is ever refused, and neither of these is one.
    let (Some(explorer), Some(centre)) =
        (panel(PanelKind::Explorer, cx), panel(PanelKind::Centre, cx))
    else {
        return;
    };
    let explorer = WorkbenchPanel::handle(&explorer);
    let centre = WorkbenchPanel::handle(&centre);

    dock.update(cx, |dock, cx| {
        dock.set_center(DockLayout::tabs().panel_view(centre, cx), window, cx);
        install(
            dock,
            Region::Left,
            DockLayout::tabs().panel_view(explorer, cx),
            px(theme::explorer_width()),
            window,
            cx,
        );
        install(
            dock,
            Region::Right,
            DockLayout::tabs(),
            px(theme::chat_width()),
            window,
            cx,
        );
        install(
            dock,
            Region::Bottom,
            DockLayout::tabs(),
            px(theme::dock_height()),
            window,
            cx,
        );
        // The right region holds the chats and opens only when a persistent agent claims a tab,
        // or when the user asks. The bottom is empty until a pane lands. Both start put away,
        // and both start empty.
        for region in [Region::Right, Region::Bottom] {
            if dock.is_dock_open(placement_of(region)) {
                dock.toggle_dock(placement_of(region), window, cx);
            }
        }
    });
}

/// Default layout for Git mode: refs on the left, changes on the right, the commit list in the
/// centre. The pane region stays empty and closed.
pub(crate) fn default_git_layout(
    dock: &Entity<DockArea>,
    panel: &mut dyn FnMut(PanelKind, &mut App) -> Option<Entity<WorkbenchPanel>>,
    window: &mut Window,
    cx: &mut App,
) {
    let (Some(refs), Some(history), Some(changes)) = (
        panel(PanelKind::GitRefs, cx),
        panel(PanelKind::GitHistory, cx),
        panel(PanelKind::GitChanges, cx),
    ) else {
        return;
    };
    let refs = WorkbenchPanel::handle(&refs);
    let history = WorkbenchPanel::handle(&history);
    let changes = WorkbenchPanel::handle(&changes);

    dock.update(cx, |dock, cx| {
        dock.set_center(DockLayout::tabs().panel_view(history, cx), window, cx);
        install(
            dock,
            Region::Left,
            DockLayout::tabs().panel_view(refs, cx),
            px(SIDEBAR_WIDTH),
            window,
            cx,
        );
        install(
            dock,
            Region::Right,
            DockLayout::tabs().panel_view(changes, cx),
            px(CHANGES_WIDTH),
            window,
            cx,
        );
        install(
            dock,
            Region::Bottom,
            DockLayout::tabs(),
            px(theme::dock_height()),
            window,
            cx,
        );
        if dock.is_dock_open(placement_of(Region::Bottom)) {
            dock.toggle_dock(placement_of(Region::Bottom), window, cx);
        }
    });
}

/// Default layout for KB mode: the documents explorer on the left, the document in the centre.
///
/// One side rather than Git's two: the knowledge base has an explorer and a reading area, and
/// nothing a third region would hold. The right and the bottom are installed all the same, so the
/// sizes are there when a panel is dragged into one, and both start shut.
pub(crate) fn default_kb_layout(
    dock: &Entity<DockArea>,
    panel: &mut dyn FnMut(PanelKind, &mut App) -> Option<Entity<WorkbenchPanel>>,
    window: &mut Window,
    cx: &mut App,
) {
    let (Some(explorer), Some(centre)) =
        (panel(PanelKind::Explorer, cx), panel(PanelKind::Centre, cx))
    else {
        return;
    };
    let explorer = WorkbenchPanel::handle(&explorer);
    let centre = WorkbenchPanel::handle(&centre);

    dock.update(cx, |dock, cx| {
        dock.set_center(DockLayout::tabs().panel_view(centre, cx), window, cx);
        install(
            dock,
            Region::Left,
            DockLayout::tabs().panel_view(explorer, cx),
            px(theme::explorer_width()),
            window,
            cx,
        );
        install(
            dock,
            Region::Right,
            DockLayout::tabs(),
            px(theme::chat_width()),
            window,
            cx,
        );
        install(
            dock,
            Region::Bottom,
            DockLayout::tabs(),
            px(theme::dock_height()),
            window,
            cx,
        );
        for region in [Region::Right, Region::Bottom] {
            if dock.is_dock_open(placement_of(region)) {
                dock.toggle_dock(placement_of(region), window, cx);
            }
        }
    });
}

/// Default layout for DB mode: the databases explorer on the left, the "no table open" page in the
/// centre until a table opens, an empty right, and an empty bottom the first SQL tab lands in.
/// Both start shut, as KB's do.
pub(crate) fn default_db_layout(
    dock: &Entity<DockArea>,
    panel: &mut dyn FnMut(PanelKind, &mut App) -> Option<Entity<WorkbenchPanel>>,
    window: &mut Window,
    cx: &mut App,
) {
    let (Some(explorer), Some(centre)) =
        (panel(PanelKind::Explorer, cx), panel(PanelKind::Centre, cx))
    else {
        return;
    };
    let explorer = WorkbenchPanel::handle(&explorer);
    let centre = WorkbenchPanel::handle(&centre);

    dock.update(cx, |dock, cx| {
        dock.set_center(DockLayout::tabs().panel_view(centre, cx), window, cx);
        install(
            dock,
            Region::Left,
            DockLayout::tabs().panel_view(explorer, cx),
            px(theme::explorer_width()),
            window,
            cx,
        );
        install(
            dock,
            Region::Right,
            DockLayout::tabs(),
            px(theme::chat_width()),
            window,
            cx,
        );
        install(
            dock,
            Region::Bottom,
            DockLayout::tabs(),
            px(theme::dock_height()),
            window,
            cx,
        );
        for region in [Region::Right, Region::Bottom] {
            if dock.is_dock_open(placement_of(region)) {
                dock.toggle_dock(placement_of(region), window, cx);
            }
        }
    });
}

/// One edge region, at the size the theme calls its default. Every region collapses, because a
/// region the user cannot put away is a frame again.
fn install(
    dock: &mut DockArea,
    region: Region,
    layout: DockLayout,
    size: Pixels,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    let placement = placement_of(region);
    dock.set_dock(placement, layout, window, cx);
    dock.set_dock_size(placement, size, window, cx);
    dock.set_dock_collapsible(placement, true, window, cx);
}

/// Whether the dock's tree already holds a panel. What stops a file panel restored from a saved
/// arrangement being added a second time by the queued edit that also asked for it.
pub fn holds(dock: &Entity<DockArea>, panel: &Entity<WorkbenchPanel>, cx: &App) -> bool {
    let id = PanelId::from(panel.entity_id());
    let dock = dock.read(cx);
    [Region::Centre, Region::Left, Region::Right, Region::Bottom]
        .into_iter()
        .any(|region| {
            dock.layout(placement_of(region))
                .is_some_and(|tree| tree.panels().any(|panel| panel == id))
        })
}

/// Whether a panel is one the user can actually see right now.
///
/// The mirror of [`reveal`]: the same walk of the tree, asked rather than acted on, which is why it
/// lives beside it. Holding a panel is not the same as showing it, and three things take one off
/// the screen without taking it out of the arrangement — the edge region put away, a sibling tab
/// displayed in its place, and the panel's own rule saying the current mode does not draw it. A
/// caller that wants "visible" has to rule out all three, so this rules out all three.
pub fn on_screen(dock: &Entity<DockArea>, panel: &Entity<WorkbenchPanel>, cx: &App) -> bool {
    if !panel.read(cx).visible {
        return false;
    }
    let id = PanelId::from(panel.entity_id());
    let dock = dock.read(cx);
    [Region::Bottom, Region::Left, Region::Right, Region::Centre]
        .into_iter()
        .find_map(|region| {
            let placement = placement_of(region);
            let tree = dock.layout(placement)?;
            let node = tree.find_panel_node(id)?;
            // The centre is the one region that cannot be put away.
            if region != Region::Centre && !dock.is_dock_open(placement) {
                return Some(false);
            }
            let found = tree.find_node(node)?;
            let PaneRef::Tabs { panels, active_ix } = found.kind() else {
                return Some(false);
            };
            Some(panels.iter().position(|panel| *panel == id) == Some(active_ix))
        })
        // A panel the tree does not hold at all is not on screen.
        .unwrap_or(false)
}

/// Put a panel in a region, joining the group that is already there.
pub fn add(
    dock: &Entity<DockArea>,
    panel: &Entity<WorkbenchPanel>,
    region: Region,
    window: &mut Window,
    cx: &mut App,
) {
    let handle = WorkbenchPanel::handle(panel);
    dock.update(cx, |dock, cx| {
        dock.add_panel_view(handle, placement_of(region), None, window, cx);
    });
}

/// Bring a panel that is already in the arrangement back on screen.
///
/// The console is not closable — it keeps its place in the tree — so "show me the console" is a
/// reveal rather than an add: whichever region holds it is brought back if it was put away, and its
/// tab is made the one its group displays. A panel the tree does not hold is put in its home region
/// first, which is what makes this safe to call for a panel that has never been installed.
pub fn reveal(
    dock: &Entity<DockArea>,
    panel: &Entity<WorkbenchPanel>,
    home: Region,
    window: &mut Window,
    cx: &mut App,
) {
    if !holds(dock, panel, cx) {
        add(dock, panel, home, window, cx);
    }
    let id = PanelId::from(panel.entity_id());
    dock.update(cx, |dock, cx| {
        let found = [Region::Bottom, Region::Left, Region::Right, Region::Centre]
            .into_iter()
            .find_map(|region| {
                dock.layout(placement_of(region))
                    .and_then(|tree| tree.find_panel_node(id))
                    .map(|node| (region, node))
            });
        let Some((region, node)) = found else { return };
        // The centre is not a region that can be put away, so only an edge is ever brought back.
        let placement = placement_of(region);
        if region != Region::Centre && !dock.is_dock_open(placement) {
            dock.toggle_dock(placement, window, cx);
        }
        // Where the panel already sits in its group. Activating it must not move it: a reveal is
        // "show me this tab", and a tab that jumped to the end of the strip every time it was
        // picked would reorder the arrangement behind the user's back.
        let at = dock
            .layout(placement)
            .and_then(|tree| tree.find_node(node))
            .and_then(|found| match found.kind() {
                PaneRef::Tabs { panels, active_ix } => panels
                    .iter()
                    .position(|panel| *panel == id)
                    .map(|ix| (ix, active_ix)),
                _ => None,
            });
        match at {
            // Already the tab its group displays: the region above is all this had to do.
            Some((ix, active)) if ix == active => {}
            // Reinserted at the index it already holds, which leaves the strip's order untouched —
            // and its group has at least two tabs here, so the detach cannot prune the node.
            Some((ix, _)) => dock.move_panel(
                id,
                InsertTarget::Tabs {
                    node,
                    ix: Some(ix),
                    activate: true,
                },
                window,
                cx,
            ),
            None => {}
        }
    });
}

/// The panel each tab group displays, across the whole arrangement.
///
/// Taken after a restore and before leftovers are added, so [`reselect`] can put the selection
/// the saved layout named back where an added tab took it.
pub fn displayed(dock: &Entity<DockArea>, cx: &App) -> Vec<PanelId> {
    let dock = dock.read(cx);
    let mut shown = Vec::new();
    for region in [Region::Centre, Region::Left, Region::Right, Region::Bottom] {
        let Some(tree) = dock.layout(placement_of(region)) else {
            continue;
        };
        for id in tree.panels() {
            let Some(node) = tree.find_panel_node(id) else {
                continue;
            };
            if let Some(PaneRef::Tabs { panels, active_ix }) =
                tree.find_node(node).map(|n| n.kind())
                && let Some(active) = panels.get(active_ix)
                && !shown.contains(active)
            {
                shown.push(*active);
            }
        }
    }
    shown
}

/// Every tab group in the arrangement, with its region and its panels in tab order. The centre's
/// groups come first, then the left, right and bottom regions'.
pub fn groups(
    dock: &Entity<DockArea>,
    cx: &App,
) -> Vec<(Region, gpui_component::dock::NodeId, Vec<PanelId>)> {
    let dock = dock.read(cx);
    let mut out = Vec::new();
    for region in [Region::Centre, Region::Left, Region::Right, Region::Bottom] {
        let Some(tree) = dock.layout(placement_of(region)) else {
            continue;
        };
        tree.root().walk(&mut |node| {
            if let PaneRef::Tabs { panels, .. } = node.kind() {
                out.push((region, node.id(), panels.to_vec()));
            }
        });
    }
    out
}

/// Make each panel in `shown` the one its group displays again, leaving the strip's order alone.
/// The same reinsert-at-the-same-index move [`reveal`] uses.
pub fn reselect(dock: &Entity<DockArea>, shown: &[PanelId], window: &mut Window, cx: &mut App) {
    dock.update(cx, |dock, cx| {
        for id in shown {
            let found = [Region::Centre, Region::Left, Region::Right, Region::Bottom]
                .into_iter()
                .find_map(|region| {
                    let tree = dock.layout(placement_of(region))?;
                    let node = tree.find_panel_node(*id)?;
                    match tree.find_node(node)?.kind() {
                        PaneRef::Tabs { panels, active_ix } => panels
                            .iter()
                            .position(|panel| panel == id)
                            .filter(|ix| *ix != active_ix)
                            .map(|ix| (node, ix)),
                        _ => None,
                    }
                });
            if let Some((node, ix)) = found {
                dock.move_panel(
                    *id,
                    InsertTarget::Tabs {
                        node,
                        ix: Some(ix),
                        activate: true,
                    },
                    window,
                    cx,
                );
            }
        }
    });
}

/// Take a panel out of the dock for good. Only a terminal and a file ever leave — every other panel
/// is hidden instead, which is what keeps its place in the tree.
pub fn remove(
    dock: &Entity<DockArea>,
    panel: &Entity<WorkbenchPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    dock.update(cx, |dock, cx| {
        dock.remove_panel(panel.clone(), window, cx);
    });
}

/// Close a panel from its own tab, going round the group that holds it.
///
/// **The library refuses to take the last panel out of a region**, so that a dock can never be
/// emptied. Kubiq wants the opposite: an emptied region collapses (`AppState::hide_emptied_regions`)
/// and comes back with a fresh panel in it, so a last terminal, chat, file or console is as
/// closable as any other. The panel's own [`PanelKind::closable`] is still the whole of the policy;
/// this only avoids asking [`TabGroup`] for permission it would refuse.
pub fn close_panel(panel: &Entity<WorkbenchPanel>, window: &mut Window, cx: &mut App) {
    let app = panel.read(cx).app.clone();
    let panel = panel.clone();
    _ = app.update(cx, |app, cx| {
        let dock = app.dock().clone();
        remove(&dock, &panel, window, cx);
    });
}

// ── The placement policy ────────────────────────────────────────────

/// Put back any panel that has landed in a region its class forbids.
///
/// The library's drop is region-blind — a group offers a drop or it does not — so the policy is
/// applied where the arrangement is known rather than where the pointer is: an Edge panel dropped
/// in the centre is moved back to its home border on the same edit, and the drop reads as refused.
/// Answered as a `bool` so a caller knows whether the layout it was about to write down is the one
/// still on screen.
pub fn enforce_placement(
    dock: &Entity<DockArea>,
    kind_of: &impl Fn(PanelId) -> Option<PanelKind>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let mut strays: Vec<(PanelId, Region)> = Vec::new();

    dock.update(cx, |dock, _| {
        for region in [Region::Centre, Region::Left, Region::Right, Region::Bottom] {
            let Some(tree) = dock.layout(placement_of(region)) else {
                continue;
            };
            for panel in tree.panels() {
                let Some(kind) = kind_of(panel) else { continue };
                if !kind.class().allows(region) {
                    strays.push((panel, kind.home()));
                }
            }
        }
    });

    if strays.is_empty() {
        return false;
    }

    for (panel, home) in strays {
        let target = dock.update(cx, |dock, _| first_group(dock, home));
        let Some(node) = target else { continue };
        dock.update(cx, |dock, cx| {
            dock.move_panel(
                panel,
                InsertTarget::Tabs {
                    node,
                    ix: None,
                    activate: true,
                },
                window,
                cx,
            );
        });
    }
    true
}

/// The first tab group in a region, which is where a panel put back in it goes.
fn first_group(dock: &DockArea, region: Region) -> Option<gpui_component::dock::NodeId> {
    let tree = dock.layout(placement_of(region))?;
    let mut found = None;
    tree.root().walk(&mut |node| {
        if found.is_none() && matches!(node.kind(), PaneRef::Tabs { .. }) {
            found = Some(node.id());
        }
    });
    found
}

// ── Persistence ─────────────────────────────────────────────────────

/// Rebuild a saved arrangement, or answer `false` for one this build cannot use.
///
/// Two rules from the proposal are enforced here rather than described. **A stale version is
/// discarded whole** for the default arrangement, because a half-applied layout is worse than none.
/// And **layout persists; harnesses do not** — a saved terminal leaf is dropped and the tree
/// normalises around the gap, so a window reopens with its side panels, its console and its open
/// files where they were, and no terminals. Restoring those is `Q1`.
pub fn restore(
    dock: &Entity<DockArea>,
    saved: &serde_json::Value,
    panel: &mut impl FnMut(PanelKind, &mut App) -> Option<Entity<WorkbenchPanel>>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let Ok(mut state) =
        serde_json::from_value::<gpui_component::dock::DockAreaState>(saved.clone())
    else {
        tracing::debug!("discarding an unreadable dock layout");
        return false;
    };
    let mut seen = HashSet::new();
    drop_repeats(&mut state.center, &mut seen);
    for region in [
        &mut state.left_dock,
        &mut state.right_dock,
        &mut state.bottom_dock,
    ] {
        if let Some(dock) = region.as_mut() {
            let mut panel = dock.panel().clone();
            drop_repeats(&mut panel, &mut seen);
            *dock = gpui_component::dock::DockState::new(
                panel,
                dock.placement(),
                dock.size(),
                dock.open(),
            );
        }
    }
    if state.version != Some(LAYOUT_VERSION) {
        tracing::debug!(
            "discarding a dock layout written for version {:?}",
            state.version
        );
        return false;
    }

    let centre = rebuild(&state.center, panel, cx);
    let mut regions: Vec<(Region, DockLayout, Pixels, bool)> = Vec::new();
    for (saved, region) in [
        (&state.left_dock, Region::Left),
        (&state.right_dock, Region::Right),
        (&state.bottom_dock, Region::Bottom),
    ] {
        let Some(saved) = saved else { continue };
        // A region whose every panel was dropped is installed empty rather than left out. Leaving
        // it out kept whatever the mode before it had in that region on screen, under the incoming
        // mode's rail — and an empty region is a legal arrangement here: the pane region starts
        // that way, and its strip is where a pane is opened from.
        let layout = rebuild(saved.panel(), panel, cx).unwrap_or_else(DockLayout::tabs);
        regions.push((region, layout, saved.size(), saved.open()));
    }

    // A layout that rebuilt no centre is one whose every centre panel this build has lost. The
    // default is the honest answer, rather than a window with nothing in the middle.
    let Some(centre) = centre else { return false };

    dock.update(cx, |dock, cx| {
        dock.set_center(centre, window, cx);
        for (region, layout, size, open) in regions {
            install(dock, region, layout, size, window, cx);
            // The blob says whether the region was on screen. A region is forced to match — left
            // shut by the mode we sat in meanwhile, it is reopened here, and one that was shut is
            // shut again — because coming back to a mode must restore the whole arrangement, not
            // just the panels inside a region that already happened to be open.
            if open != dock.is_dock_open(placement_of(region)) {
                dock.toggle_dock(placement_of(region), window, cx);
            }
        }
    });
    true
}

/// Every panel a saved arrangement names that this build can read, in the order it names them.
pub fn kinds_in(saved: &serde_json::Value) -> Vec<PanelKind> {
    fn walk(state: &PanelState, out: &mut Vec<PanelKind>) {
        if let PanelInfo::Panel(_) = state.info
            && let Some(kind) = leaf(state)
        {
            out.push(kind);
        }
        for child in &state.children {
            walk(child, out);
        }
    }
    let Ok(state) = serde_json::from_value::<gpui_component::dock::DockAreaState>(saved.clone())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    walk(&state.center, &mut out);
    for region in [&state.left_dock, &state.right_dock, &state.bottom_dock]
        .into_iter()
        .flatten()
    {
        walk(region.panel(), &mut out);
    }
    out
}

/// One saved node as a layout this build can install.
///
/// Kubiq rebuilds the tree itself rather than through the library's global panel registry, because
/// a registered builder is handed the dock area and never the window's `AppState` — and every panel
/// here is a view of exactly one window's state. Nothing is lost by it: the names are Kubiq's own,
/// so nothing else can be in the file.
///
/// `None` means the node rebuilt to nothing — every panel under it was dropped — and the caller
/// leaves the slot out rather than installing an empty container.
fn rebuild(
    state: &PanelState,
    panel: &mut impl FnMut(PanelKind, &mut App) -> Option<Entity<WorkbenchPanel>>,
    cx: &mut App,
) -> Option<DockLayout> {
    match &state.info {
        PanelInfo::Stack { sizes, axis } => {
            let mut layout = match axis {
                0 => DockLayout::h_split(),
                _ => DockLayout::v_split(),
            };
            let mut any = false;
            for (ix, child) in state.children.iter().enumerate() {
                let Some(child) = rebuild(child, panel, cx) else {
                    continue;
                };
                any = true;
                layout = layout.child(child, sizes.get(ix).copied());
            }
            any.then_some(layout)
        }
        PanelInfo::Tabs { active_index } => {
            let mut layout = DockLayout::tabs();
            let mut count = 0;
            // The saved index counts every saved leaf, the dropped ones too. The selection is
            // the first kept tab at or after it, counted among the kept ones only: a dropped
            // terminal before the selected tab must not move the selection onto its neighbour.
            let mut active = None;
            for (saved_ix, child) in state.children.iter().enumerate() {
                // A leaf this build cannot rebuild — a terminal, always — is dropped.
                let Some(kind) = leaf(child) else {
                    continue;
                };
                // A panel the window will not supply — a terminal whose pane has gone — is dropped
                // the same way an unreadable leaf is.
                let Some(built) = panel(kind, cx) else {
                    continue;
                };
                layout = layout.panel_view(WorkbenchPanel::handle(&built), cx);
                if active.is_none() && saved_ix >= *active_index {
                    active = Some(count);
                }
                count += 1;
            }
            (count > 0).then(|| layout.active_index(active.unwrap_or(count - 1)))
        }
        // A bare leaf where a container belongs is read as a group of one, so a hand-edited file
        // cannot lose a panel.
        PanelInfo::Panel(_) => {
            let kind = leaf(state)?;
            let built = panel(kind, cx)?;
            Some(DockLayout::tabs().panel_view(WorkbenchPanel::handle(&built), cx))
        }
    }
}

/// One saved leaf as the kind it names.
///
/// Every panel but a keyed one is its name and nothing else. An item tab's name is the same for
/// all of them, so it is the payload beside it that says which tab it is — and *only* which tab: the view mode
/// the tab was left in is not in the payload and never rides a saved arrangement, because a
/// per-document view mode is memory-only (T-202). See [`file_payload`].
fn leaf(state: &PanelState) -> Option<PanelKind> {
    // A layout written before the `ubiq` → `kubiq` rename names its panels `ubiq.*`.
    let name = crate::ext::current_prefix(&state.panel_name);
    if name == PanelKind::TERMINAL {
        let PanelInfo::Panel(payload) = &state.info else {
            // A terminal panel from a build that wrote no payload names no pane.
            return None;
        };
        return pane_from_payload(payload);
    }
    if name == PanelKind::CHAT {
        let PanelInfo::Panel(payload) = &state.info else {
            // A chat panel from a build that wrote no payload names no tab.
            return None;
        };
        return chat_from_payload(payload);
    }
    if name == PanelKind::MISSION {
        let PanelInfo::Panel(payload) = &state.info else {
            // A mission panel from a build that wrote no payload names no mission.
            return None;
        };
        return mission_from_payload(payload);
    }
    if name == PanelKind::MISSION_VIEW {
        let PanelInfo::Panel(payload) = &state.info else {
            return None;
        };
        // The same payload, rebuilt into the other shape — which one it is is the name's answer.
        return mission_from_payload(payload)
            .and_then(|kind| kind.mission_id().map(PanelKind::MissionView));
    }
    // A browser tab's key is of this process. The window keeps the leaf only while the project
    // holds the tab (`AppState::belongs_here`), so a tab keeps its place through a switch and is
    // dropped after a restart. A layout from before the payload names no tab.
    // A storage listing rebuilds from its key; the window lists it again (`AppState::restore_store_listings`).
    // A document tab rebuilds from its key; the window runs its first page again
    // (`AppState::restore_db_docs`).
    if name == PanelKind::DB_DOCS {
        let PanelInfo::Panel(payload) = &state.info else {
            return None;
        };
        return key_from_payload(payload).map(PanelKind::DbDocs);
    }
    if name == PanelKind::STORE_LISTING {
        let PanelInfo::Panel(payload) = &state.info else {
            return None;
        };
        return key_from_payload(payload).map(PanelKind::StoreListing);
    }
    if name == PanelKind::STORE_PREVIEW {
        let PanelInfo::Panel(payload) = &state.info else {
            return None;
        };
        return key_from_payload(payload).map(PanelKind::StorePreview);
    }
    if name == PanelKind::API_REQUEST {
        let PanelInfo::Panel(payload) = &state.info else {
            return None;
        };
        return key_from_payload(payload).map(PanelKind::ApiRequest);
    }
    if name == PanelKind::BROWSER {
        let PanelInfo::Panel(payload) = &state.info else {
            return None;
        };
        return key_from_payload(payload).map(PanelKind::Browser);
    }
    if name == PanelKind::WORK {
        let PanelInfo::Panel(payload) = &state.info else {
            return None;
        };
        return key_from_payload(payload).map(PanelKind::Work);
    }
    // An edition's panel rebuilds from its key, and only while this build has its spec. Whether it
    // was opened here in this process is the window's to say (`AppState::belongs_here`).
    if name == PanelKind::EXTENSION {
        let PanelInfo::Panel(payload) = &state.info else {
            return None;
        };
        let key = key_from_payload(payload)?;
        return crate::ext::panel::spec(&key).map(|_| PanelKind::Extension(key));
    }
    // An item tab, and the two names a layout from before the item tab wrote a file tab and a
    // document tab under: the key alone says which store holds the buffer (`state::item`).
    let is_item =
        name == PanelKind::ITEM || name == PanelKind::LEGACY_FILE || name == PanelKind::LEGACY_DOC;
    // The object tab and the SQL tab write the same payload under names of their own. A restored
    // object tab rebuilds from the key alone and re-queries its first page on Data. A restored SQL
    // tab has no state after a restart and stays hidden. When an old draft moves into the query
    // store, its query file's item tab replaces it. The names a layout from before the object tab
    // wrote a table tab and an object panel under restore as the object tab of their key.
    let is_table = name == PanelKind::DB_ITEM
        || name == PanelKind::LEGACY_DB_TABLE
        || name == PanelKind::LEGACY_DB_OBJECT;
    let is_sql = name == PanelKind::DB_SQL;
    let is_board = name == PanelKind::BOARD;
    // The admin tab, and the four names a layout from before it wrote an admin page under. Each
    // restores as the connection's admin tab. The page is read apart, by `admin_pages_in`.
    let is_admin = name == PanelKind::DB_ADMIN || legacy_admin(&name);
    // A plan tab keeps its place through a mode or project switch. After a restart its plan is
    // gone, and the panel stays hidden like any database tab without its state.
    let is_plan = name == PanelKind::DB_PLAN;
    if !is_item && !is_table && !is_sql && !is_board && !is_admin && !is_plan {
        return PanelKind::from_name(&name);
    }
    let PanelInfo::Panel(payload) = &state.info else {
        // A file or document panel with no payload names no tab, so there is nothing to rebuild
        // it as.
        return None;
    };
    // Every keyed tab writes the same payload under a name of its own, so what the key rebuilds
    // into is the name's answer rather than the payload's.
    let saved = key_from_payload(payload)?;
    let key = || Some(saved.clone());
    if is_admin {
        return admin_kind(&saved);
    }
    if is_plan {
        return Some(PanelKind::DbPlan(key()?));
    }
    match (is_table, is_sql, is_board) {
        (true, ..) => Some(PanelKind::DbItem(key()?)),
        (_, true, _) => Some(PanelKind::DbSql(key()?)),
        (_, _, true) => Some(PanelKind::Board(key()?)),
        _ => Some(match workspace_from_payload(payload) {
            Some(root) => PanelKind::Item(crate::state::item::ItemKey::in_workspace(saved, root)),
            None => PanelKind::item(saved),
        }),
    }
}

/// Whether a saved panel name is one a layout from before the admin tab wrote an admin page under.
fn legacy_admin(name: &str) -> bool {
    [
        PanelKind::LEGACY_DB_ROLES,
        PanelKind::LEGACY_DB_ACTIVITY,
        PanelKind::LEGACY_DB_TABLESPACES,
        PanelKind::LEGACY_DB_SETTINGS,
    ]
    .contains(&name)
}

/// The admin tab a saved key names: an admin tab's own key, or the key of one of its pages.
fn admin_kind(saved: &str) -> Option<PanelKind> {
    use crate::state::db::{AdminPage, db_admin_from_key, db_admin_key};
    let conn = db_admin_from_key(saved).or_else(|| AdminPage::from_key(saved).map(|(c, _)| c))?;
    Some(PanelKind::DbAdmin(db_admin_key(conn)))
}

/// The admin pages a saved arrangement names under the names from before the admin tab, each with
/// its admin tab's key. The window opens a restored admin tab on its page.
///
/// One page per admin tab. Where the arrangement names several pages of one connection, the page
/// its group displayed wins, and otherwise the first in tree order.
pub fn admin_pages_in(saved: &serde_json::Value) -> Vec<(String, crate::state::db::AdminPage)> {
    type Found = Vec<(String, crate::state::db::AdminPage, bool)>;
    fn walk(state: &PanelState, displayed: bool, out: &mut Found) {
        let name = crate::ext::current_prefix(&state.panel_name);
        if let PanelInfo::Panel(payload) = &state.info
            && legacy_admin(&name)
            && let Some((conn, page)) = key_from_payload(payload)
                .and_then(|key| crate::state::db::AdminPage::from_key(&key))
        {
            out.push((crate::state::db::db_admin_key(conn), page, displayed));
        }
        let shown = match state.info {
            PanelInfo::Tabs { active_index } => Some(active_index),
            _ => None,
        };
        for (ix, child) in state.children.iter().enumerate() {
            walk(child, shown == Some(ix), out);
        }
    }
    let Ok(state) = serde_json::from_value::<gpui_component::dock::DockAreaState>(saved.clone())
    else {
        return Vec::new();
    };
    let mut found = Vec::new();
    walk(&state.center, false, &mut found);
    for region in [&state.left_dock, &state.right_dock, &state.bottom_dock]
        .into_iter()
        .flatten()
    {
        walk(region.panel(), false, &mut found);
    }
    // The displayed pages first, then the rest: the first page a key gets is the one it keeps.
    // The sort is stable, so each half keeps tree order.
    found.sort_by_key(|(_, _, displayed)| !displayed);
    let mut out: Vec<(String, crate::state::db::AdminPage)> = Vec::new();
    for (key, page, _) in found {
        if !out.iter().any(|(held, _)| *held == key) {
            out.push((key, page));
        }
    }
    out
}

/// Take out every leaf after the first that rebuilds into the same panel. Two pages of one
/// connection, saved before the admin tab, are one admin tab now, and one panel can sit in one
/// place only.
fn drop_repeats(state: &mut PanelState, seen: &mut HashSet<PanelKind>) {
    let mut ix = 0;
    let mut removed_before_active = 0;
    let active = match state.info {
        PanelInfo::Tabs { active_index } => Some(active_index),
        _ => None,
    };
    state.children.retain(|child| {
        let keep = match (&child.info, leaf(child)) {
            (PanelInfo::Panel(_), Some(kind)) => seen.insert(kind),
            _ => true,
        };
        if !keep && active.is_some_and(|active| ix < active) {
            removed_before_active += 1;
        }
        ix += 1;
        keep
    });
    if let PanelInfo::Tabs { active_index } = &mut state.info {
        *active_index = active_index.saturating_sub(removed_before_active);
    }
    for child in &mut state.children {
        drop_repeats(child, seen);
    }
}

/// What a file panel writes into the dock's saved layout: **what it is looking at, not what it
/// drew.** The tab key, and nothing else — the panel's name is the same for every file, so the key
/// is what tells them apart.
///
/// **The view mode is deliberately not here** (T-202). A saved arrangement is on disk, and the
/// ruling is that the *default* view mode persists — that is `UiSettings::markdown_open`, a
/// setting — while a per-document override is remembered in memory only, on
/// [`crate::state::editor::OpenFile::layout`], for as long as the tab is open. Writing the mode
/// here is what made the override outlive a restart; a rail-mode or project switch keeps it
/// anyway, because the `OpenFile` itself survives both and `AppState::settle_visibility` pushes
/// its mode back onto the panel.
pub fn file_payload(key: &str) -> serde_json::Value {
    serde_json::json!({ "key": key })
}

/// What an item tab writes: its key, and the workspace root it reads from when that is not the
/// root whose arrangement holds it (§11). A payload with no `workspace`, as every layout from
/// before wrote, is a tab of the root on screen.
pub fn item_payload(item: &crate::state::item::ItemKey) -> serde_json::Value {
    match item.workspace {
        Some(root) => serde_json::json!({ "key": item.tab, "workspace": root.to_string() }),
        None => file_payload(&item.tab),
    }
}

/// The workspace root an item payload names, when it names one.
fn workspace_from_payload(payload: &serde_json::Value) -> Option<kubiq_proto::ids::ProjectId> {
    payload.get("workspace")?.as_str()?.parse().ok()
}

/// What a terminal panel writes into the dock's saved layout: the pane it draws.
///
/// **Layout persists and harnesses do not**, so this is not a promise that the pane comes back — a
/// leaf naming a pane the window no longer holds is dropped. It is what keeps a pane's *place*
/// across the two things that rebuild the tree under it: a rail-mode switch and a project switch.
pub fn pane_payload(pane_id: PaneId) -> serde_json::Value {
    serde_json::json!({ "pane": pane_id.to_string() })
}

/// The same payload read back, or nothing for a payload that names no pane.
pub fn pane_from_payload(payload: &serde_json::Value) -> Option<PanelKind> {
    let pane_id = payload.get("pane")?.as_str()?.parse::<PaneId>().ok()?;
    Some(PanelKind::Terminal(pane_id))
}

/// What a chat panel writes into the dock's saved layout: its own id, the way a terminal writes
/// its pane's.
pub fn chat_payload(id: ChatId) -> serde_json::Value {
    serde_json::json!({ "chat": id.to_string() })
}

/// The same payload read back, or nothing for a payload that names no tab.
pub fn chat_from_payload(payload: &serde_json::Value) -> Option<PanelKind> {
    let id = payload.get("chat")?.as_str()?.parse::<ChatId>().ok()?;
    Some(PanelKind::Chat(id))
}

/// What a mission panel writes: the anchor task it is about. **A mission has no id of its own**
/// (M1), so this is a `TaskId` and the panel rebuilds from it — a leaf naming a task the project
/// no longer holds draws the panel's own "no mission here" page rather than being dropped, since
/// unlike a pane the record may still arrive.
pub fn mission_payload(task_id: TaskId) -> serde_json::Value {
    serde_json::json!({ "mission": task_id.to_string() })
}

/// The same payload read back, or nothing for a payload that names no mission.
pub fn mission_from_payload(payload: &serde_json::Value) -> Option<PanelKind> {
    let task_id = payload.get("mission")?.as_str()?.parse::<TaskId>().ok()?;
    Some(PanelKind::Mission(task_id))
}

/// The tab key a keyed panel's payload names. A payload with no key names no tab and rebuilds to
/// nothing.
///
/// A `layout` field from a build before T-202 is ignored rather than honoured: the tab opens in
/// whatever the default says, which is the whole point of the ruling.
pub fn key_from_payload(payload: &serde_json::Value) -> Option<String> {
    Some(payload.get("key")?.as_str()?.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(name: &str, info: serde_json::Value) -> PanelState {
        serde_json::from_value(serde_json::json!({
            "panel_name": name, "children": [], "info": info
        }))
        .expect("a panel state")
    }

    /// A layout written before the `ubiq` → `kubiq` rename restores under the new names.
    #[test]
    fn a_pre_rename_ubiq_panel_name_restores() {
        let none = serde_json::json!({ "panel": null });
        assert_eq!(
            leaf(&saved("ubiq.explorer", none.clone())),
            Some(PanelKind::Explorer)
        );
        assert_eq!(leaf(&saved("ubiq.centre", none)), Some(PanelKind::Centre));
        let file = saved(
            "ubiq.file",
            serde_json::json!({ "panel": { "key": "a.rs" } }),
        );
        assert_eq!(leaf(&file), Some(PanelKind::item("a.rs".to_string())));
    }

    /// An item tab of another workspace keeps that workspace in the saved layout (§11). A payload
    /// with no workspace, as every older layout wrote, restores as a tab of the root on screen.
    #[test]
    fn an_item_restores_with_its_workspace_and_an_old_one_without() {
        use crate::state::item::ItemKey;
        let root = kubiq_proto::ids::ProjectId::generate();
        let foreign = ItemKey::in_workspace("src/a.rs", root);
        let payload = item_payload(&foreign);
        assert_eq!(payload["workspace"], root.to_string());
        let state = saved(PanelKind::ITEM, serde_json::json!({ "panel": payload }));
        assert_eq!(leaf(&state), Some(PanelKind::Item(foreign)));

        let old = saved(
            PanelKind::ITEM,
            serde_json::json!({ "panel": { "key": "src/a.rs" } }),
        );
        assert_eq!(leaf(&old), Some(PanelKind::item("src/a.rs")));
        assert_eq!(
            item_payload(&ItemKey::new("src/a.rs")),
            file_payload("src/a.rs")
        );
    }

    /// A file tab and a document tab saved before the item tab both restore as an item, and an
    /// item restores as itself.
    #[test]
    fn a_pre_item_file_and_document_restore_as_items() {
        let file = serde_json::json!({ "panel": { "key": "a.rs" } });
        let doc = serde_json::json!({ "panel": { "key": "kb:01J0:notes.md" } });
        assert_eq!(
            leaf(&saved("kubiq.file", file.clone())),
            Some(PanelKind::item("a.rs"))
        );
        assert_eq!(
            leaf(&saved("kubiq.kb.doc", doc)),
            Some(PanelKind::item("kb:01J0:notes.md"))
        );
        assert_eq!(
            leaf(&saved(PanelKind::ITEM, file)),
            Some(PanelKind::item("a.rs"))
        );
    }

    /// The legacy KB and DB arrangements are read for their panels, centre and regions alike, so
    /// their tabs can join the shared layout. A stack is walked, not read as a panel.
    #[test]
    fn kinds_in_lists_every_readable_panel_of_a_saved_arrangement() {
        let leaf = |name: &str, info: serde_json::Value| serde_json::json!({ "panel_name": name, "children": [], "info": info });
        let mut blob = serde_json::json!({
            "version": LAYOUT_VERSION,
            "center": {
                "panel_name": "StackPanel", "info": { "stack": { "sizes": [], "axis": 0 } },
                "children": [{
                    "panel_name": "TabPanel", "info": { "tabs": { "active_index": 0 } },
                    "children": [
                        leaf("kubiq.kb.doc", serde_json::json!({ "panel": { "key": "kb:x:a.md" } })),
                        leaf("kubiq.centre", serde_json::json!({ "panel": null })),
                    ]
                }]
            },
        });
        let left: PanelState = serde_json::from_value(serde_json::json!({
            "panel_name": "TabPanel", "info": { "tabs": { "active_index": 0 } },
            "children": [leaf("kubiq.kb.explorer", serde_json::json!({ "panel": null }))]
        }))
        .expect("a panel state");
        let left = gpui_component::dock::DockState::new(left, DockPlacement::Left, px(240.0), true);
        blob["left_dock"] = serde_json::to_value(left).expect("a dock state");
        let kinds = kinds_in(&blob);
        assert!(kinds.contains(&PanelKind::item("kb:x:a.md")), "{kinds:?}");
        assert!(kinds.contains(&PanelKind::Centre), "{kinds:?}");
        assert!(kinds.contains(&PanelKind::Explorer), "{kinds:?}");
        assert_eq!(kinds_in(&serde_json::json!({ "nonsense": 1 })), Vec::new());
    }

    /// The four admin panels a layout from before the admin tab names restore as the connection's
    /// one admin tab, each page read apart for the tab to open on. The admin tab restores as
    /// itself. Two pages of one connection leave one leaf.
    #[test]
    fn the_pre_admin_panels_restore_as_the_admin_tab_on_their_page() {
        use crate::state::db::{AdminPage, db_admin_key};
        let conn = kubiq_proto::ids::DbConnId::generate();
        let admin = PanelKind::DbAdmin(db_admin_key(conn));
        let payload = |key: String| serde_json::json!({ "panel": { "key": key } });
        for (name, page) in [
            (PanelKind::LEGACY_DB_ROLES, AdminPage::Roles),
            (PanelKind::LEGACY_DB_ACTIVITY, AdminPage::Activity),
            (PanelKind::LEGACY_DB_TABLESPACES, AdminPage::Tablespaces),
            (PanelKind::LEGACY_DB_SETTINGS, AdminPage::Settings),
        ] {
            assert_eq!(
                leaf(&saved(name, payload(page.key(conn)))),
                Some(admin.clone())
            );
        }
        assert_eq!(
            leaf(&saved(PanelKind::DB_ADMIN, payload(db_admin_key(conn)))),
            Some(admin.clone())
        );

        let leaf_json = |name: &str, key: String| serde_json::json!({ "panel_name": name, "children": [], "info": payload(key) });
        let blob = serde_json::json!({
            "version": LAYOUT_VERSION,
            "center": {
                "panel_name": "TabPanel", "info": { "tabs": { "active_index": 2 } },
                "children": [
                    leaf_json(PanelKind::LEGACY_DB_ROLES, AdminPage::Roles.key(conn)),
                    leaf_json(PanelKind::LEGACY_DB_SETTINGS, AdminPage::Settings.key(conn)),
                    leaf_json("kubiq.item", "a.sql".to_string()),
                ]
            },
        });
        // Two pages of one connection, neither displayed: the first in tree order wins.
        assert_eq!(
            admin_pages_in(&blob),
            vec![(db_admin_key(conn), AdminPage::Roles)]
        );
        // The displayed page wins over the first.
        let mut shown = blob.clone();
        shown["center"]["info"]["tabs"]["active_index"] = serde_json::json!(1);
        assert_eq!(
            admin_pages_in(&shown),
            vec![(db_admin_key(conn), AdminPage::Settings)]
        );
        let mut state: gpui_component::dock::DockAreaState =
            serde_json::from_value(blob).expect("a dock state");
        drop_repeats(&mut state.center, &mut HashSet::new());
        let kinds: Vec<_> = state.center.children.iter().filter_map(leaf).collect();
        assert_eq!(kinds, vec![admin, PanelKind::item("a.sql")]);
        assert!(
            matches!(state.center.info, PanelInfo::Tabs { active_index: 1 }),
            "the selection stays on the same tab"
        );
    }

    /// The table tab and the object panel a layout from before the object tab names restore as
    /// the object tab of their key. The object tab restores as itself. Two leaves of one object
    /// leave one leaf.
    #[test]
    fn a_document_tab_restores_from_its_key() {
        let payload = |key: &str| serde_json::json!({ "panel": { "key": key } });
        let key = "dbdoc:01J0:shop:orders:2024";
        assert_eq!(
            leaf(&saved(PanelKind::DB_DOCS, payload(key))),
            Some(PanelKind::DbDocs(key.to_string()))
        );
    }

    #[test]
    fn the_pre_object_tabs_restore_as_the_object_tab() {
        let payload = |key: &str| serde_json::json!({ "panel": { "key": key } });
        let table = "db:01J0::main:person";
        let object = "dbobject:01J0:function:shop:public.total(integer)";
        for (name, key) in [
            (PanelKind::LEGACY_DB_TABLE, table),
            (PanelKind::LEGACY_DB_OBJECT, object),
            (PanelKind::DB_ITEM, table),
            (PanelKind::DB_ITEM, object),
        ] {
            assert_eq!(
                leaf(&saved(name, payload(key))),
                Some(PanelKind::DbItem(key.to_string())),
                "{name}"
            );
        }

        let leaf_json = |name: &str, key: &str| serde_json::json!({ "panel_name": name, "children": [], "info": payload(key) });
        let blob = serde_json::json!({
            "version": LAYOUT_VERSION,
            "center": {
                "panel_name": "TabPanel", "info": { "tabs": { "active_index": 0 } },
                "children": [
                    leaf_json(PanelKind::LEGACY_DB_TABLE, table),
                    leaf_json(PanelKind::DB_ITEM, table),
                    leaf_json(PanelKind::LEGACY_DB_OBJECT, object),
                ]
            },
        });
        let mut state: gpui_component::dock::DockAreaState =
            serde_json::from_value(blob).expect("a dock state");
        drop_repeats(&mut state.center, &mut HashSet::new());
        let kinds: Vec<_> = state.center.children.iter().filter_map(leaf).collect();
        assert_eq!(
            kinds,
            vec![
                PanelKind::DbItem(table.to_string()),
                PanelKind::DbItem(object.to_string())
            ]
        );
    }
}
