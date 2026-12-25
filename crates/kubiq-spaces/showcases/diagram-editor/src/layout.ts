// Auto-layout with dagre, inside the space runtime. No `kubiq` import: a document goes in and
// places come out.

import dagre from "dagre";
import type { Diagram, Direction } from "./model";

export interface LayoutOptions { direction: Direction; gap?: number; rank?: number }

/**
 * Rank the shapes along `direction` and answer a place for each one. A frame is a cluster, so its
 * shapes stay together. `origin` is the top left corner of the result.
 */
export function autoLayout(d: Diagram, options: LayoutOptions, origin = { x: 0, y: 0 }): Map<string, { x: number; y: number }> {
  const out = new Map<string, { x: number; y: number }>();
  if (!d.shapes.length) return out;
  const g = new dagre.graphlib.Graph({ compound: true, multigraph: true });
  const across = options.direction === "LR" || options.direction === "RL";
  g.setGraph({
    rankdir: options.direction,
    nodesep: options.gap ?? (across ? 36 : 48),
    ranksep: options.rank ?? (across ? 32 : 44),
    marginx: 0, marginy: 0,
  });
  g.setDefaultEdgeLabel(() => ({}));
  for (const f of d.frames) g.setNode(f.id, {});
  for (const s of d.shapes) {
    g.setNode(s.id, { width: s.w, height: s.h });
    // Room for the title of the fence comes from the rank gap.
    if (s.frame !== null) g.setParent(s.id, s.frame);
  }
  for (const l of d.links) {
    // A label needs room on the line, or it lies on a shape.
    const label = l.label ? { width: across ? Math.min(l.label.length * 6 + 10, 48) : l.label.length * 6 + 12, height: 16, labelpos: "c" } : {};
    g.setEdge(l.from, l.to, label, l.id);
  }
  dagre.layout(g);
  let left = Infinity;
  let top = Infinity;
  for (const s of d.shapes) {
    const n = g.node(s.id);
    left = Math.min(left, n.x - s.w / 2);
    top = Math.min(top, n.y - s.h / 2);
  }
  for (const s of d.shapes) {
    const n = g.node(s.id);
    out.set(s.id, { x: Math.round(n.x - s.w / 2 - left + origin.x), y: Math.round(n.y - s.h / 2 - top + origin.y) });
  }
  return out;
}
