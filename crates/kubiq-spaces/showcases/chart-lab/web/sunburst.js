// The zoomable sunburst: area, package, module. A press on an arc goes in, the centre goes out.

import * as d3 from "d3";
import { lab, shown, dim, choose, tip, hideTip, format, measure, AREAS } from "./lab.js";

const card = d3.select("#sunburst");
const svg = card.select("svg");
const g = svg.append("g");
const arcs = g.append("g"), names = g.append("g").attr("text-anchor", "middle");
const centre = g.append("circle").attr("class", "centre");
const title = g.append("text").attr("class", "centre-name").attr("text-anchor", "middle").attr("dy", "-0.1em");
const value = g.append("text").attr("class", "centre-value").attr("text-anchor", "middle").attr("dy", "1.25em");

let root = null, at = null, ring = 0;
const pathOf = (d) => d.ancestors().reverse().slice(1).map((n) => n.data.id).join("/");

const arc = d3.arc()
  .startAngle((d) => d.x0).endAngle((d) => d.x1)
  .padAngle((d) => Math.min((d.x1 - d.x0) / 2, 0.006)).padRadius(100)
  .innerRadius((d) => inner(d.y0)).outerRadius((d) => Math.max(inner(d.y0), inner(d.y1) - 1.5));
/** The centre and two rings. The outer ring is a little narrower. */
const inner = (y) => (y <= 1 ? y * ring * 0.86 : ring * 0.86 + (y - 1) * ring * 1.07);

const visible = (d) => d.y1 <= 3 && d.y0 >= 1 && d.x1 > d.x0;
const area = (d) => d.ancestors().at(-2)?.data.id;

function fill(d) {
  const c = lab.colours[area(d)];
  return d3.interpolateRgb(c, lab.colours.ground)([0, 0.22, 0.45, 0.62][d.depth]);
}
/** The better of the two inks on a fill. */
function ink(d) {
  const l = (c) => { const { r, g, b } = d3.rgb(c); const f = (v) => ((v /= 255) <= 0.04 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4); return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b); };
  const on = l(fill(d)), a = l(lab.colours.text), b = l(lab.colours.ground);
  const contrast = (x) => (Math.max(on, x) + 0.05) / (Math.min(on, x) + 0.05);
  return contrast(a) >= contrast(b) ? lab.colours.text : lab.colours.ground;
}

/** The width of a letter, near enough. */
const LETTER = 5.7;
/** A name lies along its ring where the arc is long enough, and points outward where it is not. */
function along(d) {
  const r = (inner(d.y0) + inner(d.y1)) / 2, wide = d.data.name.length * LETTER;
  // The text is straight and the ring is not, so the ends must stay inside the ring.
  const sag = wide * wide / 8 / r;
  return (d.x1 - d.x0) * r > wide + 12 && inner(d.y1) - inner(d.y0) > 14 + sag;
}

export function update() {
  const id = lab.options.measure;
  const packages = shown();
  const tree = {
    id: "root", name: "harbour",
    children: Object.entries(AREAS).map(([key, name]) => ({
      id: key, name,
      children: packages.filter((p) => p.area === key).map((p) => ({
        id: p.id, name: p.id, children: p.modules.map((m) => ({ id: m.name, name: m.name, pkg: p.id, value: p[id] * m.share })),
      })),
    })).filter((a) => a.children.length),
  };
  const before = at && pathOf(at);
  root = d3.partition().size([2 * Math.PI, 4])(d3.hierarchy(tree).sum((d) => d.value ?? 0).sort((a, b) => b.value - a.value));
  for (const d of root.descendants()) d.base = { x0: d.x0, x1: d.x1, y0: d.y0, y1: d.y1 };
  at = root.descendants().find((d) => pathOf(d) === before) ?? root;
  card.select("h3").text(`${measure(id).title} by area`);
  for (const d of root.descendants()) Object.assign(d, target(d));
  draw();
}

function target({ base: b }) {
  const f = at.base, span = f.x1 - f.x0;
  const x = (v) => Math.max(0, Math.min(1, (v - f.x0) / span)) * 2 * Math.PI;
  return { x0: x(b.x0), x1: x(b.x1), y0: Math.max(0, b.y0 - f.y0), y1: Math.max(0, b.y1 - f.y0) };
}

