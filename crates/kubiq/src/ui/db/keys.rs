//! The database tabs' actions and key bindings, declared once.
//!
//! A table tab's root element carries the key context [`TABLE_CONTEXT`] and a SQL tab's
//! [`SQL_CONTEXT`]; each package registers `on_action` handlers for the actions below on its own
//! tab. Every binding is made twice — for the tab and for the field inside it — for the reason
//! [`crate::ui::explorer::key_bindings`] gives: the component library binds at the deepest node,
//! so a binding on the tab alone is never reached while the caret is in the editor.

use gpui::KeyBinding;

/// The key context of a table tab's root.
pub const TABLE_CONTEXT: &str = "DbTable";
/// The key context of a SQL tab's root.
pub const SQL_CONTEXT: &str = "DbSql";
/// The key context of a plan analyzer tab's root.
pub const PLAN_CONTEXT: &str = "DbPlan";

gpui::actions!(
    kubiq_db,
    [
        /// Run the statement under the cursor, or the selection.
        DbRunStatement,
        /// Run every statement, one result tab each.
        DbRunAll,
        /// Stop the statement that is running.
        DbStop,
        /// Edit the selected cell in place.
        DbEditCell,
        DbTableReload,
        DbTableApply,
        DbTableDuplicate,
        DbRowMenuDismiss,
        /// Plan analyzer: select the parent node (the row above in the table).
        DbPlanUp,
        /// Plan analyzer: select the first child (the row below in the table).
        DbPlanDown,
        /// Plan analyzer: select the sibling on the left.
        DbPlanLeft,
        /// Plan analyzer: select the sibling on the right.
        DbPlanRight,
        /// Plan analyzer: open or close the node detail.
        DbPlanDetail,
        /// Plan analyzer: explain again with the toggles.
        DbPlanReexplain,
    ]
);

/// The keys the tabs answer to.
pub fn key_bindings() -> Vec<KeyBinding> {
    /// One key, on the table tab and in every field inside it. `secondary` is ⌘ on macOS and Ctrl
    /// elsewhere.
    fn table<A: gpui::Action + Clone>(key: &'static str, action: A) -> [KeyBinding; 2] {
        [
            KeyBinding::new(key, action.clone(), Some(TABLE_CONTEXT)),
            KeyBinding::new(key, action, Some("DbTable > Input")),
        ]
    }
    fn sql<A: gpui::Action + Clone>(key: &'static str, action: A) -> [KeyBinding; 2] {
        [
            KeyBinding::new(key, action.clone(), Some(SQL_CONTEXT)),
            KeyBinding::new(key, action, Some("DbSql > Input")),
        ]
    }
    let mut binds = Vec::new();
    binds.extend(sql("cmd-enter", DbRunStatement));
    binds.extend(sql("ctrl-enter", DbRunStatement));
    binds.extend(sql("cmd-shift-enter", DbRunAll));
    binds.extend(sql("ctrl-shift-enter", DbRunAll));
    binds.extend(sql("cmd-.", DbStop));
    binds.extend(sql("ctrl-.", DbStop));
    binds.extend(table(crate::ui::secondary!("r"), DbTableReload));
    binds.extend(table(crate::ui::secondary!("enter"), DbTableApply));
    binds.extend(table(crate::ui::secondary!("d"), DbTableDuplicate));
    // The grid binds Escape one node deeper than the window does, to clear its selection. A row
    // menu that is up is closed first.
    binds.push(KeyBinding::new(
        "escape",
        DbRowMenuDismiss,
        Some("DbTable > DataTable"),
    ));
    binds.push(KeyBinding::new("f2", DbEditCell, Some(TABLE_CONTEXT)));
    binds.push(KeyBinding::new("up", DbPlanUp, Some(PLAN_CONTEXT)));
    binds.push(KeyBinding::new("down", DbPlanDown, Some(PLAN_CONTEXT)));
    binds.push(KeyBinding::new("left", DbPlanLeft, Some(PLAN_CONTEXT)));
    binds.push(KeyBinding::new("right", DbPlanRight, Some(PLAN_CONTEXT)));
    binds.push(KeyBinding::new("enter", DbPlanDetail, Some(PLAN_CONTEXT)));
    binds.push(KeyBinding::new(
        "cmd-enter",
        DbPlanReexplain,
        Some(PLAN_CONTEXT),
    ));
    binds.push(KeyBinding::new(
        "ctrl-enter",
        DbPlanReexplain,
        Some(PLAN_CONTEXT),
    ));
    binds
}
