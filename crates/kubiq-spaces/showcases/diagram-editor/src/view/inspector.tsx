// The right panel: the properties of what is selected. With nothing selected, the diagram.

import { ui, bind, type Element } from "kubiq";
import { Column, Row, Text, TextField, Select, Segmented, CheckBox, IconButton, Button, KeyValue, Divider, Badge, Spacer, Empty, Grid, Cell } from "kubiq/a2ui";
import * as model from "../model";
import { FORMS, TONES, type Tone, type Shape, type Link, type Frame, type Form, type Route, type Dash, type Arrow } from "../model";
import type { Align } from "../arrange";
import {
  app, doc, commit, alignSelected, distributeSelected, groupSelected, ungroupSelected, removeSelected, duplicate, setOptions,
} from "../app";

interface Fields { label: string; note: string; w: string; h: string; form: string; route: string; dash: string; arrow: string; filled: boolean; name: string; grid: boolean; snap: boolean; map: boolean }
export const inspector = ui.a2ui<Fields>("inspector", {
  label: "", note: "", w: "", h: "", form: "rect", route: "curve", dash: "solid", arrow: "end", filled: false, name: "", grid: app.grid, snap: app.snap > 0, map: app.map,
});

// ── what is selected ──────────────────────────────────────────────────────────

type Chosen =
  | { kind: "none" }
  | { kind: "shape"; shape: Shape }
  | { kind: "link"; link: Link }
  | { kind: "frame"; frame: Frame; shapes: Shape[] }
  | { kind: "many"; shapes: Shape[]; links: Link[] };

function chosen(): Chosen {
  const d = doc();
  const ids = app.selection;
  if (!ids.length) return { kind: "none" };
  if (ids.length === 1) {
    const shape = model.shapeOf(d, ids[0]);
    if (shape) return { kind: "shape", shape };
    const link = model.linkOf(d, ids[0]);
    if (link) return { kind: "link", link };
    const frame = model.frameOf(d, ids[0]);
    if (frame) return { kind: "frame", frame, shapes: d.shapes.filter((s) => s.frame === frame.id) };
  }
  return { kind: "many", shapes: model.shapesIn(d, ids), links: d.links.filter((l) => ids.includes(l.id)) };
}

/** Copy the document into the fields. A field that already shows the value is left alone. */
function fill(c: Chosen): void {
  const want: Partial<Fields> = { name: doc().name, grid: app.grid, snap: app.snap > 0, map: app.map };
  if (c.kind === "shape") Object.assign(want, { label: c.shape.label, note: c.shape.note, w: String(c.shape.w), h: String(c.shape.h), form: c.shape.form, filled: c.shape.filled });
  if (c.kind === "link") Object.assign(want, { label: c.link.label, route: c.link.route, dash: c.link.dash, arrow: c.link.arrow });
  if (c.kind === "frame") Object.assign(want, { label: c.frame.title });
  for (const [key, value] of Object.entries(want)) {
    if ((inspector.model as any)[key] !== value) inspector.set(`/${key}`, value);
  }
}

// A field writes to the model, and this puts the value into the document. The letters of one
// word join into one step of the history.
inspector.onInput((pointer, value) => {
  const c = chosen();
  const key = pointer.slice(1) as keyof Fields;
  const id = app.selection[0] ?? "";
  const run = `${key}:${id}`;
  if (key === "grid") return setOptions({ grid: value === true });
  if (key === "snap") return setOptions({ snap: value === true ? 10 : 0 });
  if (key === "map") return setOptions({ map: value === true });
  if (key === "name") return commit({ ...doc(), name: String(value) }, "Rename diagram", run, 1500);
  if (c.kind === "shape") {
    if (key === "label") commit(model.patchShapes(doc(), [id], { label: String(value) }), "Change label", run, 1500);
    if (key === "note") commit(model.patchShapes(doc(), [id], { note: String(value) }), "Change text", run, 1500);
    if (key === "filled") commit(model.patchShapes(doc(), [id], { filled: value === true }), "Change fill");
    if (key === "w" || key === "h") {
      const n = Number(value);
      if (!Number.isFinite(n) || n < 28 || n > 2000) return;
      commit(model.resize(doc(), id, key === "w" ? n : c.shape.w, key === "h" ? n : c.shape.h), "Resize", run, 1500);
    }
  }
  if (c.kind === "link" && key === "label") commit(model.patchLinks(doc(), [id], { label: String(value) }), "Change label", run, 1500);
  if (c.kind === "frame" && key === "label") commit(model.patchFrame(doc(), id, { title: String(value) }), "Rename group", run, 1500);
});

// ── parts ─────────────────────────────────────────────────────────────────────

const head = (text: string) => <Text variant="caption" tone="muted" text={text.toUpperCase()} />;

