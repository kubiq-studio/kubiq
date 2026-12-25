// Align and distribute. Pure: no `kubiq` import. Each function takes boxes and answers new
// places by id. A box that would not move is left out of the answer.

export interface Box { id: string; x: number; y: number; w: number; h: number }
export type Places = Map<string, { x: number; y: number }>;
export type Align = "left" | "centre" | "right" | "top" | "middle" | "bottom";
export type Axis = "horizontal" | "vertical";

function moved(boxes: readonly Box[], to: (b: Box) => { x: number; y: number }): Places {
  const out: Places = new Map();
  for (const b of boxes) {
    const p = to(b);
    const at = { x: Math.round(p.x), y: Math.round(p.y) };
    if (at.x !== b.x || at.y !== b.y) out.set(b.id, at);
  }
  return out;
}

/** Line the boxes up on one edge or on the middle of their common bounds. Needs two boxes. */
export function align(boxes: readonly Box[], how: Align): Places {
  if (boxes.length < 2) return new Map();
  const left = Math.min(...boxes.map((b) => b.x));
  const right = Math.max(...boxes.map((b) => b.x + b.w));
  const top = Math.min(...boxes.map((b) => b.y));
  const bottom = Math.max(...boxes.map((b) => b.y + b.h));
  return moved(boxes, (b) => {
    switch (how) {
      case "left": return { x: left, y: b.y };
      case "centre": return { x: (left + right) / 2 - b.w / 2, y: b.y };
      case "right": return { x: right - b.w, y: b.y };
      case "top": return { x: b.x, y: top };
      case "middle": return { x: b.x, y: (top + bottom) / 2 - b.h / 2 };
      case "bottom": return { x: b.x, y: bottom - b.h };
    }
  });
}

/**
 * Make the gaps between the boxes equal along one axis. The first and the last box stay. Needs
 * three boxes. Boxes that overlap get an equal overlap, which is the same rule with a gap under 0.
 */
export function distribute(boxes: readonly Box[], axis: Axis): Places {
  if (boxes.length < 3) return new Map();
  const h = axis === "horizontal";
  const start = (b: Box) => (h ? b.x : b.y);
  const size = (b: Box) => (h ? b.w : b.h);
  const sorted = [...boxes].sort((a, b) => start(a) + size(a) / 2 - (start(b) + size(b) / 2));
  const first = sorted[0];
  const last = sorted[sorted.length - 1];
  const span = start(last) + size(last) - start(first);
  const gap = (span - sorted.reduce((sum, b) => sum + size(b), 0)) / (sorted.length - 1);
  const at = new Map<string, number>();
  let cursor = start(first);
  for (const b of sorted) { at.set(b.id, cursor); cursor += size(b) + gap; }
  return moved(boxes, (b) => (h ? { x: at.get(b.id)!, y: b.y } : { x: b.x, y: at.get(b.id)! }));
}

/** Round each place to a grid step. */
export function snap(boxes: readonly Box[], step: number): Places {
  if (step <= 0) return new Map();
  return moved(boxes, (b) => ({ x: Math.round(b.x / step) * step, y: Math.round(b.y / step) * step }));
}
