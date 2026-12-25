// The scatter plot with a brush, a histogram on each axis, and two histograms of other measures.

import * as d3 from "d3";
import { lab, shown, dim, choose, hover, packageTip, hideTip, measure, SHAPES } from "./lab.js";

const card = d3.select("#scatter");
const svg = card.select("svg");
const grid = svg.append("g"), axes = svg.append("g"), bars = svg.append("g"), brushed = svg.append("g").attr("class", "brush"), dots = svg.append("g"), words = svg.append("g");

let list = [], x, y, frame = null, hists = [], quiet = false;
const mark = d3.symbol().size(62).type((d) => SHAPES[d.area]);
const TOP = 40, SIDE = 56;

const brush = d3.brush()
  .on("start brush", (e) => { if (!quiet) { hideTip(); take(e.selection); } })
  .on("end", (e) => {
    if (quiet || e.selection) return;
    // A press without a drag: take the dot under the pointer, or take nothing.
    const [px, py] = d3.pointer(e.sourceEvent ?? e, svg.node());
    const d = nearest(px, py, 14);
    choose(d ? [d.id] : [], "scatter", d?.id);
  });

function take(sel) {
  if (!sel) return;
  const [[x0, y0], [x1, y1]] = sel;
  if (x1 - x0 < 2 && y1 - y0 < 2) return;
  const ids = list.filter((d) => d.px >= x0 && d.px <= x1 && d.py >= y0 && d.py <= y1).map((d) => d.id);
  const { x: a, y: b } = lab.options;
  choose(ids, "scatter", `${measure(a).title} and ${measure(b).title.toLowerCase()}`);
}

function nearest(px, py, most) {
  let best = null, close = most;
  for (const d of list) {
    const far = Math.hypot(d.px - px, d.py - py);
    if (far < close) { close = far; best = d; }
  }
  return best;
}

svg.on("pointermove", (e) => {
  if (e.buttons || !frame) return;
  const [px, py] = d3.pointer(e, svg.node());
  const d = nearest(px, py, 22);
  hover(d?.id ?? null);
  if (d) packageTip(e, d); else hideTip();
}).on("pointerleave", () => { hover(null); hideTip(); });

/** A log scale starts at a positive value. A count of zero counts as one there. */
function scaleOf(id, range, log) {
  const values = list.map((d) => d[id]);
  const max = d3.max(values) ?? 1;
  if (log && id !== "coverage") return d3.scaleLog([Math.max(1, d3.min(values) ?? 1) * 0.85, Math.max(2, max) * 1.12], range).clamp(true);
  return d3.scaleLinear([0, id === "coverage" ? 100 : max * 1.05], range);
}
const at = (scale, v) => scale(scale.base ? Math.max(1, v) : v);

/** Ticks with round numbers. On a log scale only 1, 2 and 5 of each decade. */
function ticks(scale, count) {
  const all = scale.base ? scale.ticks().filter((t) => [1, 2, 5].includes(+String(t)[0])) : scale.ticks(count);
  const step = Math.ceil(all.length / count);
  return all.filter((_, i) => i % step === 0);
}
const short = (v) => (v >= 1000 ? `${d3.format("~r")(v / 1000)}k` : d3.format("~r")(v));

export function update() {
  list = shown().map((p) => ({ ...p }));
  layout();
}
export function resize() { layout(); }

