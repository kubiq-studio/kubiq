//! The right-click menu of a tab — a file, a terminal or a chat — painted over the window.
//!
//! The dock's skin does not name `AppState`, so it cannot draw a menu with state in it. Instead a
//! right-click on a tab hands `AppState` the panel's kind and the click's point, and this module
//! paints the menu here — at the window root, on top of the dock that the tab lives in. One menu at
//! a time, exactly like `WorkbenchState::open_menu` already is.
//!
//! [`rows`] is what a file, a terminal or a chat tab offers, read by both the frame that draws the
//! menu and `AppState::pick_tab_menu` — the pick is matched by position, so the two have to read
//! the same list. A file's is unchanged from before the menu widened to every kind of tab, plus
//! Pin/Unpin at the end; a terminal and a chat tab offer a rename, the two closes below, and the
//! same pin.
//!
//! **Hide and Close are two different endings, and both are offered.** A terminal or a chat tab is
//! a *view* onto something that lives past it — a harness the host is running, a conversation the
//! host owns — so taking the tab away and ending the thing behind it are separate decisions, and
//! the menu makes the user say which one they mean:
//!
//! - **Hide** takes the panel down and leaves everything else alone: the harness keeps running
//!   (`AppState::detach_pane`, reopened by `AppState::reattach_pane`), the conversation keeps
//!   running (`AppState::close_chat_tab`, reopened by attaching a chat tab to it again).
//! - **Close** is the real end: a terminal's kills the harness and drops its screen
//!   (`AppState::close_pane`, behind a confirm, because it is irreversible); a chat tab's deletes
//!   the conversation it is attached to, through the same confirm the conversation's own lifecycle
//!   menu raises. A chat tab attached to nothing has nothing to delete, so its Close only hides.
//!
//! **Hide is never offered on a pinned tab**, exactly as the single Close it replaced was not.
//! Suppressing the row rather than drawing a no-op is what keeps the pick a plain dispatch —
//! nothing downstream has to remember that pinned changes what index 0 means.
//!
//! **Close is offered on a pinned tab too.** Pinning is about the tab's place in the arrangement,
//! not about the harness's or the conversation's right to keep running underneath it, and ending
//! one is still the user's call to make regardless.

use gpui::{Context, IntoElement, SharedString, Window, div, point, px};

use crate::app::AppState;
use crate::state::{ExplorerAction, PanelKind};

/// A row that is the line between two groups. It holds a slot in [`rows`] so the pick's index
/// still lines up with what was drawn; no pick matches it.
const SEPARATOR: &str = "-";
use crate::ui::{self, kit};

/// The rows a tab's right-click menu offers, by the panel's own kind, whether it is pinned, and
/// whether it is a stopped tool pane.
///
/// `restartable` is that last question, asked of the caller rather than computed here for the
/// reason `WorkbenchState::new_pane_rows` takes `has_project`: this module has no `AppState` and
/// a pane's origin is one. It is true only for a terminal whose pane was started by
/// [`kubiq_proto::messages::Message::RunTool`] and whose command has since ended — the "wait on
/// exit" case, where the tab is still up over output nothing is producing any more.
///
/// `formattable` is true for a file tab whose language is JSON, YAML or XML: it adds **Format**
/// after Save.
pub fn rows(
    kind: &PanelKind,
    pinned: bool,
    restartable: bool,
    formattable: bool,
) -> Vec<&'static str> {
    rows_for(kind, pinned, restartable, formattable, None)
}

/// The row a plan's tab adds: an explicit one-shot export into the project's working tree.
pub const EXPORT_PLAN: &str = "Export\u{2026}";

