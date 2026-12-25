// The centre: a toolbar over the board.

import { ui, bind } from "kubiq";
import { Column, Toolbar, IconButton, Segmented, Button, Spacer, Divider, Surface } from "kubiq/a2ui";
import * as history from "../history";
import { shapesIn, type Direction } from "../model";
import {
  app, doc, undo, redo, duplicate, removeSelected, groupSelected, ungroupSelected, tidy,
} from "../app";
import { board } from "./board";

export const editor = ui.a2ui("editor", { direction: doc().direction });

const ARROWS: Array<{ label: string; value: Direction }> = [
  { label: "\u2193", value: "TB" }, { label: "\u2192", value: "LR" }, { label: "\u2191", value: "BT" }, { label: "\u2190", value: "RL" },
];

editor.render(() => {
  const h = app.history;
  const d = doc();
  const chosen = shapesIn(d, app.selection);
  const any = app.selection.length > 0;
  const framed = chosen.some((s) => s.frame !== null);
  return (
    <Column>
      <Toolbar>
        <IconButton icon="undo-2" label={`Undo${history.canUndo(h) ? `: ${history.undoLabel(h)}` : ""} (Ctrl+Z)`} disabled={!history.canUndo(h)} disabledReason="Nothing to undo" onClick={() => undo()} />
        <IconButton icon="redo-2" label={`Redo${history.canRedo(h) ? `: ${history.redoLabel(h)}` : ""} (Ctrl+Shift+Z)`} disabled={!history.canRedo(h)} disabledReason="Nothing to redo" onClick={() => redo()} />
        <Divider axis="vertical" />
        <IconButton icon="copy-plus" label="Duplicate (Ctrl+D)" disabled={!chosen.length} disabledReason="Select a shape first" onClick={() => duplicate()} />
        <IconButton icon="trash-2" label="Delete (Del)" disabled={!any} disabledReason="Nothing is selected" onClick={() => removeSelected()} />
        <Divider axis="vertical" />
        <IconButton icon="group" label="Group (Ctrl+G)" disabled={chosen.length < 2} disabledReason="Select two shapes first" onClick={() => groupSelected()} />
        <IconButton icon="ungroup" label="Ungroup (Ctrl+Shift+G)" disabled={!framed} disabledReason="The selection is in no group" onClick={() => ungroupSelected()} />
        <Spacer />
        <Segmented options={ARROWS} value={bind("/direction")} onChange={(e) => tidy(e.context.value as Direction)} />
        <Button icon="wand-sparkles" label="Auto-layout" variant="primary" onClick={() => tidy()} />
      </Toolbar>
      <Surface surface={board} />
    </Column>
  );
});

export function drawEditor(): void {
  if (editor.model.direction !== doc().direction) editor.set("/direction", doc().direction);
  editor.refresh();
}
