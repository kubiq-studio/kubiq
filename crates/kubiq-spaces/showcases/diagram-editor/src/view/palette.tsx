// The left panel: the shapes as a small board of their own, and the templates.

import { ui } from "kubiq";
import { Column, Row, Text, Button, Surface, Divider, Icon } from "kubiq/a2ui";
import { FORMS, type Form } from "../model";
import { TEMPLATES } from "../templates";
import { app, addAt, setTool, loadTemplate, clearAll } from "../app";
import { centre } from "./board";

// The shapes are real canvas nodes, so the palette shows what the board will draw. The canvas is
// read-only: a click selects, and the selection is the tool.
const COLS = 2;
const CELL = { w: 88, h: 54, gap: 6 };
export const shapes = ui.canvas("shapes", { readonly: true, locked: true, grid: false, fit: false });

FORMS.forEach((f, i) => {
  const col = i % COLS;
  const row = Math.floor(i / COLS);
  shapes.node({
    id: f.form, shape: f.form, title: f.short ?? f.title, w: CELL.w, h: f.form === "text" ? 36 : CELL.h,
    x: col * (CELL.w + CELL.gap), y: row * (CELL.h + CELL.gap) + (f.form === "text" ? 10 : 0), locked: true,
  });
});
shapes.view({ x: -6, y: -6, zoom: 1 });
const ROWS = Math.ceil(FORMS.length / COLS);
const HEIGHT = ROWS * (CELL.h + CELL.gap) - 6;

shapes.on("select", (e) => setTool(e.ids.length === 1 ? (e.ids[0] as Form) : null));
// A double click needs no place: the shape goes to the middle of the view.
shapes.on("open", (e) => addAt(e.id as Form, centre()));

export const palette = ui.a2ui("palette");

palette.render(() => {
  const tool = FORMS.find((f) => f.form === app.tool);
  return (
    <Column gap={8}>
      <Text variant="caption" tone="muted" text="SHAPES" />
      <Surface surface={shapes} height={HEIGHT} />
      <Row align="center" gap={6}>
        <Icon name={tool ? "mouse-pointer-click" : "info"} tone={tool ? "accent" : "muted"} size={14} />
        <Text variant="caption" tone={tool ? "accent" : "muted"}
          text={tool ? `Click the board to place: ${tool.title}` : "Choose, then click the board. Double-click: in the middle."} />
      </Row>
      <Divider />
      <Text variant="caption" tone="muted" text="TEMPLATES" />
      {TEMPLATES.map((t) => (
        <Button key={t.id} variant="borderless" icon={t.icon} label={t.title} onClick={() => loadTemplate(t.id)} />
      ))}
      <Button variant="borderless" icon="file-plus" label="Empty diagram" onClick={() => clearAll()} />
    </Column>
  );
});

export function drawPalette(): void {
  const want = app.tool ? [app.tool] : [];
  if (JSON.stringify(shapes.selection) !== JSON.stringify(want)) shapes.select(want);
  palette.refresh();
}