/** A row of colour dots. A tone is a name of the theme: a script has no colour of its own. */
function tones(now: Tone | null, set: (tone: Tone) => void): Element {
  const dot = (t: Tone) => (
    <IconButton key={t} icon={t === "default" ? "circle-dashed" : "circle"} tone={t} active={t === now}
      label={t === "default" ? "No colour" : t} onClick={() => set(t)} />
  );
  return <Row gap={2} wrap>{TONES.map(dot)}</Row>;
}

const ALIGN: Array<{ how: Align; icon: string; label: string }> = [
  { how: "left", icon: "align-start-vertical", label: "Align left edges" },
  { how: "centre", icon: "align-center-vertical", label: "Align centres" },
  { how: "right", icon: "align-end-vertical", label: "Align right edges" },
  { how: "top", icon: "align-start-horizontal", label: "Align top edges" },
  { how: "middle", icon: "align-center-horizontal", label: "Align middles" },
  { how: "bottom", icon: "align-end-horizontal", label: "Align bottom edges" },
];

function arrange(count: number): Element {
  return (
    <Column gap={6}>
      {head("Align")}
      <Row gap={2}>
        {ALIGN.map((a) => <IconButton key={a.how} icon={a.icon} label={a.label} onClick={() => alignSelected(a.how)} />)}
      </Row>
      {head("Distribute")}
      <Row gap={2} align="center">
        <IconButton icon="align-horizontal-space-around" label="Equal gaps across" disabled={count < 3} disabledReason="Needs three shapes" onClick={() => distributeSelected("horizontal")} />
        <IconButton icon="align-vertical-space-around" label="Equal gaps down" disabled={count < 3} disabledReason="Needs three shapes" onClick={() => distributeSelected("vertical")} />
      </Row>
    </Column>
  );
}

const options = (list: string[], names?: Record<string, string>) => list.map((v) => ({ label: names?.[v] ?? v[0].toUpperCase() + v.slice(1), value: v }));

function shapePanel(s: Shape): Element {
  const frame = s.frame !== null ? model.frameOf(doc(), s.frame) : undefined;
  const worded = s.form === "note" || s.form === "text";
  return (
    <Column gap={8}>
      <Row align="center" gap={6}>
        <Text variant="h3" text={model.formOf(s.form).title} />
        <Spacer />
        <Badge text={s.id} tone="muted" />
      </Row>
      <TextField label="Label" value={bind("/label")} />
      <TextField label={worded ? "Text" : "Subtitle"} value={bind("/note")} variant={worded ? "longText" : "shortText"} />
      <Select label="Shape" options={FORMS.map((f) => ({ label: f.title, value: f.form }))} value={bind("/form")}
        onChange={(e) => commit(model.patchShapes(doc(), [s.id], { form: e.context.value as Form }), "Change shape")} />
      {head("Colour")}
      {tones(s.tone, (tone) => commit(model.patchShapes(doc(), [s.id], { tone }), "Change colour"))}
      <CheckBox label="Fill with the colour" value={bind("/filled")} />
      {head("Size")}
      <Grid columns={2} gap={8}>
        <Cell><TextField label="Width" variant="number" value={bind("/w")} /></Cell>
        <Cell><TextField label="Height" variant="number" value={bind("/h")} /></Cell>
      </Grid>
      <KeyValue items={[
        { key: "Position", value: `${s.x}, ${s.y}`, mono: true },
        { key: "Group", value: frame ? frame.title : "none" },
        { key: "Lines", value: doc().links.filter((l) => l.from === s.id || l.to === s.id).length },
      ]} />
      <Divider />
      <Row gap={6}>
        <Button icon="copy-plus" label="Duplicate" onClick={() => duplicate()} />
        <Button icon="trash-2" label="Delete" variant="danger" onClick={() => removeSelected()} />
      </Row>
    </Column>
  );
}

function linkPanel(l: Link): Element {
  const d = doc();
  const set = (patch: Partial<Link>, label: string) => commit(model.patchLinks(doc(), [l.id], patch), label);
  return (
    <Column gap={8}>
      <Row align="center" gap={6}>
        <Text variant="h3" text="Line" />
        <Spacer />
        <Badge text={l.id} tone="muted" />
      </Row>
      <KeyValue items={[
        { key: "From", value: model.shapeOf(d, l.from)?.label ?? l.from },
        { key: "To", value: model.shapeOf(d, l.to)?.label ?? l.to },
      ]} />
      <TextField label="Label" value={bind("/label")} />
      {head("Route")}
      <Segmented options={options(["curve", "straight", "elbow"])} value={bind("/route")} onChange={(e) => set({ route: e.context.value as Route }, "Change route")} />
      {head("Stroke")}
      <Segmented options={options(["solid", "dashed", "dotted"])} value={bind("/dash")} onChange={(e) => set({ dash: e.context.value as Dash }, "Change stroke")} />
      {head("Arrow")}
      <Segmented options={options(["end", "both", "none"], { end: "One end", both: "Both ends", none: "None" })} value={bind("/arrow")} onChange={(e) => set({ arrow: e.context.value as Arrow }, "Change arrow")} />
      {head("Colour")}
      {tones(l.tone, (tone) => set({ tone }, "Change colour"))}
      <Divider />
      <Row gap={6}>
        <Button icon="arrow-left-right" label="Reverse" onClick={() => {
          const rest = model.remove(doc(), [l.id]);
          const [next, id] = model.connect(rest, l.to, l.from, { label: l.label, tone: l.tone, route: l.route, dash: l.dash, arrow: l.arrow });
          if (id) app.selection = [id];
          commit(next, "Reverse line");
        }} />
        <Button icon="trash-2" label="Delete" variant="danger" onClick={() => removeSelected()} />
      </Row>
    </Column>
  );
}

