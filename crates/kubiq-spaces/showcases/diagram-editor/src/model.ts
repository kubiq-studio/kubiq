// The diagram document and every edit of it. Pure: no `kubiq` import, no clock, no random number.
// Each edit takes a document and returns a new one. The old one is never changed, so the undo
// stack can keep it.

export type Tone = "default" | "accent" | "success" | "warning" | "danger" | "info" | "muted"
  | "chart-1" | "chart-2" | "chart-3" | "chart-4";
export type Form = "rect" | "round" | "diamond" | "ellipse" | "cylinder" | "hexagon" | "note" | "card" | "text";
export type Route = "curve" | "straight" | "elbow";
export type Dash = "solid" | "dashed" | "dotted";
export type Arrow = "none" | "end" | "both";
export type Side = "auto" | "top" | "right" | "bottom" | "left";
export type Direction = "TB" | "LR" | "BT" | "RL";

export interface Shape {
  id: string; form: Form; x: number; y: number; w: number; h: number;
  label: string; note: string; tone: Tone; filled: boolean; frame: string | null;
}
export interface Link {
  id: string; from: string; to: string; label: string; tone: Tone;
  route: Route; dash: Dash; arrow: Arrow; fromSide: Side; toSide: Side;
}
export interface Frame { id: string; title: string; tone: Tone }
export interface Diagram {
  name: string; direction: Direction; next: number;
  shapes: Shape[]; links: Link[]; frames: Frame[];
}
export interface Rect { x: number; y: number; w: number; h: number }

export const TONES: Tone[] = ["default", "accent", "info", "success", "warning", "danger", "chart-2", "chart-3", "chart-4", "muted"];
export const DIRECTIONS: Direction[] = ["TB", "LR", "BT", "RL"];

/** What the palette offers. `w` and `h` are the size of a new shape. */
export const FORMS: Array<{ form: Form; title: string; short?: string; hint: string; w: number; h: number }> = [
  { form: "rect", title: "Process", hint: "A step", w: 160, h: 60 },
  { form: "diamond", title: "Decision", short: "If", hint: "A question with two ways out", w: 150, h: 90 },
  { form: "round", title: "Terminator", hint: "A start, an end or a state", w: 140, h: 50 },
  { form: "ellipse", title: "Actor", hint: "A person or an outside system", w: 130, h: 70 },
  { form: "cylinder", title: "Database", hint: "A store", w: 120, h: 90 },
  { form: "hexagon", title: "Queue", hint: "A queue or a topic", w: 150, h: 60 },
  { form: "card", title: "Service", hint: "A component with a subtitle", w: 180, h: 68 },
  { form: "note", title: "Note", hint: "A remark", w: 170, h: 90 },
  { form: "text", title: "Text", hint: "A caption with no outline", w: 180, h: 40 },
];

export function formOf(form: Form) {
  return FORMS.find((f) => f.form === form) ?? FORMS[0];
}

export function empty(name = "Untitled"): Diagram {
  return { name, direction: "TB", next: 1, shapes: [], links: [], frames: [] };
}

const snapTo = (v: number, step: number) => (step > 0 ? Math.round(v / step) * step : Math.round(v));

// ── lookups ───────────────────────────────────────────────────────────────────

export const shapeOf = (d: Diagram, id: string) => d.shapes.find((s) => s.id === id);
export const linkOf = (d: Diagram, id: string) => d.links.find((l) => l.id === id);
export const frameOf = (d: Diagram, id: string) => d.frames.find((f) => f.id === id);

/** The shapes that an id list names: the shapes themselves and those inside the frames. */
export function shapesIn(d: Diagram, ids: readonly string[]): Shape[] {
  const set = new Set(ids);
  return d.shapes.filter((s) => set.has(s.id) || (s.frame !== null && set.has(s.frame)));
}

export function bounds(rects: readonly Rect[]): Rect | null {
  if (!rects.length) return null;
  const x = Math.min(...rects.map((r) => r.x));
  const y = Math.min(...rects.map((r) => r.y));
  return { x, y, w: Math.max(...rects.map((r) => r.x + r.w)) - x, h: Math.max(...rects.map((r) => r.y + r.h)) - y };
}

// ── edits ─────────────────────────────────────────────────────────────────────