function layout() {
  const { width, height } = svg.node().getBoundingClientRect();
  if (!width || !list.length) { if (width) svg.selectAll("g > *").remove(); return; }
  const o = lab.options;
  // The two extra histograms need room. A narrow card shows the plot alone.
  const extra = width > 720 ? Math.min(270, width * 0.28) : 0;
  frame = { l: 46, t: TOP + 14, r: width - extra - SIDE - 22, b: height - 38 };
  x = scaleOf(o.x, [frame.l, frame.r], o.log);
  y = scaleOf(o.y, [frame.b, frame.t], o.log);
  for (const d of list) { d.px = at(x, d[o.x]); d.py = at(y, d[o.y]); }

  const xt = ticks(x, Math.max(3, Math.round((frame.r - frame.l) / 62))), yt = ticks(y, Math.max(3, Math.round((frame.b - frame.t) / 34)));
  axes.selectAll("*").remove();
  axes.append("g").attr("class", "axis").attr("transform", `translate(0,${frame.b})`)
    .call(d3.axisBottom(x).tickValues(xt).tickFormat(short).tickSize(-(frame.b - frame.t)).tickPadding(7));
  axes.append("g").attr("class", "axis").attr("transform", `translate(${frame.l},0)`)
    .call(d3.axisLeft(y).tickValues(yt).tickFormat(short).tickSize(-(frame.r - frame.l)).tickPadding(7)).select(".domain").remove();
  const name = (id) => measure(id).title + (measure(id).unit ? `, ${measure(id).unit}` : "");
  words.selectAll("*").remove();
  words.append("text").attr("class", "title").attr("x", frame.r).attr("y", frame.b + 31).attr("text-anchor", "end").text(name(o.x));
  words.append("text").attr("class", "title").attr("x", 10).attr("y", 18).text(name(o.y));

  hists = [
    histogram(o.x, x, "up", frame.t - 5, TOP - 12, 5),
    histogram(o.y, y, "right", frame.r + 6, SIDE - 8, 5),
  ];
  if (extra) {
    const others = ["size", "coverage", "build", "commits"].filter((id) => id !== o.x && id !== o.y).slice(0, 2);
    const left = width - extra + 14, right = width - 16, tall = (height - 12) / 2;
    others.forEach((id, i) => {
      const bottom = 8 + tall * (i + 1) - 22;
      const s = scaleOf(id, [left, right], false);
      words.append("text").attr("class", "title").attr("x", left).attr("y", 8 + tall * i + 11).text(name(id));
      axes.append("g").attr("class", "axis").attr("transform", `translate(0,${bottom})`).call(d3.axisBottom(s).tickValues(ticks(s, 5)).tickFormat(short).tickSize(0).tickPadding(6));
      hists.push(histogram(id, s, "up", bottom, tall - 50, 5));
    });
  }

  brush.extent([[frame.l, frame.t], [frame.r, frame.b]]);
  clear();
  dots.selectAll("g").data(list, (d) => d.id).join((enter) => { const e = enter.append("g"); e.append("path"); return e; })
    .attr("transform", (d) => `translate(${d.px},${d.py})`).select("path").attr("d", mark);
  card.select("h3").text(`${measure(o.x).title} and ${measure(o.y).title.toLowerCase()}`);
  paint();
}

/** Bins of one width on the screen, so that they also fit a log scale. */
function histogram(id, scale, way, base, tall, least) {
  const [a, b] = scale.range(), from = Math.min(a, b), long = Math.abs(b - a);
  const count = Math.max(8, Math.min(24, Math.round(long / 15))), step = long / count;
  const bins = Array.from({ length: count }, (_, i) => ({ from: from + i * step, ids: [] }));
  for (const d of list) {
    const i = Math.min(count - 1, Math.max(0, Math.floor((at(scale, d[id]) - from) / step)));
    bins[i].ids.push(d.id);
  }
  return { bins, step, way, base, unit: tall / Math.max(least, d3.max(bins, (b) => b.ids.length)) };
}

export function clear() {
  quiet = true;
  brushed.call(brush).call(brush.move, null);
  quiet = false;
}

export function paint() {
  if (!frame) return;
  if (lab.source !== "scatter") clear();
  dots.selectAll("g").attr("class", (d) => `dot a-${d.area}${dim(d.id) ? " dim" : ""}${d.id === lab.focus ? " focus" : ""}${d.id === lab.hover ? " hover" : ""}`);
  dots.selectAll(".focus, .hover").raise();
  const rects = hists.flatMap((h, k) => h.bins.flatMap((b, i) => {
    const part = b.ids.filter((id) => !dim(id)).length;
    return [["", b.ids.length], [" part", part]].map(([kind, n]) => ({ key: `${k}-${i}${kind}`, kind, h, b, n }));
  }));
  bars.selectAll("rect").data(rects, (r) => r.key).join("rect").attr("class", (r) => `bar${r.kind}`)
    .attr("x", (r) => (r.h.way === "up" ? r.b.from + 1 : r.h.base))
    .attr("y", (r) => (r.h.way === "up" ? r.h.base - r.n * r.h.unit : r.b.from + 1))
    .attr("width", (r) => (r.h.way === "up" ? r.h.step - 2 : r.n * r.h.unit))
    .attr("height", (r) => (r.h.way === "up" ? r.n * r.h.unit : r.h.step - 2));
  const mine = list.filter((d) => !dim(d.id)).length;
  card.select("small").text(lab.selected.size ? `${mine} of ${list.length} chosen` : "Drag to select");
}