function framePanel(f: Frame, shapes: Shape[]): Element {
  return (
    <Column gap={8}>
      <Row align="center" gap={6}>
        <Text variant="h3" text="Group" />
        <Spacer />
        <Badge text={`${shapes.length} shapes`} tone="muted" />
      </Row>
      <TextField label="Title" value={bind("/label")} />
      {head("Colour")}
      {tones(f.tone, (tone) => commit(model.patchFrame(doc(), f.id, { tone }), "Change colour"))}
      {shapes.length > 1 ? arrange(shapes.length) : null}
      <Divider />
      <Row gap={6}>
        <Button icon="ungroup" label="Ungroup" onClick={() => ungroupSelected()} />
        <Button icon="trash-2" label="Delete" variant="danger" onClick={() => removeSelected()} />
      </Row>
    </Column>
  );
}

function manyPanel(shapes: Shape[], links: Link[]): Element {
  const same = shapes.length && shapes.every((s) => s.tone === shapes[0].tone) ? shapes[0].tone : null;
  const ids = shapes.map((s) => s.id);
  return (
    <Column gap={8}>
      <Row align="center" gap={6}>
        <Text variant="h3" text="Selection" />
        <Spacer />
        <Badge text={`${shapes.length} shapes`} tone="accent" />
        {links.length ? <Badge text={`${links.length} lines`} tone="muted" /> : null}
      </Row>
      {shapes.length > 1 ? arrange(shapes.length) : null}
      {shapes.length ? head("Colour") : null}
      {shapes.length ? tones(same, (tone) => commit(model.patchShapes(doc(), ids, { tone }), "Change colour")) : null}
      <Divider />
      <Row gap={6}>
        <Button icon="group" label="Group" onClick={() => groupSelected()} />
        <Button icon="copy-plus" label="Duplicate" onClick={() => duplicate()} />
      </Row>
      <Row gap={6}>
        <Button icon="trash-2" label="Delete" variant="danger" onClick={() => removeSelected()} />
      </Row>
    </Column>
  );
}

function diagramPanel(): Element {
  const d = doc();
  if (!d.shapes.length) {
    return <Empty icon="shapes" title="The board is empty" text="Choose a shape on the left and click the board, or open a template." />;
  }
  return (
    <Column gap={8}>
      <Text variant="h3" text="Diagram" />
      <TextField label="Name" value={bind("/name")} />
      <KeyValue items={[
        { key: "Shapes", value: d.shapes.length },
        { key: "Lines", value: d.links.length },
        { key: "Groups", value: d.frames.length },
        { key: "Flow", value: { TB: "Down", LR: "Right", BT: "Up", RL: "Left" }[d.direction] },
        { key: "History", value: `${app.history.past.length} steps` },
      ]} />
      {head("Board")}
      <CheckBox label="Show the grid" value={bind("/grid")} />
      <CheckBox label="Snap to 10 units" value={bind("/snap")} />
      <CheckBox label="Show the minimap" value={bind("/map")} />
      <Divider />
      {head("How to")}
      <Text variant="caption" tone="muted" text="Drag from a dot on the edge of a shape to another shape to join them." />
      <Text variant="caption" tone="muted" text="Drag on the ground to select many. Shift adds to the selection." />
      <Text variant="caption" tone="muted" text="Double-click a shape or a line to change its label." />
      <Text variant="caption" tone="muted" text="Ctrl+Z, Ctrl+C, Ctrl+V, Ctrl+D, Ctrl+G and Delete work on the board." />
    </Column>
  );
}

inspector.render(() => {
  const c = chosen();
  switch (c.kind) {
    case "shape": return shapePanel(c.shape);
    case "link": return linkPanel(c.link);
    case "frame": return framePanel(c.frame, c.shapes);
    case "many": return manyPanel(c.shapes, c.links);
    default: return diagramPanel();
  }
});

export function drawInspector(): void {
  fill(chosen());
  inspector.refresh();
}
