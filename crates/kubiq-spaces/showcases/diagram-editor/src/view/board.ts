// The board: the diagram as a canvas, and what the pointer and the keys do to it.

import { ui, type CanvasNode, type CanvasEdge, type CanvasGroup } from "kubiq";
import * as model from "../model";
import type { Shape, Link, Frame } from "../model";
import { app, doc, commit, select, addAt, redo, removeSelected, copySelected, cut, pasteClip, setTool } from "../app";

export const board = ui.canvas("board", { connect: true, minimap: app.map, controls: true, snap: app.snap, grid: app.grid });

function node(s: Shape): CanvasNode {
  const worded = s.form === "note" || s.form === "text";
  return {
    id: s.id, x: s.x, y: s.y, w: s.w, h: s.h, shape: s.form, tone: s.tone, filled: s.filled, group: s.frame,
    title: s.label, subtitle: worded ? "" : s.note, text: worded ? s.note : "", resizable: true,
  };
}

function edge(l: Link): CanvasEdge {
  return {
    id: l.id, from: l.from, to: l.to, label: l.label, tone: l.tone, route: l.route, dash: l.dash, arrow: l.arrow,
    fromSide: l.fromSide, toSide: l.toSide,
  };
}

function fence(f: Frame): CanvasGroup {
  return { id: f.id, title: f.title, tone: f.tone, layout: "free", pad: 22, icon: "group" };
}

/** What the board holds now, by id, as text. Only a record that differs is sent. */
let drawn = new Map<string, string>();

export function drawBoard(): void {
  const d = doc();
  const next = new Map<string, string>();
  const put = <T extends { id: string }>(record: T, send: (r: T) => void) => {
    const text = JSON.stringify(record);
    next.set(record.id, text);
    if (drawn.get(record.id) !== text) send(record);
  };
  // Frames first: a node names its group.
  for (const f of d.frames) put(fence(f), (r) => board.group(r));
  for (const s of d.shapes) put(node(s), (r) => board.node(r));
  for (const l of d.links) put(edge(l), (r) => board.edge(r));
  const gone = [...drawn.keys()].filter((id) => !next.has(id));
  if (gone.length) board.remove(...gone);
  drawn = next;
  board.options({ snap: app.snap, grid: app.grid, minimap: app.map });
  if (JSON.stringify(board.selection) !== JSON.stringify(app.selection)) board.select(app.selection);
  if (app.refit) { app.refit = false; board.fit(); }
}

// ── what the user did ─────────────────────────────────────────────────────────

board.on("select", (e) => select(e.ids));

board.on("move", (e) => {
  let d = doc();
  // One event for the whole drag is one step of the history.
  for (const m of e.nodes) {
    // A drop inside a fence puts the shape into that frame, and a drop outside takes it out.
    const frame = m.group !== null && model.frameOf(d, m.group) ? m.group : null;
    // The board forgets what it holds for this node: it moved there by itself.
    drawn.delete(m.id);
    d = model.patchShapes(d, [m.id], { x: Math.round(m.x), y: Math.round(m.y), frame });
  }
  // A frame that lost its last shape goes too.
  if (e.nodes.some((m) => m.group !== m.from.group)) d = model.remove(d, []);
  commit(d, "Move");
});

board.on("resize", (e) => {
  drawn.delete(e.id);
  commit(model.resize(doc(), e.id, e.w, e.h), "Resize");
});

board.on("connect", (e) => {
  const [next, id] = model.connect(doc(), e.from, e.to, { fromSide: e.fromSide, toSide: e.toSide });
  if (!id) { ui.toast("A line joins two shapes. A group is not an end.", "warning"); return; }
  app.selection = [id];
  commit(next, "Connect");
  select([id]);
});

board.on("delete", (e) => { app.selection = e.ids; removeSelected(); });

board.on("ground", (e) => {
  if (app.tool) addAt(app.tool, e);
  else if (e.double) addAt("rect", e);
});

board.on("open", async (e) => {
  const d = doc();
  const s = model.shapeOf(d, e.id);
  const l = model.linkOf(d, e.id);
  const f = model.frameOf(d, e.id);
  const now = s?.label ?? l?.label ?? f?.title ?? "";
  const text = await ui.prompt({ title: s ? "Label of the shape" : l ? "Label of the line" : "Title of the group", value: now, placeholder: "Label" });
  if (text === null || text === now) return;
  if (s) commit(model.patchShapes(doc(), [e.id], { label: text }), "Change label");
  else if (l) commit(model.patchLinks(doc(), [e.id], { label: text }), "Change label");
  else if (f) commit(model.patchFrame(doc(), e.id, { title: text }), "Rename group");
});

// Undo and the other shortcuts of the program are commands (`main.tsx`), and only a key that no
// command takes comes here. Copy and paste mean the board only while the board has the keyboard.
const KEYS: Record<string, () => void> = {
  "mod+c": copySelected, "mod+x": cut, "mod+v": pasteClip, "mod+y": redo, escape: () => setTool(null),
};
board.on("key", (e) => KEYS[e.key]?.());

/** The middle of what the user sees, or a little beside it when a shape stands there. */
export function centre(): { x: number; y: number } {
  const v = board.viewport;
  let at = { x: v.x + v.w / 2, y: v.y + v.h / 2 };
  const taken = () => doc().shapes.some((s) => Math.hypot(s.x + s.w / 2 - at.x, s.y + s.h / 2 - at.y) < 20);
  while (taken()) at = { x: at.x + 30, y: at.y + 30 };
  return at;
}