/** A new shape with its centre at a point. Answers the document and the id. */
export function addShape(d: Diagram, form: Form, at: { x: number; y: number }, snap = 0, more: Partial<Shape> = {}): [Diagram, string] {
  const f = formOf(form);
  const id = `s${d.next}`;
  const shape: Shape = {
    id, form, w: f.w, h: f.h, x: snapTo(at.x - f.w / 2, snap), y: snapTo(at.y - f.h / 2, snap),
    label: f.title, note: "", tone: "default", filled: false, frame: null, ...more,
  };
  return [{ ...d, next: d.next + 1, shapes: [...d.shapes, shape] }, id];
}

export function patchShapes(d: Diagram, ids: readonly string[], patch: Partial<Omit<Shape, "id">>): Diagram {
  const set = new Set(ids);
  return { ...d, shapes: d.shapes.map((s) => (set.has(s.id) ? { ...s, ...patch } : s)) };
}

export function patchLinks(d: Diagram, ids: readonly string[], patch: Partial<Omit<Link, "id" | "from" | "to">>): Diagram {
  const set = new Set(ids);
  return { ...d, links: d.links.map((l) => (set.has(l.id) ? { ...l, ...patch } : l)) };
}

export function patchFrame(d: Diagram, id: string, patch: Partial<Omit<Frame, "id">>): Diagram {
  return { ...d, frames: d.frames.map((f) => (f.id === id ? { ...f, ...patch } : f)) };
}

/** Put shapes at new places. A shape that the map does not name stays. */
export function place(d: Diagram, at: ReadonlyMap<string, { x: number; y: number }>): Diagram {
  return { ...d, shapes: d.shapes.map((s) => { const p = at.get(s.id); return p ? { ...s, x: p.x, y: p.y } : s; }) };
}

export function resize(d: Diagram, id: string, w: number, h: number): Diagram {
  return patchShapes(d, [id], { w: Math.max(40, Math.round(w)), h: Math.max(28, Math.round(h)) });
}

/** A link between two shapes. The same pair in the same direction is not joined twice. */
export function connect(d: Diagram, from: string, to: string, more: Partial<Link> = {}): [Diagram, string | null] {
  if (from === to || !shapeOf(d, from) || !shapeOf(d, to)) return [d, null];
  const twin = d.links.find((l) => l.from === from && l.to === to);
  if (twin) return [d, twin.id];
  const id = `l${d.next}`;
  const link: Link = {
    id, from, to, label: "", tone: "default", route: "curve", dash: "solid", arrow: "end", fromSide: "auto", toSide: "auto", ...more,
  };
  return [{ ...d, next: d.next + 1, links: [...d.links, link] }, id];
}

/** Remove shapes, links and frames. A link goes with its shape. The shapes of a frame go with it. */
export function remove(d: Diagram, ids: readonly string[]): Diagram {
  const set = new Set(ids);
  for (const s of d.shapes) if (s.frame !== null && set.has(s.frame)) set.add(s.id);
  const shapes = d.shapes.filter((s) => !set.has(s.id));
  const links = d.links.filter((l) => !set.has(l.id) && !set.has(l.from) && !set.has(l.to));
  return dropEmptyFrames({ ...d, shapes, links, frames: d.frames.filter((f) => !set.has(f.id)) });
}

function dropEmptyFrames(d: Diagram): Diagram {
  const used = new Set(d.shapes.map((s) => s.frame));
  const frames = d.frames.filter((f) => used.has(f.id));
  return frames.length === d.frames.length ? d : { ...d, frames };
}

/** Put shapes into a new frame. Answers the document and the id of the frame. */
export function group(d: Diagram, ids: readonly string[], title = "Group"): [Diagram, string | null] {
  const set = new Set(ids);
  if (!d.shapes.some((s) => set.has(s.id))) return [d, null];
  const id = `g${d.next}`;
  const shapes = d.shapes.map((s) => (set.has(s.id) ? { ...s, frame: id } : s));
  return [dropEmptyFrames({ ...d, next: d.next + 1, shapes, frames: [...d.frames, { id, title, tone: "default" as Tone }] }), id];
}

/** Take the frames away and keep their shapes. An id can name a frame or a shape inside one. */
export function ungroup(d: Diagram, ids: readonly string[]): Diagram {
  const gone = new Set<string>();
  for (const id of ids) {
    if (frameOf(d, id)) gone.add(id);
    const s = shapeOf(d, id);
    if (s && s.frame !== null) gone.add(s.frame);
  }
  if (!gone.size) return d;
  return {
    ...d,
    shapes: d.shapes.map((s) => (s.frame !== null && gone.has(s.frame) ? { ...s, frame: null } : s)),
    frames: d.frames.filter((f) => !gone.has(f.id)),
  };
}

