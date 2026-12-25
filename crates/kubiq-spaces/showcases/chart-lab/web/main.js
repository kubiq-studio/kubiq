// The page: three charts on one selection. The script sends options, the page sends a selection.

import * as d3 from "d3";
import { lab, readTheme, choose, onPaint, SHAPES, AREAS } from "./lab.js";
import * as graph from "./graph.js";
import * as sunburst from "./sunburst.js";
import * as scatter from "./scatter.js";

const charts = [graph, sunburst, scatter];
const paint = () => charts.forEach((c) => c.paint());
onPaint(paint);

function legend() {
  const items = d3.select("#legend").selectAll("span").data(lab.options.areas).join("span").attr("class", (a) => `a-${a}`).html("");
  items.append("svg").attr("viewBox", "-5 -5 10 10").append("path").attr("d", (a) => d3.symbol(SHAPES[a], 48)()).style("fill", "var(--c)");
  items.append("b").style("font-weight", "400").text((a) => AREAS[a]);
}

/** Only the charts that an option belongs to draw again. */
function options({ options: next, sent }) {
  const was = lab.options;
  lab.options = next;
  const changed = (...keys) => keys.some((k) => String(was[k]) !== String(next[k]));
  if (changed("areas")) {
    legend();
    const ids = [...lab.selected].filter((id) => next.areas.includes(lab.packages.find((p) => p.id === id).area));
    if (ids.length !== lab.selected.size) choose(ids, lab.source, lab.label);
  }
  if (changed("areas", "distance", "group")) graph.update(false);
  if (changed("areas", "measure")) sunburst.update();
  if (changed("areas", "x", "y", "log")) scatter.update();
  paint();
  if (sent !== null) requestAnimationFrame(() => space.emit("drawn", sent));
}

readTheme();
legend();
graph.update(true);
sunburst.update();
scatter.update();
new ResizeObserver(() => charts.forEach((c) => c.resize())).observe(document.querySelector("main"));
paint();

space.on("options", options);
space.on("choose", ({ ids, source, label }) => choose(ids, source, label));
space.on("clear", () => { sunburst.home(); choose([], "script"); });
space.on("focus", (id) => { lab.focus = id; paint(); });
space.onTheme(() => { readTheme(); paint(); });
space.emit("ready");
