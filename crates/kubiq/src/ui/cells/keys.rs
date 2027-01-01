//! The cell documents' keymap: one key context, Jupyter's keys, shared by every kind.
//!
//! Two modes, as in JupyterLab and VS Code. **Command mode** — the cell list has focus, no cell
//! editor does — and letters act on cells. **Edit mode** — a cell's editor has focus — and only the
//! run keys and Escape are the list's; everything else types. The list element carries
//! [`CONTEXT`] with `mode=command` or `mode=edit`, so a letter binding names `mode == command` and
//! can never reach a key an editor is typing.
//!
//! Each kind answers the actions it has with `.on_action` on its own list element, so this one
//! table is what both viewers mean by a key. Two keys differ by kind: Enter runs a runbook's cell
//! and edits a notebook's, as Jupyter does. The keys that change a notebook's cells (insert,
//! delete, copy, move, a change of type) and `0 0` have no meaning in a runbook.

use gpui::{KeyBinding, actions};

/// The key context a cell list carries.
pub const CONTEXT: &str = "CellsView";

actions!(
    cells,
    [
        /// Shift-Enter: run the cell, select the next (adding one at the end).
        RunAdvance,
        /// Ctrl/Cmd-Enter: run the cell, stay.
        RunInPlace,
        /// Alt-Enter: run the cell, insert one below.
        RunInsert,
        /// Escape: command mode.
        CommandMode,
        /// Enter: edit the selected cell.
        EditMode,
        InsertAbove,
        InsertBelow,
        /// The first `D` of `D D`.
        DeleteChord,
        ToMarkdown,
        ToCode,
        ToRaw,
        SelectNext,
        SelectPrev,
        CopyCell,
        CutCell,
        /// V: paste below.
        PasteCell,
        /// Shift-V.
        PasteCellAbove,
        /// Shift-D.
        DuplicateCell,
        /// Alt-Up, also while the cell is edited.
        MoveCellUp,
        /// Alt-Down, also while the cell is edited.
        MoveCellDown,
        /// Undo the last notebook-level step.
        UndoCells,
        /// Shift-Z.
        RedoCells,
        /// `I I`.
        InterruptChord,
        /// `0 0`.
        RestartChord,
        ToggleOutput,
        /// F: open the selected cell's output (or its source) in the zoom dialog.
        ZoomCell,
        SaveCells,
        /// Cmd/Ctrl-F: the document's find bar.
        FindInCells,
        /// Left: collapse the selected cell, or its selected result.
        CollapseSelected,
        /// Right: expand the selected cell, or its selected result.
        ExpandSelected,
        /// Shift-Down: expand the cell and select its first result.
        EnterResults,
        /// Escape: leave results mode, or cancel a runbook's run confirmation.
        Back,
        /// Cmd/Ctrl-Shift-N: the navigator.
        GoToCell,
    ]
);

pub fn key_bindings() -> Vec<KeyBinding> {
    let cmd = "CellsView && mode == command";
    let any = Some(CONTEXT);
    // The run keys and Escape win over the editor's own: registered after `gpui_component::init`,
    // at the editor's depth (`CellsView > Input`).
    let edit = Some("CellsView > Input");
    let mut bindings = vec![
        KeyBinding::new("shift-enter", RunAdvance, any),
        KeyBinding::new("shift-enter", RunAdvance, edit),
        KeyBinding::new(crate::ui::secondary!("enter"), RunInPlace, any),
        KeyBinding::new(crate::ui::secondary!("enter"), RunInPlace, edit),
        KeyBinding::new("alt-enter", RunInsert, any),
        KeyBinding::new("alt-enter", RunInsert, edit),
        KeyBinding::new("escape", CommandMode, edit),
        KeyBinding::new("alt-up", MoveCellUp, any),
        KeyBinding::new("alt-up", MoveCellUp, edit),
        KeyBinding::new("alt-down", MoveCellDown, any),
        KeyBinding::new("alt-down", MoveCellDown, edit),
        KeyBinding::new(crate::ui::secondary!("s"), SaveCells, any),
        // Inside a cell's editor the editor's own search wins: it binds at a deeper context.
        KeyBinding::new(crate::ui::secondary!("f"), FindInCells, any),
    ];
    let c = Some(cmd);
    bindings.extend([
        KeyBinding::new("enter", EditMode, c),
        KeyBinding::new("a", InsertAbove, c),
        KeyBinding::new("b", InsertBelow, c),
        KeyBinding::new("d", DeleteChord, c),
        KeyBinding::new("m", ToMarkdown, c),
        KeyBinding::new("y", ToCode, c),
        KeyBinding::new("r", ToRaw, c),
        KeyBinding::new("j", SelectNext, c),
        KeyBinding::new("down", SelectNext, c),
        KeyBinding::new("k", SelectPrev, c),
        KeyBinding::new("up", SelectPrev, c),
        KeyBinding::new("c", CopyCell, c),
        KeyBinding::new("x", CutCell, c),
        KeyBinding::new("v", PasteCell, c),
        KeyBinding::new("shift-v", PasteCellAbove, c),
        KeyBinding::new("shift-d", DuplicateCell, c),
        KeyBinding::new("z", UndoCells, c),
        KeyBinding::new("shift-z", RedoCells, c),
        KeyBinding::new("i", InterruptChord, c),
        KeyBinding::new("0", RestartChord, c),
        KeyBinding::new("o", ToggleOutput, c),
        KeyBinding::new("f", ZoomCell, c),
        KeyBinding::new("left", CollapseSelected, c),
        KeyBinding::new("right", ExpandSelected, c),
        KeyBinding::new("shift-down", EnterResults, c),
        KeyBinding::new("escape", Back, c),
        KeyBinding::new(crate::ui::secondary!("shift-n"), GoToCell, c),
    ]);
    bindings
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// No key means two things in one context: the later binding would silently win.
    #[test]
    fn a_key_has_one_meaning_in_each_context() {
        let mut seen: HashMap<(String, String), String> = HashMap::new();
        for b in key_bindings() {
            let keys = b
                .keystrokes()
                .iter()
                .map(|k| format!("{:?} {}", k.inner().modifiers, k.inner().key))
                .collect::<Vec<_>>()
                .join(" ");
            let context = b.predicate().map(|p| p.to_string()).unwrap_or_default();
            let action = b.action().name().to_string();
            if let Some(other) = seen.insert((keys.clone(), context.clone()), action.clone()) {
                panic!("{keys} in {context} is {other} and {action}");
            }
        }
    }

    /// A letter acts on cells only in command mode, so it can never reach a key being typed.
    #[test]
    fn a_plain_key_needs_command_mode() {
        for b in key_bindings() {
            let plain = b.keystrokes().iter().all(|k| {
                let m = k.inner().modifiers;
                !m.control && !m.alt && !m.platform && k.inner().key.len() == 1
            });
            let context = b.predicate().map(|p| p.to_string()).unwrap_or_default();
            assert!(
                !plain || context.contains("mode"),
                "{:?} types in {context}",
                b.keystrokes()
            );
        }
    }
}