/** What copy takes: the shapes, the links that run between them, and the frames that are whole. */
export interface Clip { shapes: Shape[]; links: Link[]; frames: Frame[] }

export function copy(d: Diagram, ids: readonly string[]): Clip {
  const shapes = shapesIn(d, ids);
  const set = new Set(shapes.map((s) => s.id));
  const whole = d.frames.filter((f) => d.shapes.filter((s) => s.frame === f.id).every((s) => set.has(s.id)) && shapes.some((s) => s.frame === f.id));
  return { shapes, links: d.links.filter((l) => set.has(l.from) && set.has(l.to)), frames: whole };
}

/** Add a clip with new ids, moved by an offset. Answers the document and the new shape ids. */
export function paste(d: Diagram, clip: Clip, offset = 24): [Diagram, string[]] {
  if (!clip.shapes.length) return [d, []];
  let next = d.next;
  const ids = new Map<string, string>();
  const frames = clip.frames.map((f) => { const id = `g${next++}`; ids.set(f.id, id); return { ...f, id }; });
  const shapes = clip.shapes.map((s) => {
    const id = `s${next++}`;
    ids.set(s.id, id);
    return { ...s, id, x: s.x + offset, y: s.y + offset, frame: s.frame !== null ? ids.get(s.frame) ?? null : null };
  });
  const links = clip.links.map((l) => ({ ...l, id: `l${next++}`, from: ids.get(l.from)!, to: ids.get(l.to)! }));
  return [
    { ...d, next, shapes: [...d.shapes, ...shapes], links: [...d.links, ...links], frames: [...d.frames, ...frames] },
    shapes.map((s) => s.id),
  ];
}

// ── text form ─────────────────────────────────────────────────────────────────

export const FORMAT = "kubiq.diagram/1";

export function serialise(d: Diagram): string {
  const body = {
    format: FORMAT, name: d.name, direction: d.direction,
    frames: d.frames,
    shapes: d.shapes.map((s) => {
      const out: Record<string, unknown> = { id: s.id, form: s.form, label: s.label, x: s.x, y: s.y, w: s.w, h: s.h };
      if (s.note) out.note = s.note;
      if (s.tone !== "default") out.tone = s.tone;
      if (s.filled) out.filled = true;
      if (s.frame !== null) out.frame = s.frame;
      return out;
    }),
    links: d.links.map((l) => {
      const out: Record<string, unknown> = { id: l.id, from: l.from, to: l.to };
      if (l.label) out.label = l.label;
      if (l.tone !== "default") out.tone = l.tone;
      if (l.route !== "curve") out.route = l.route;
      if (l.dash !== "solid") out.dash = l.dash;
      if (l.arrow !== "end") out.arrow = l.arrow;
      if (l.fromSide !== "auto") out.fromSide = l.fromSide;
      if (l.toSide !== "auto") out.toSide = l.toSide;
      return out;
    }),
  };
  // One record on a line: a diagram of forty shapes stays readable.
  const rows = (list: unknown[]) => (list.length ? `[\n${list.map((r) => `    ${JSON.stringify(r)}`).join(",\n")}\n  ]` : "[]");
  return [
    "{",
    `  "format": ${JSON.stringify(body.format)},`,
    `  "name": ${JSON.stringify(body.name)},`,
    `  "direction": ${JSON.stringify(body.direction)},`,
    `  "frames": ${rows(body.frames)},`,
    `  "shapes": ${rows(body.shapes)},`,
    `  "links": ${rows(body.links)}`,
    "}",
  ].join("\n");
}

export type Parsed = { ok: true; diagram: Diagram; placed: boolean } | { ok: false; error: string };

const oneOf = <T extends string>(v: unknown, list: readonly T[], fallback: T): T => (list.includes(v as T) ? (v as T) : fallback);
const num = (v: unknown, fallback: number) => (typeof v === "number" && Number.isFinite(v) ? v : fallback);
const ALL_TONES: Tone[] = [...TONES, "chart-1"];

/**
 * Read the text form. It is strict about structure (ids, the ends of a link) and forgiving about
 * style: an unknown tone is the default tone. `placed` is false when no shape has a position,
 * so the caller can run the auto-layout.
 */
