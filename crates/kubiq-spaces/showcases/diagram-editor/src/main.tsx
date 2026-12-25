// Diagram editor: wires the palette, the board, the inspector and the JSON tab to one state.

import { ui, layout, commands, batch } from "kubiq";
import * as history from "./history";
import { shapesIn } from "./model";
import { app, doc, hooks, undo, redo, tidy, duplicate, groupSelected, ungroupSelected } from "./app";
import { board, drawBoard } from "./view/board";
import { palette, drawPalette } from "./view/palette";
import { editor, drawEditor } from "./view/editor";
import { inspector, drawInspector } from "./view/inspector";
import { code, drawCode } from "./view/code";

function status(): void {
  const d = doc();
  const chosen = shapesIn(d, app.selection).length;
  ui.status([
    { id: "name", text: d.name, icon: "workflow" },
    { id: "count", text: `${d.shapes.length} shapes, ${d.links.length} lines`, icon: "shapes", tone: "muted" },
    ...(app.selection.length ? [{ id: "sel", text: `${app.selection.length} selected${app.selection.length > 1 && chosen > 1 ? ": align and distribute are on the right" : ""}`, tone: "accent" as const, icon: "mouse-pointer-2" }] : []),
    ...(app.tool ? [{ id: "tool", text: "Click the board to place the shape. Esc cancels.", tone: "accent" as const, icon: "mouse-pointer-click" }] : []),
    ...(app.note ? [{ id: "last", text: app.note, tone: "muted" as const, icon: "history" }] : []),
    { id: "saved", text: "Saved", tone: "success", icon: "check" },
  ]);
  layout.update("inspector", { badge: app.selection.length ? String(app.selection.length) : undefined });
}

function draw(): void {
  batch(() => {
    drawBoard();
    drawPalette();
    drawEditor();
    drawInspector();
    drawCode();
    status();
  });
}
hooks.redraw = draw;

layout.set({
  left: { size: 220, panels: [{ id: "palette", title: "Shapes", icon: "shapes", surface: palette }] },
  centre: { panels: [
    { id: "board", title: "Board", icon: "workflow", surface: editor, flush: true },
    { id: "code", title: "JSON", icon: "braces", surface: code, flush: true },
  ] },
  right: { size: 268, panels: [{ id: "inspector", title: "Inspector", icon: "sliders-horizontal", surface: inspector }] },
});

// The title row, the command list and the keys. The keys also work with the board in focus.
commands.add({ id: "undo", title: "Undo", icon: "undo-2", key: "mod+z", run: undo });
commands.add({ id: "redo", title: "Redo", icon: "redo-2", key: "mod+shift+z", run: redo });
commands.add({ id: "tidy", title: "Auto-layout", icon: "wand-sparkles", key: "mod+l", run: () => tidy() });
commands.add({ id: "duplicate", title: "Duplicate the selection", icon: "copy-plus", key: "mod+d", run: duplicate });
commands.add({ id: "group", title: "Group the selection", icon: "group", key: "mod+g", run: groupSelected });
commands.add({ id: "ungroup", title: "Ungroup the selection", icon: "ungroup", key: "mod+shift+g", run: ungroupSelected });
commands.add({ id: "fit", title: "Show the whole diagram", icon: "maximize", run: () => board.fit() });

draw();
console.log(`${app.restored ? "Restored" : "Opened"} "${doc().name}": ${doc().shapes.length} shapes, ${doc().links.length} lines, ${history.canUndo(app.history) ? "with" : "no"} history`);
