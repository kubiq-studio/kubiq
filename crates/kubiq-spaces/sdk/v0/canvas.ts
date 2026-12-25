// The canvas surface. The script holds the document. The interface holds a copy and reports what
// the user did. A user's move is put into the document before the handler runs.

import { send } from "./host";
import { guard } from "./globals";
import { Base, registry, schedule, surfaceId, embed } from "./surface";

const NODE = {
  x: 0, y: 0, w: 200, h: 72, shape: "card", tone: "default", filled: false, title: "", subtitle: "", text: "",
  icon: null, badges: [], progress: null, status: null, busy: false, group: null, follow: null, surface: null,
  locked: false, resizable: false, data: null,
};
const EDGE = {
  fromSide: "auto", toSide: "auto", label: "", tone: "default", route: "curve", dash: "solid", arrow: "end",
  animated: false, width: null,
};
const GROUP = {
  title: "", subtitle: "", tone: "default", icon: null, badges: [], x: 0, y: 0, w: 240, h: 160, layout: "free",
  columns: 2, gap: 10, pad: 14, solid: false, accepts: true, locked: false, group: null, data: null,
};
const OPTIONS = {
  grid: true, snap: 0, readonly: false, connect: false, locked: false, minimap: false, controls: true, fit: true,
  surfaceFrom: 0.55, detailFrom: 0.42,
};

function need(record: any, what: string): string {
  if (!record || typeof record.id !== "string" || !record.id) throw new TypeError(`A ${what} needs an id.`);
  return record.id;
}

function merge(defaults: any, old: any, patch: any): any {
  const out: any = { ...(old || defaults) };
  for (const k of Object.keys(patch)) if (patch[k] !== undefined) out[k] = patch[k];
  return out;
}

export class Canvas extends Base {
  static KIND = "canvas";
  readonly kind = "canvas";
  #nodes = new Map<string, any>();
  #edges = new Map<string, any>();
  #groups = new Map<string, any>();
  #options: any = { ...OPTIONS };
  /** What the interface showed last. `w` and `h` are 0 until it has drawn the canvas. */
  #view = { x: 0, y: 0, w: 0, h: 0, zoom: 1 };
  #selection: string[] = [];
  #ops: any[] = [];
  #slot = new Map<string, number>();
  #listeners = new Map<string, Set<Function>>();

  constructor(id: string, options?: any) {
    super(id);
    if (options) this.#options = merge(OPTIONS, null, options);
    this.#push({ op: "reset", doc: this.#doc() });
  }

  #doc(): any {
    return { nodes: [...this.#nodes.values()], edges: [...this.#edges.values()], groups: [...this.#groups.values()], options: this.#options };
  }

  /** Queue an operation. A second write of one record in the same turn replaces the first. */
  #push(op: any, key?: string): void {
    if (this.closed) throw new Error(`The surface "${this.id}" is closed.`);
    const at = key === undefined ? undefined : this.#slot.get(key);
    if (at !== undefined) this.#ops[at] = op;
    else {
      if (key === undefined) this.#slot.clear();
      else this.#slot.set(key, this.#ops.length);
      this.#ops.push(op);
    }
    schedule(this);
  }

