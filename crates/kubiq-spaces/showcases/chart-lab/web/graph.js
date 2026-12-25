// The force graph. The layout runs to its end before the first picture, so two runs look the same.
// A change of a slider moves it from where it is.

import * as d3 from "d3";
import { lab, shown, dim, choose, hover, packageTip, hideTip, SHAPES } from "./lab.js";

const card = d3.select("#graph");
const svg = card.select("svg");
const reset = card.select("button");
const view = svg.append("g");
const edges = view.append("g"), nodes = view.append("g"), names = view.append("g");

const kept = new Map();
let list = [], links = [], near = new Map();
let size = [0, 0], fit = { k: 1, x: 0, y: 0 }, zoom = d3.zoomIdentity;

const radius = (p) => 4 + Math.sqrt(p.dependants) * 1.7;
const PLACE = { apps: [0, -1], services: [-0.9, 0.1], libs: [0.55, 0.55], tools: [1, -0.6] };

const link = d3.forceLink().id((d) => d.id);
const charge = d3.forceManyBody().distanceMax(420);
const pullX = d3.forceX(), pullY = d3.forceY();
const sim = d3.forceSimulation()
  .force("link", link).force("charge", charge).force("x", pullX).force("y", pullY)
  .force("collide", d3.forceCollide((d) => radius(d) + 3))
  .alphaDecay(0.05).on("tick", place).stop();

const zoomer = d3.zoom().scaleExtent([0.6, 6]).on("zoom", (e) => {
  zoom = e.transform;
  reset.attr("hidden", zoom.k === 1 && zoom.x === 0 && zoom.y === 0 ? "" : null);
  place();
});
svg.call(zoomer).on("dblclick.zoom", null).on("click", (e) => { if (e.target === svg.node()) choose([], "graph"); });
reset.on("click", () => svg.transition().duration(250).call(zoomer.transform, d3.zoomIdentity));

const drag = d3.drag()
  .on("start", (e, d) => { hideTip(); if (!e.active) sim.alphaTarget(0.25).restart(); d.fx = d.x; d.fy = d.y; })
  .on("drag", (e, d) => {
    const [x, y] = d3.pointer(e.sourceEvent, svg.node()), [ox, oy] = origin();
    d.fx = (x - ox) / scale(); d.fy = (y - oy) / scale();
  })
  .on("end", (e, d) => { if (!e.active) sim.alphaTarget(0); d.fx = d.fy = null; });

const scale = () => fit.k * zoom.k;
const origin = () => [fit.x * zoom.k + zoom.x, fit.y * zoom.k + zoom.y];

/** Another set of packages or another option of the graph. `calm` skips the motion. */
export function update(calm) {
  const { distance, group } = lab.options;
  list = shown().map((p) => {
    if (!kept.has(p.id)) kept.set(p.id, { ...p });
    return kept.get(p.id);
  });
  const has = new Set(list.map((p) => p.id));
  links = list.flatMap((p) => p.deps.filter((d) => has.has(d)).map((d) => ({ source: p.id, target: d })));
  near = new Map(list.map((p) => [p.id, new Set([p.id])]));
  for (const l of links) { near.get(l.source).add(l.target); near.get(l.target).add(l.source); }

  // `nodes` starts each force again, so the links of a package that has gone must go first.
  link.links([]);
  sim.nodes(list);
  link.links(links).distance(distance).strength((l) => 0.5 / Math.min(near.get(l.source.id).size, near.get(l.target.id).size));
  charge.strength(-60 - distance * 1.4);
  const far = group ? 90 + distance * 1.6 : 0;
  pullX.x((d) => PLACE[d.area][0] * far).strength(group ? 0.3 : 0.05);
  pullY.y((d) => PLACE[d.area][1] * far).strength(group ? 0.3 : 0.06);

  edges.selectAll("line").data(links, (l) => `${l.source.id}>${l.target.id}`).join("line").attr("class", "edge");
  nodes.selectAll("g").data(list, (d) => d.id).join((enter) => {
    const g = enter.append("g");
    g.append("path").attr("d", (d) => d3.symbol(SHAPES[d.area], Math.PI * radius(d) ** 2)());
    return g.call(drag)
      .on("pointermove", (e, d) => { if (!e.buttons) { hover(d.id); packageTip(e, d); } })
      .on("pointerleave", () => { hover(null); hideTip(); })
      .on("click", (e, d) => { if (!e.defaultPrevented) choose(near.get(d.id), "graph", `${d.id} and its neighbours`); });
  });
  card.select("small").text(`${list.length} packages, ${links.length} links`);
  sim.alpha(1);
  if (calm) { sim.tick(160); sim.stop(); place(); } else { sim.alpha(0.6).restart(); }
}