const under = (d) => {
  if (d.data.pkg) return [d.data.pkg];
  if (d.depth === 2) return [d.data.id];
  return d.children.flatMap((c) => (c.depth === 2 ? [c.data.id] : c.children.map((p) => p.data.id)));
};

/** Turn and grow the rings until `d` is the centre. */
function zoomTo(d) {
  at = d;
  const all = root.descendants().map((n) => [n, d3.interpolate({ x0: n.x0, x1: n.x1, y0: n.y0, y1: n.y1 }, target(n))]);
  d3.transition().duration(450).tween("zoom", () => (t) => {
    // The interpolator gives the same object each time, so its values are copied.
    for (const [n, f] of all) Object.assign(n, f(t));
    draw();
  });
}

function go(d) {
  hideTip();
  if (d.children) zoomTo(d);
  choose(d === root ? [] : under(d), "sunburst", d === root ? "" : d.data.pkg ?? d.data.name);
}

/** The script cleared the selection: go back to the whole. */
export function home() { if (at !== root) zoomTo(root); }

export function resize() {
  const { width, height } = svg.node().getBoundingClientRect();
  g.attr("transform", `translate(${width / 2},${height / 2})`);
  ring = Math.max(20, (Math.min(width, height) / 2 - 8) / 3);
  centre.attr("r", ring * 0.86 - 3);
  if (root) draw();
}

function draw() {
  const list = root.descendants().slice(1).filter((d) => visible(d));
  arcs.selectAll("path").data(list, pathOf).join((enter) => enter.append("path")
    .on("click", (_, d) => go(d))
    .on("pointermove", (e, d) => {
      const all = root.value;
      tip(e, d.data.pkg ? `${d.data.pkg}/${d.data.name}` : d.data.name, [[measure(lab.options.measure).title, format(lab.options.measure, d.value)], ["Share of all", `${d3.format(".1f")((100 * d.value) / all)} %`]]);
    })
    .on("pointerleave", hideTip))
    .attr("class", (d) => `arc${d.children ? "" : " leaf"}${under(d).every(dim) ? " dim" : ""}`)
    .attr("fill", fill).attr("d", arc);

  names.selectAll("text").data(list.filter((d) => {
    const r = (inner(d.y0) + inner(d.y1)) / 2;
    return (d.x1 - d.x0) * r > 13;
  }), pathOf).join("text").attr("class", "arc-name")
    .style("fill", (d) => (under(d).every(dim) ? lab.colours.text : ink(d))).style("opacity", (d) => (under(d).every(dim) ? 0.35 : 1))
    .attr("transform", (d) => {
      const a = (((d.x0 + d.x1) / 2) * 180) / Math.PI, r = (inner(d.y0) + inner(d.y1)) / 2;
      if (along(d)) return a > 90 && a < 270 ? `rotate(${a - 180}) translate(0,${r})` : `rotate(${a}) translate(0,${-r})`;
      return `rotate(${a - 90}) translate(${r},0) rotate(${a < 180 ? 0 : 180})`;
    })
    .attr("dy", "0.33em")
    .text((d) => {
      const room = Math.floor((inner(d.y1) - inner(d.y0) - 6) / LETTER), name = d.data.name;
      return along(d) || name.length <= room ? name : room < 4 ? "" : `${name.slice(0, room - 1)}…`;
    });

  title.text(at === root ? "All" : at.data.name.length > ring / 4 ? `${at.data.name.slice(0, Math.max(3, ring / 4 - 1))}…` : at.data.name);
  value.text(format(lab.options.measure, at.value));
  centre.on("click", () => { if (at.parent) go(at.parent); }).style("cursor", at.parent ? "pointer" : "default");
  card.select("small").text(at === root ? "Press to zoom" : `${at.ancestors().reverse().map((n) => (n === root ? "All" : n.data.name)).join(" / ")}. Press the centre to go up`);
}

export const paint = () => { if (root) draw(); };