  node(node: any): void {
    const id = need(node, "node");
    const patch = { ...node };
    if (patch.surface !== undefined && patch.surface !== null) {
      patch.surface = surfaceId(patch.surface);
      embed(patch.surface);
    }
    const next = Object.freeze(merge(NODE, this.#nodes.get(id), patch));
    this.#nodes.set(id, next);
    this.#push({ op: "node", node: next }, "n:" + id);
  }

  edge(edge: any): void {
    const id = need(edge, "edge");
    const next = Object.freeze(merge(EDGE, this.#edges.get(id), edge));
    if (typeof next.from !== "string" || typeof next.to !== "string") throw new TypeError(`The edge "${id}" needs "from" and "to".`);
    this.#edges.set(id, next);
    this.#push({ op: "edge", edge: next }, "e:" + id);
  }

  group(group: any): void {
    const id = need(group, "group");
    const next = Object.freeze(merge(GROUP, this.#groups.get(id), group));
    this.#groups.set(id, next);
    this.#push({ op: "group", group: next }, "g:" + id);
  }

  remove(...ids: string[]): void {
    const gone = new Set(ids.flat());
    if (!gone.size) return;
    for (const id of gone) { this.#nodes.delete(id); this.#edges.delete(id); this.#groups.delete(id); }
    for (const [id, e] of this.#edges) if (gone.has(e.from) || gone.has(e.to)) this.#edges.delete(id);
    this.#selection = this.#selection.filter((id) => !gone.has(id));
    this.#push({ op: "remove", ids: [...gone] });
    // A node of a removed group stays, outside any group.
    for (const [id, n] of this.#nodes) if (n.group !== null && gone.has(n.group)) this.node({ id, group: null });
    for (const [id, g] of this.#groups) if (g.group !== null && gone.has(g.group)) this.group({ id, group: null });
  }

  reset(doc: any = {}): void {
    this.#nodes.clear(); this.#edges.clear(); this.#groups.clear();
    for (const n of doc.nodes || []) {
      const patch = { ...n };
      if (patch.surface !== undefined && patch.surface !== null) { patch.surface = surfaceId(patch.surface); embed(patch.surface); }
      this.#nodes.set(need(n, "node"), Object.freeze(merge(NODE, null, patch)));
    }
    for (const e of doc.edges || []) this.#edges.set(need(e, "edge"), Object.freeze(merge(EDGE, null, e)));
    for (const g of doc.groups || []) this.#groups.set(need(g, "group"), Object.freeze(merge(GROUP, null, g)));
    if (doc.options) this.#options = merge(OPTIONS, null, doc.options);
    this.#selection = [];
    this.#ops = [];
    this.#push({ op: "reset", doc: this.#doc() });
  }

  order(ids: string[]): void {
    const next = new Map<string, any>();
    for (const id of ids) { const n = this.#nodes.get(id); if (n) next.set(id, n); }
    for (const [id, n] of this.#nodes) if (!next.has(id)) next.set(id, n);
    this.#nodes = next;
    this.#push({ op: "order", ids: [...ids] });
  }

  options(options: any): void {
    this.#options = merge(OPTIONS, this.#options, options);
    this.#push({ op: "options", options: this.#options }, "options");
  }

  getNode(id: string) { return this.#nodes.get(id); }
  getEdge(id: string) { return this.#edges.get(id); }
  getGroup(id: string) { return this.#groups.get(id); }
  get nodes() { return [...this.#nodes.values()]; }
  get edges() { return [...this.#edges.values()]; }
  get groups() { return [...this.#groups.values()]; }
  get selection() { return [...this.#selection]; }

  select(ids: string[]): void {
    this.#selection = [...ids];
    this.#push({ op: "select", ids: this.#selection }, "select");
  }

  fit(options: { ids?: string[]; align?: string } = {}): void {
    if (Array.isArray(options)) throw new TypeError("`fit` takes an object: fit({ ids: [...] }).");
    this.#push({ op: "fit", ids: [...(options.ids ?? [])], align: options.align ?? "centre" });
  }

  get viewport() { return { ...this.#view }; }

  view(view: { x?: number; y?: number; zoom?: number }): void {
    const old = this.#view;
    const { x, y, zoom } = merge(old, old, view);
    this.#view = { x, y, w: old.w * old.zoom / zoom, h: old.h * old.zoom / zoom, zoom };
    this.#push({ op: "view", view: { x, y, zoom } }, "view");
  }

  on(name: string, fn: (event: any) => void) {
    let set = this.#listeners.get(name);
    if (!set) this.#listeners.set(name, (set = new Set()));
    set.add(fn);
    return () => { set!.delete(fn); };
  }

  #place(id: string): { x: number; y: number; group: string | null; index: number | null } | null {
    const n = this.#nodes.get(id);
    if (!n) return null;
    let index = 0;
    for (const other of this.#nodes.values()) {
      if (other === n) break;
      if (other.group === n.group) index++;
    }
    return { x: n.x, y: n.y, group: n.group, index: n.group === null ? null : index };
  }

  #move(m: { id: string; x: number; y: number; group: string | null; index: number | null }): void {
    const moved = Object.freeze({ ...this.#nodes.get(m.id), x: m.x, y: m.y, group: m.group });
    if (m.index === null) { this.#nodes.set(m.id, moved); return; }
    const rest = [...this.#nodes.values()].filter((n) => n.id !== m.id);
    const mates: number[] = [];
    rest.forEach((n, i) => { if (n.group === m.group) mates.push(i); });
    const at = m.index < mates.length ? mates[m.index] : mates.length ? mates[mates.length - 1] + 1 : rest.length;
    rest.splice(at, 0, moved);
    this.#nodes = new Map(rest.map((n) => [n.id, n]));
  }

  /** What the user did. The document takes the change first, then the handlers hear of it. */
  _event(event: any): void {
    let out = event;
    switch (event.type) {
      case "move": {
        // Every `from` is the place before the gesture, so read them all before the first change.
        const nodes = event.nodes.filter((m: any) => this.#nodes.has(m.id))
          .map((m: any) => ({ ...m, group: m.group ?? null, index: m.index ?? null, from: this.#place(m.id) }));
        const groups = event.groups.filter((m: any) => this.#groups.has(m.id));
        if (!nodes.length && !groups.length) return;
        for (const m of nodes) this.#move(m);
        for (const m of groups) this.#groups.set(m.id, Object.freeze({ ...this.#groups.get(m.id), x: m.x, y: m.y }));
        out = { type: "move", nodes, groups };
        break;
      }
      case "resize": {
        const n = this.#nodes.get(event.id);
        const g = this.#groups.get(event.id);
        if (n) this.#nodes.set(event.id, Object.freeze({ ...n, w: event.w, h: event.h }));
        else if (g) this.#groups.set(event.id, Object.freeze({ ...g, w: event.w, h: event.h }));
        break;
      }
      case "select": this.#selection = [...event.ids]; break;
      case "view": {
        const { x, y, w, h, zoom, resized, own } = event;
        this.#view = { x, y, w, h, zoom };
        // The script did this itself. To tell it would let a handler that fits call itself.
        if (own) return;
        out = { type: "view", x, y, w, h, zoom, resized };
        break;
      }
    }
    const set = this.#listeners.get(event.type);
    if (!set) return;
    const { type, ...payload } = out;
    for (const fn of [...set]) guard(fn, payload);
  }

  _flush(): void {
    if (this.closed || !this.#ops.length) return;
    const ops = this.#ops;
    this.#ops = [];
    this.#slot.clear();
    send("canvas", { surface: this.id, ops });
  }

  _inspect(): any {
    return { document: this.#doc(), viewport: this.#view, selection: this.#selection, listeners: [...this.#listeners.keys()] };
  }
}

export function canvas(id: string, options?: any): Canvas {
  const old = registry.get(id);
  if (old) {
    if (old.kind !== "canvas") throw new Error(`The surface "${id}" exists and is a ${old.kind} surface.`);
    if (options) (old as Canvas).options(options);
    return old as Canvas;
  }
  return new Canvas(id, options);
}
