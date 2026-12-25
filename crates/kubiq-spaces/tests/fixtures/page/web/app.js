import { arc, pie } from "d3-shape";

const $ = (id) => document.getElementById(id);
const svg = (name, attributes, text) => {
  const el = document.createElementNS("http://www.w3.org/2000/svg", name);
  for (const [k, v] of Object.entries(attributes)) el.setAttribute(k, v);
  if (text !== undefined) el.textContent = text;
  return el;
};

let parts = space.data.parts;
let on = null;
const slices = pie().value((p) => p.hours).sort(null).padAngle(0.02);
const ring = arc().innerRadius(62).outerRadius(100).cornerRadius(4);
const colour = (i) => `var(--kubiq-chart-${(i % 4) + 1})`;

function draw() {
  $("donut").replaceChildren(
    ...slices(parts).map((slice, i) => {
      const path = svg("path", { d: ring(slice), class: slice.data.name === on ? "on" : "" });
      path.style.fill = colour(i);
      path.onclick = () => space.emit("pick", slice.data.name);
      return path;
    }),
    svg("text", { class: "total", y: 6 }, parts.reduce((sum, p) => sum + p.hours, 0)),
    svg("text", { class: "unit", y: 24 }, "hours"),
  );
  $("rows").replaceChildren(
    ...parts.map((p, i) => {
      const row = document.createElement("tr");
      row.className = p.name === on ? "on" : "";
      row.onclick = () => space.emit("pick", p.name);
      const name = row.insertCell();
      const dot = document.createElement("span");
      dot.className = "dot";
      dot.style.background = colour(i);
      name.append(dot, p.name);
      const hours = row.insertCell();
      hours.className = "n";
      hours.textContent = p.hours;
      return row;
    }),
  );
}

async function note() {
  $("note").textContent = `${on} takes ${await space.call("share", on)} % of the week.`;
}

space.on("parts", (next) => {
  parts = next;
  draw();
  note();
});
space.on("picked", (name) => {
  on = name;
  $("add").disabled = false;
  draw();
  note();
});
$("add").onclick = () => space.emit("add", on);
$("title").textContent = space.data.title;
draw();