/// [`rows`], for a tab that may hold a document: `held` is `Some(exportable)` for a plan or a
/// mission document's tab, which is a file tab in every way but one — it has no path, so none of
/// the path rows mean anything.
pub fn rows_for(
    kind: &PanelKind,
    pinned: bool,
    restartable: bool,
    formattable: bool,
    held: Option<bool>,
) -> Vec<&'static str> {
    let pin_row = if pinned { "Unpin" } else { "Pin" };
    match kind {
        // A query store file has no path on this machine and no file buffer. Hide closes the tab
        // and keeps its SQL tab and results. Close ends its session too.
        PanelKind::Item(item) if item.is_store_query() => vec!["Hide", "Close"],
        // A tab that reads from another workspace (§11) hides, closes and saves alone. Hide keeps
        // the buffer that workspace holds for it. Close drops it. Its workspace rows (Follow,
        // Open in, Compare with) come after these, from `AppState::tab_workspace_rows`.
        PanelKind::Item(item) if item.is_foreign() => vec!["Hide", "Close", "Save"],
        PanelKind::Item(item) if !item.is_doc() && held.is_some() => {
            let mut rows = Vec::new();
            if !pinned {
                rows.push("Close");
            }
            rows.extend([
                "Close Others",
                "Close Left",
                "Close Right",
                "Close All",
                SEPARATOR,
            ]);
            if held == Some(true) {
                rows.push(EXPORT_PLAN);
            }
            rows.push("Save");
            rows.push(pin_row);
            rows
        }
        PanelKind::Item(item) if !item.is_doc() => {
            let mut rows = Vec::new();
            if !pinned {
                rows.push("Close");
            }
            rows.extend([
                "Close Others",
                "Close Left",
                "Close Right",
                "Close All",
                SEPARATOR,
            ]);
            // The explorer's own path rows, drawn from the one list both menus read.
            rows.extend(
                ExplorerAction::SHARED_FILE
                    .into_iter()
                    .filter(|action| action.available())
                    .map(ExplorerAction::label),
            );
            rows.extend(["Reveal in Explorer", "Refresh", SEPARATOR, "Save"]);
            if formattable {
                rows.push("Format");
            }
            rows.push("Word Wrap");
            rows.push(pin_row);
            rows
        }
        // A knowledge-base document offers the subset that means anything about it: it has no
        // path on this machine to copy or reveal, and the wrap is the IDE editor's preference.
        PanelKind::Item(_) => {
            let mut rows = Vec::new();
            if !pinned {
                rows.push("Close");
            }
            rows.extend(["Reveal in Explorer", "Save"]);
            rows.push(pin_row);
            rows
        }
        PanelKind::Terminal(_) | PanelKind::Chat(_) => {
            let mut rows = vec!["Rename…"];
            // Above the endings, because it is the opposite of them: the row that puts the pane
            // back to work rather than taking it away. Offered only while there is nothing
            // running to restart.
            if restartable {
                rows.push("Restart");
            }
            if !pinned {
                rows.push("Hide");
            }
            rows.push("Close");
            rows.push(pin_row);
            rows
        }
        _ => Vec::new(),
    }
}

/// What a hidden tab is called in the hidden-unsaved list: its path. Read from the kind alone,
/// because the list is drawn while the window is rendering and a panel's own tab reads the window.
pub fn hidden_tab_label(kind: &PanelKind) -> String {
    match kind {
        PanelKind::Item(item) => match item.doc() {
            Some(doc) => doc.path,
            None => crate::state::editor::from_tab_key(&item.tab).0,
        },
        other => other
            .db_key()
            .map(str::to_string)
            .unwrap_or_else(|| other.name().to_string()),
    }
}

/// Draw the hidden-unsaved list, or nothing when it is not open. Called from the window root.
pub fn hidden_overlay(
    app: &AppState,
    _window: &mut Window,
    cx: &mut Context<AppState>,
) -> impl IntoElement {
    let Some((kinds, at)) = app.workbench.hidden_tabs.clone() else {
        return div().into_any_element();
    };
    let items: Vec<_> = kinds
        .iter()
        .map(|kind| kit::ContextItem::new(SharedString::from(hidden_tab_label(kind))))
        .collect();
    kit::context_menu(
        "hidden-tabs-menu",
        point(px(at.0), px(at.1)),
        items,
        ui::indexed(&cx.entity(), |this, index, _window, cx| {
            this.pick_hidden_tab(index, cx);
        }),
        ui::handler(&cx.entity(), |this, _, cx| this.dismiss_hidden_tabs(cx)),
    )
    .into_any_element()
}

/// Draw the open tab menu, or nothing when there is none. Called from the window root.
pub fn overlay(
    app: &AppState,
    _window: &mut Window,
    cx: &mut Context<AppState>,
) -> impl IntoElement {
    let Some((kind, at)) = app.workbench.tab_menu.clone() else {
        return div().into_any_element();
    };
    let pinned = app.tab_pinned(&kind, cx);
    let restartable = app.tab_restartable(&kind, cx);
    let formattable = app.tab_formattable(&kind, cx);
    let held = app.tab_held_document(&kind, cx);
    let mut items: Vec<_> = rows_for(&kind, pinned, restartable, formattable, held)
        .iter()
        .map(|label| {
            if *label == SEPARATOR {
                return kit::ContextItem::separator();
            }
            kit::ContextItem::new(SharedString::from(*label))
        })
        .collect();
    // The workspace rows (§11) come last, after a separator, so the index of every row above
    // stays what `rows_for` says. `AppState::pick_tab_menu` reads them the same way.
    let workspace = app.tab_workspace_rows(&kind, cx);
    if !workspace.is_empty() {
        items.push(kit::ContextItem::separator());
        items.extend(
            workspace
                .into_iter()
                .map(|(label, _)| kit::ContextItem::new(SharedString::from(label))),
        );
    }
    kit::context_menu(
        "tab-menu",
        point(px(at.0), px(at.1)),
        items,
        ui::indexed(&cx.entity(), |this, index, window, cx| {
            this.pick_tab_menu(index, window, cx);
        }),
        ui::handler(&cx.entity(), |this, _, cx| this.dismiss_tab_menu(cx)),
    )
    .into_any_element()
}