export function parse(text: string): Parsed {
  let raw: any;
  try { raw = JSON.parse(text); } catch (e) { return { ok: false, error: `Not JSON: ${(e as Error).message}` }; }
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return { ok: false, error: "The document must be an object." };
  if (raw.format !== undefined && raw.format !== FORMAT) return { ok: false, error: `Unknown format "${raw.format}". This editor reads ${FORMAT}.` };
  if (!Array.isArray(raw.shapes)) return { ok: false, error: "\"shapes\" must be a list." };
  const seen = new Set<string>();
  const frames: Frame[] = [];
  for (const [i, f] of (Array.isArray(raw.frames) ? raw.frames : []).entries()) {
    if (!f || typeof f.id !== "string" || !f.id) return { ok: false, error: `Frame ${i + 1} has no id.` };
    if (seen.has(f.id)) return { ok: false, error: `The id "${f.id}" is used twice.` };
    seen.add(f.id);
    frames.push({ id: f.id, title: typeof f.title === "string" ? f.title : f.id, tone: oneOf(f.tone, ALL_TONES, "default") });
  }
  const frameIds = new Set(frames.map((f) => f.id));
  const shapes: Shape[] = [];
  let placed = false;
  for (const [i, s] of raw.shapes.entries()) {
    if (!s || typeof s.id !== "string" || !s.id) return { ok: false, error: `Shape ${i + 1} has no id.` };
    if (seen.has(s.id)) return { ok: false, error: `The id "${s.id}" is used twice.` };
    seen.add(s.id);
    if (s.frame !== undefined && s.frame !== null && !frameIds.has(s.frame)) return { ok: false, error: `Shape "${s.id}" names the frame "${s.frame}", which does not exist.` };
    const form = oneOf<Form>(s.form, FORMS.map((f) => f.form), "rect");
    const f = formOf(form);
    if (typeof s.x === "number" || typeof s.y === "number") placed = true;
    shapes.push({
      id: s.id, form, x: num(s.x, 0), y: num(s.y, 0), w: Math.max(40, num(s.w, f.w)), h: Math.max(28, num(s.h, f.h)),
      label: typeof s.label === "string" ? s.label : s.id, note: typeof s.note === "string" ? s.note : "",
      tone: oneOf(s.tone, ALL_TONES, "default"), filled: s.filled === true, frame: s.frame ?? null,
    });
  }
  const shapeIds = new Set(shapes.map((s) => s.id));
  const links: Link[] = [];
  for (const [i, l] of (Array.isArray(raw.links) ? raw.links : []).entries()) {
    if (!l || typeof l.from !== "string" || typeof l.to !== "string") return { ok: false, error: `Link ${i + 1} needs "from" and "to".` };
    for (const end of [l.from, l.to]) if (!shapeIds.has(end)) return { ok: false, error: `Link ${i + 1} names the shape "${end}", which does not exist.` };
    const id = typeof l.id === "string" && l.id && !seen.has(l.id) ? l.id : `l${i + 1}_${l.from}_${l.to}`;
    if (seen.has(id)) return { ok: false, error: `The id "${id}" is used twice.` };
    seen.add(id);
    links.push({
      id, from: l.from, to: l.to, label: typeof l.label === "string" ? l.label : "", tone: oneOf(l.tone, ALL_TONES, "default"),
      route: oneOf<Route>(l.route, ["curve", "straight", "elbow"], "curve"), dash: oneOf<Dash>(l.dash, ["solid", "dashed", "dotted"], "solid"),
      arrow: oneOf<Arrow>(l.arrow, ["none", "end", "both"], "end"),
      fromSide: oneOf<Side>(l.fromSide, ["auto", "top", "right", "bottom", "left"], "auto"),
      toSide: oneOf<Side>(l.toSide, ["auto", "top", "right", "bottom", "left"], "auto"),
    });
  }
  // New ids must not meet an old one: start after the largest number in use.
  let next = 1;
  for (const id of seen) { const m = /(\d+)$/.exec(id); if (m) next = Math.max(next, Number(m[1]) + 1); }
  const diagram: Diagram = {
    name: typeof raw.name === "string" && raw.name ? raw.name : "Imported", direction: oneOf<Direction>(raw.direction, DIRECTIONS, "TB"),
    next, shapes, links, frames,
  };
  return { ok: true, diagram: dropEmptyFrames(diagram), placed };
}
