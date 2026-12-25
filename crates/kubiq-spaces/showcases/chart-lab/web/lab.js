// What the three charts share: the packages, the options, the selection, the colours and the tip.

import * as d3 from "d3";

export const AREAS = { apps: "Apps", services: "Services", libs: "Libraries", tools: "Tooling" };

/** Area has a shape too, because two of the four colours are close for a colour-blind reader. */
export const SHAPES = { apps: d3.symbolCircle, services: d3.symbolSquare, libs: d3.symbolDiamond2, tools: d3.symbolTriangle };

export const lab = {
  options: space.data.options,
  packages: space.data.packages,
  /** The chosen package ids. An empty set means that nothing is chosen, so nothing is dimmed. */
  selected: new Set(),
  /** What made the selection: "graph", "sunburst", "scatter" or "script". */
  source: null,
  /** The package of a row that the user pressed in the native table. */
  focus: null,
  hover: null,
  colours: {},
};
export const byId = new Map(lab.packages.map((p) => [p.id, p]));
export const measure = (id) => space.data.measures.find((m) => m.id === id);

export const shown = () => lab.packages.filter((p) => lab.options.areas.includes(p.area));
export const dim = (id) => lab.selected.size > 0 && !lab.selected.has(id);

export function format(id, value) {
  const { unit } = measure(id);
  if (id === "size") return value >= 1000 ? `${(value / 1000).toFixed(1)} MB` : `${Math.round(value)} kB`;
  if (unit === "%") return `${Math.round(value)} %`;
  return unit ? `${+value.toFixed(1)} ${unit}` : String(Math.round(value));
}

export function readTheme() {
  const t = space.theme.tokens;
  lab.colours = {
    apps: t["chart-1"], services: t["chart-2"], libs: t["chart-3"],
    tools: t["text-muted"], ground: t["pane-bg"], text: t.text,
  };
  for (const area of Object.keys(AREAS)) document.documentElement.style.setProperty(`--${area}`, lab.colours[area]);
}

// ── the selection ─────────────────────────────────────────────────────────────

let paint = () => {};
export const onPaint = (fn) => { paint = fn; };
let queued = false;

/** Draw at once, and send one message for each frame at most. */
export function choose(ids, source, label = "") {
  lab.selected = new Set(ids);
  lab.source = lab.selected.size ? source : null;
  paint();
  lab.label = label;
  if (queued) return;
  queued = true;
  requestAnimationFrame(() => {
    queued = false;
    space.emit("select", { ids: [...lab.selected], source: lab.source, label: lab.label });
  });
}

export function hover(id) {
  if (lab.hover === id) return;
  lab.hover = id;
  paint();
}

// ── the tip ───────────────────────────────────────────────────────────────────

const box = document.getElementById("tip");

export function tip(event, title, rows) {
  box.replaceChildren();
  box.append(Object.assign(document.createElement("b"), { textContent: title }));
  for (const [name, value] of rows) {
    const row = document.createElement("div");
    row.append(name, Object.assign(document.createElement("i"), { textContent: value }));
    box.append(row);
  }
  box.hidden = false;
  const { width, height } = box.getBoundingClientRect();
  const x = event.clientX + 14, y = event.clientY + 14;
  box.style.left = `${x + width > innerWidth - 6 ? Math.max(6, event.clientX - width - 10) : x}px`;
  box.style.top = `${y + height > innerHeight - 6 ? Math.max(6, event.clientY - height - 10) : y}px`;
}
export const hideTip = () => { box.hidden = true; };

export function packageTip(event, p) {
  tip(event, p.id, [
    [AREAS[p.area], p.team],
    ["Size", format("size", p.size)], ["Build", format("build", p.build)],
    ["Coverage", format("coverage", p.coverage)], ["Used by", String(p.dependants)],
  ]);
}
