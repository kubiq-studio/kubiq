// The editor's state and its commands. The views call these and draw what `app` holds. All the
// rules of a diagram are in `model.ts`, `history.ts`, `arrange.ts` and `layout.ts`.

import { state } from "kubiq";
import * as model from "./model";
import type { Diagram, Form, Direction, Clip } from "./model";
import * as history from "./history";
import { align, distribute, type Align, type Axis } from "./arrange";
import { autoLayout } from "./layout";
import { TEMPLATES } from "./templates";

function laidOut(d: Diagram): Diagram {
  return model.place(d, autoLayout(d, { direction: d.direction }));
}

const saved = state.get<Diagram | null>("diagram", null);
const settings = state.get("settings", { snap: 10, grid: true, map: false });

export const app = {
  history: history.start<Diagram>(saved ?? laidOut(TEMPLATES[1].build())),
  selection: [] as string[],
  /** The shape that the next click on the board places. */
  tool: null as Form | null,
  clip: null as Clip | null,
  pastes: 0,
  snap: settings.snap as number,
  grid: settings.grid as boolean,
  map: settings.map === true,
  /** True after an edit that asks the board to show everything again. */
  refit: false,
  restored: saved !== null,
  /** The last thing that happened, for the status line. */
  note: saved !== null ? "Restored from the last run" : "",
};

/** Set by `main.tsx`: draw every view again. */
export const hooks = { redraw: () => {} };

export const doc = () => app.history.present;

function keep(): void {
  state.set("diagram", doc());
  state.set("settings", { snap: app.snap, grid: app.grid, map: app.map });
}

/** Record an edit. `run` joins it to the edit before when that had the same key a moment ago. */
export function commit(next: Diagram, label: string, run?: string, within?: number): void {
  if (next === doc()) return;
  app.history = history.push(app.history, next, label, run ? { key: run, at: performance.now(), within } : undefined);
  app.note = label;
  keep();
  hooks.redraw();
}

/** After a step through the history: when most shapes are others, it is another diagram. Show it whole. */
function turned(before: Diagram): void {
  const now = new Set(doc().shapes.map((s) => s.id));
  const kept = before.shapes.filter((s) => now.has(s.id)).length;
  if (kept * 2 < Math.max(before.shapes.length, now.size)) app.refit = true;
  alive();
}

function alive(): void {
  const d = doc();
  const ids = new Set([...d.shapes.map((s) => s.id), ...d.links.map((l) => l.id), ...d.frames.map((f) => f.id)]);
  app.selection = app.selection.filter((id) => ids.has(id));
}

export function undo(): void {
  if (!history.canUndo(app.history)) return;
  const label = history.undoLabel(app.history);
  const before = doc();
  app.history = history.undo(app.history);
  app.note = `Undid: ${label}`;
  turned(before); keep(); hooks.redraw();
}

export function redo(): void {
  if (!history.canRedo(app.history)) return;
  const label = history.redoLabel(app.history);
  const before = doc();
  app.history = history.redo(app.history);
  app.note = `Redid: ${label}`;
  turned(before); keep(); hooks.redraw();
}

export function select(ids: string[]): void {
  app.selection = ids;
  hooks.redraw();
}

export function setTool(form: Form | null): void {
  app.tool = form;
  hooks.redraw();
}

export function addAt(form: Form, at: { x: number; y: number }): void {
  const [next, id] = model.addShape(doc(), form, at, app.snap);
  app.selection = [id];
  app.tool = null;
  commit(next, `Add ${model.formOf(form).title.toLowerCase()}`);
}

export function removeSelected(): void {
  if (!app.selection.length) return;
  const n = app.selection.length;
  const next = model.remove(doc(), app.selection);
  app.selection = [];
  commit(next, n === 1 ? "Delete" : `Delete ${n} items`);
}

export function copySelected(): boolean {
  const clip = model.copy(doc(), app.selection);
  if (!clip.shapes.length) return false;
  app.clip = clip;
  app.pastes = 0;
  hooks.redraw();
  return true;
}

export function pasteClip(): void {
  if (!app.clip) return;
  app.pastes += 1;
  const [next, ids] = model.paste(doc(), app.clip, 24 * app.pastes);
  app.selection = ids;
  commit(next, ids.length === 1 ? "Paste" : `Paste ${ids.length} shapes`);
}

export function duplicate(): void {
  if (copySelected()) pasteClip();
}

export function cut(): void {
  if (copySelected()) removeSelected();
}

export function groupSelected(): void {
  const shapes = model.shapesIn(doc(), app.selection);
  if (shapes.length < 2) return;
  const [next, id] = model.group(doc(), shapes.map((s) => s.id));
  if (id) app.selection = [id];
  commit(next, "Group");
}

export function ungroupSelected(): void {
  const next = model.ungroup(doc(), app.selection);
  app.selection = model.shapesIn(doc(), app.selection).map((s) => s.id);
  commit(next, "Ungroup");
}

export function alignSelected(how: Align): void {
  commit(model.place(doc(), align(model.shapesIn(doc(), app.selection), how)), `Align ${how}`);
}

export function distributeSelected(axis: Axis): void {
  commit(model.place(doc(), distribute(model.shapesIn(doc(), app.selection), axis)), `Distribute ${axis === "horizontal" ? "across" : "down"}`);
}

/** Auto-layout by dagre. The top left corner of the diagram stays where it is. */
export function tidy(direction?: Direction): void {
  let d = doc();
  if (direction && direction !== d.direction) d = { ...d, direction };
  const before = model.bounds(d.shapes);
  const next = model.place(d, autoLayout(d, { direction: d.direction }, before ? { x: before.x, y: before.y } : undefined));
  app.refit = true;
  commit(next, `Auto-layout ${d.direction}`);
}

export function loadTemplate(id: string): void {
  const t = TEMPLATES.find((x) => x.id === id);
  if (!t) return;
  app.selection = [];
  app.refit = true;
  commit(laidOut(t.build()), `Open "${t.title}"`);
}

export function clearAll(): void {
  app.selection = [];
  commit(model.empty(), "New diagram");
}

/** Replace the diagram with its text form. Answers the error, or null when the text was read. */
export function importText(text: string): string | null {
  const read = model.parse(text);
  if (!read.ok) return read.error;
  app.selection = [];
  app.refit = true;
  commit(read.placed ? read.diagram : laidOut(read.diagram), `Import "${read.diagram.name}"`);
  return null;
}

export function setOptions(patch: { snap?: number; grid?: boolean; map?: boolean }): void {
  if (patch.snap !== undefined) app.snap = patch.snap;
  if (patch.grid !== undefined) app.grid = patch.grid;
  if (patch.map !== undefined) app.map = patch.map;
  keep();
  hooks.redraw();
}
