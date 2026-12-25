// A small Sankey picture in SVG. It gets the numbers from the script and sends back a click.

const NS = "http://www.w3.org/2000/svg";
const svg = document.getElementById("flow");
const total = document.getElementById("total");
let last = space.data;

const el = (name, attrs, parent) => {
  const node = document.createElementNS(NS, name);
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  parent.appendChild(node);
  return node;
};
const short = (n) => (n >= 1000 ? `${(n / 1000).toFixed(2)}k` : String(Math.round(n)));

function draw() {
  const { picture, selected } = last;
  const box = svg.getBoundingClientRect();
  const w = Math.max(240, box.width), h = Math.max(100, box.height);
  svg.setAttribute("viewBox", `0 0 ${w} ${h}`);
  svg.replaceChildren();
  const bar = 9, top = 8, gap = 9, side = 92;
  const xs = [side, w / 2 - bar / 2, w - side - bar];
  const sum = Math.max(1, ...picture.columns.map((c) => c.reduce((s, n) => s + n.value, 0)));
  const rows = Math.max(...picture.columns.map((c) => c.length));
  const scale = (h - top * 2 - gap * (rows - 1)) / sum;
  const at = new Map();
  picture.columns.forEach((column, i) => {
    const tall = column.reduce((s, n) => s + n.value * scale, 0) + gap * (column.length - 1);
    let y = top + (h - top * 2 - tall) / 2;
    for (const n of column) {
      const height = Math.max(2, n.value * scale);
      at.set(n.id, { x: xs[i], y, h: height, out: y, in: y, node: n, col: i });
      y += height + gap;
    }
  });
  const bands = el("g", {}, svg);
  for (const l of picture.links) {
    const a = at.get(l.from), b = at.get(l.to);
    const t = Math.max(1, l.value * scale);
    const y1 = a.out + t / 2, y2 = b.in + t / 2;
    a.out += t; b.in += t;
    const x1 = a.x + bar, x2 = b.x, mid = (x1 + x2) / 2;
    const lit = selected && (a.node.resource === selected || b.node.resource === selected);
    el("path", { d: `M${x1},${y1} C${mid},${y1} ${mid},${y2} ${x2},${y2}`, "stroke-width": t, class: `band t-${l.tone}${lit ? " lit" : selected && at.get(selected) ? " dim" : ""}` }, bands);
  }
  for (const p of at.values()) {
    const n = p.node;
    const g = el("g", { class: `t-${n.tone}${n.resource ? " pick" : ""}${n.resource && n.resource === selected ? " sel" : ""}` }, svg);
    el("rect", { x: p.x, y: p.y, width: bar, height: p.h, class: "bar" }, g);
    const left = p.col === 0;
    const middle = p.col === 1;
    const tx = left ? p.x - 6 : middle ? p.x + bar / 2 : p.x + bar + 6;
    const anchor = left ? "end" : middle ? "middle" : "start";
    const ty = middle ? p.y - 4 : p.y + p.h / 2;
    if (middle) {
      el("text", { x: tx, y: Math.max(9, ty), "text-anchor": anchor, class: "name" }, g).textContent = `${n.label}  ${short(n.value)}/s`;
    } else {
      el("text", { x: tx, y: ty - 1, "text-anchor": anchor, class: "name" }, g).textContent = n.label;
      el("text", { x: tx, y: ty + 10, "text-anchor": anchor, class: "num" }, g).textContent = `${short(n.value)}/s`;
    }
    if (n.resource) g.addEventListener("click", (e) => { e.stopPropagation(); space.emit("pick", n.resource); });
  }
  total.textContent = last.time ? `${last.time}` : "";
}

space.on("picture", (data) => { last = data; draw(); });
new ResizeObserver(draw).observe(svg);
draw();