export function resize() {
  const at = svg.node().getBoundingClientRect();
  size = [at.width, at.height];
  zoomer.extent([[0, 0], size]);
  place();
}

/** The whole graph fits the card at zoom 1. The user's own zoom comes on top. */
function place() {
  if (!list.length || !size[0]) return;
  const pad = 26;
  const [x0, x1] = d3.extent(list, (d) => d.x), [y0, y1] = d3.extent(list, (d) => d.y);
  const k = Math.min(1.6, (size[0] - pad * 2) / Math.max(1, x1 - x0), (size[1] - pad * 2) / Math.max(1, y1 - y0));
  fit = { k, x: size[0] / 2 - ((x0 + x1) / 2) * k, y: size[1] / 2 - ((y0 + y1) / 2) * k };
  const s = scale(), [ox, oy] = origin();
  const X = (d) => ox + d.x * s, Y = (d) => oy + d.y * s;
  // Marks grow slower than the distance between them, so a zoom makes room.
  const mark = Math.min(1.5, Math.max(0.62, Math.sqrt(s)));
  edges.selectAll("line").attr("x1", (l) => X(l.source)).attr("y1", (l) => Y(l.source)).attr("x2", (l) => X(l.target)).attr("y2", (l) => Y(l.target));
  nodes.selectAll("g").attr("transform", (d) => `translate(${X(d)},${Y(d)}) scale(${mark})`);
  label(X, Y, mark);
}

/** Names of the hubs, or of a small selection. A name that would lie on another one stays out. */
function label(X, Y, mark) {
  const must = (d) => d.id === lab.focus || d.id === lab.hover;
  const wanted = list.filter((d) => must(d) || (lab.options.names && !dim(d.id)))
    .sort((a, b) => must(b) - must(a) || b.dependants - a.dependants)
    .slice(0, lab.selected.size ? 14 : 10 + Math.round(zoom.k * 4));
  const taken = [];
  const kept = wanted.filter((d) => {
    const w = d.id.length * 6.1 + 6, x = X(d), y = Y(d) - radius(d) * mark - 5;
    if (!must(d) && (x - w / 2 < 2 || x + w / 2 > size[0] - 2 || y < 12)) return false;
    const box = [x - w / 2, y - 11, x + w / 2, y + 3];
    if (!must(d) && taken.some((t) => box[0] < t[2] && box[2] > t[0] && box[1] < t[3] && box[3] > t[1])) return false;
    return taken.push(box);
  });
  names.selectAll("text").data(kept, (d) => d.id).join("text").attr("class", "name").attr("text-anchor", "middle")
    .attr("x", (d) => Math.max(d.id.length * 3.2, Math.min(size[0] - d.id.length * 3.2, X(d)))).attr("y", (d) => Math.max(12, Y(d) - radius(d) * mark - 5)).text((d) => d.id);
}

/** The selection, the hover and the focus. Nothing moves. */
export function paint() {
  const at = lab.hover;
  nodes.selectAll("g").attr("class", (d) => `node a-${d.area}${dim(d.id) ? " dim" : ""}${d.id === lab.focus ? " focus" : ""}${d.id === at ? " hover" : ""}`);
  edges.selectAll("line").attr("class", (l) => {
    if (at) return l.source.id === at || l.target.id === at ? "edge lit" : "edge dim";
    if (!lab.selected.size) return "edge";
    return dim(l.source.id) || dim(l.target.id) ? "edge dim" : "edge lit";
  });
  place();
}
