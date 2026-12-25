// Mixed Desk: each panel has another kind of surface, and one selection goes over all of them.

import { ui, layout, commands, batch, bind, type Panel } from "kubiq";
import { Column, KeyValue, Log, Slider, Status, Table, Text, Tree } from "kubiq/a2ui";
import * as p from "./platform";

let selected = "billing";
let t = 24;
let load = 1;
let paused = false;
let drawnBy = "";
interface Line { time: string; level: "info" | "warn" | "error"; source: string; text: string }
const lines: Line[] = [];
const health = new Map<string, p.Health>();

// ── the six surfaces ─────────────────────────────────────────────────────────

const map = ui.canvas("map", { readonly: true, controls: false, fit: true });
const flow = ui.html("flow", "web/flow.html", { render: "live", data: shape() });
const report = ui.html("report", "web/report.html", { render: "picture" });
const table = ui.a2ui("services", { rows: [] as unknown[], selected, sort: { key: "id" } });
const tree = ui.a2ui("tree", { nodes: [] as unknown[], selected, open: p.TEAMS });
const log = ui.a2ui("log", { lines });

/** What the page draws, without its numbers. Places go from 0 to 1. */
function shape() {
  return {
    services: p.SERVICES.map((s) => ({ id: s.id, x: 0.1 + s.x * 0.2, y: 0.18 + s.y * 0.32 })),
    links: p.LINKS.map(({ id, from, to }) => ({ id, from, to })),
  };
}

function say(level: Line["level"], source: string, text: string): void {
  lines.push({ time: p.clock(t), level, source, text });
  if (lines.length > 200) lines.shift();
  log.set("/lines", lines.slice());
}

// ── one selection ────────────────────────────────────────────────────────────

/** Every panel calls this, and it updates every panel. The first line stops an echo. */
function select(id: string | null, from: string): void {
  if (id === null || id === selected || !p.SERVICES.some((s) => s.id === id)) return;
  selected = id;
  say("info", "desk", `${id} chosen in the ${from}`);
  show();
}

function show(): void {
  batch(() => {
    tree.set("/selected", selected);
    table.set("/selected", selected);
    if (map.selection[0] !== selected) map.select([selected]);
    flow.emit("selected", selected);
    layout.update("report", { title: `Report: ${selected}` });
    for (const extra of extras.values()) extra();
    sendReport();
    status();
  });
}

map.on("select", (e) => select(e.ids[0] ?? null, "map"));
flow.on("pick", (id: string) => select(id, "flow"));
flow.on("drawn-by", (name: string) => { drawnBy = name; status(); });
flow.on("ready", () => { flow.emit("numbers", numbers()); flow.emit("selected", selected); });
report.on("ready", () => sendReport());

// ── numbers ──────────────────────────────────────────────────────────────────

const numbers = () => ({
  links: Object.fromEntries(p.LINKS.map((l) => [l.id, p.rateOf(l, t, load)])),
  health: Object.fromEntries(p.SERVICES.map((s) => [s.id, p.at(s.id, t, load).health])),
});

function sendReport(): void {
  const s = p.byId(selected);
  const now = p.at(selected, t, load);
  report.emit("report", {
    id: s.id, team: s.team, about: s.about, time: p.clock(t), word: p.WORD[now.health], ...now, usual: s.ms, pods: s.pods,
    history: p.history(selected, t, load, 40),
    needs: p.LINKS.filter((l) => l.from === selected).map((l) => ({ id: l.to, ...p.at(l.to, t, load) })),
    usedBy: p.LINKS.filter((l) => l.to === selected).map((l) => l.from),
  });
}

/** The map goes from the top to the bottom, because its panel is narrow. */
function draw(): void {
  batch(() => {
    const now = new Map(p.SERVICES.map((s) => [s.id, p.at(s.id, t, load)]));
    for (const s of p.SERVICES) {
      const n = now.get(s.id)!;
      map.node({ id: s.id, x: (2 - s.y) * 138, y: s.x * 78, w: 120, h: 52, title: s.id, icon: s.icon, subtitle: `${n.ms} ms`, status: n.health, tone: n.health === "success" ? "default" : n.health });
      if (health.get(s.id) !== n.health) {
        if (health.size === p.SERVICES.length || n.health !== "success") {
          say(n.health === "danger" ? "error" : n.health === "warning" ? "warn" : "info", s.id, n.health === "success" ? `healthy again, ${n.ms} ms` : `${n.ms} ms, usual ${s.ms} ms. ${n.errors.toFixed(1)} % errors`);
        }
        health.set(s.id, n.health);
      }
    }
    for (const l of p.LINKS) {
      const bad = now.get(l.to)!.health;
      map.edge({ id: l.id, from: l.from, to: l.to, fromSide: "bottom", toSide: "top", tone: bad === "success" ? "muted" : bad, animated: bad !== "success", width: l.rate > 400 ? 2 : 1 });
    }
    table.set("/rows", p.SERVICES.map((s) => {
      const n = now.get(s.id)!;
      return { id: s.id, state: { text: p.WORD[n.health], tone: n.health }, rate: n.rate, ms: { text: `${n.ms} ms`, sort: n.ms }, errors: { text: `${n.errors.toFixed(2)} %`, sort: n.errors }, trend: p.history(s.id, t, load, 16), pods: s.pods };
    }));
    tree.set("/nodes", p.TEAMS.map((team) => {
      const mine = p.SERVICES.filter((s) => s.team === team);
      const all = p.worst(mine.map((s) => now.get(s.id)!.health));
      return {
        id: team, label: team, icon: "users", badge: mine.length, tone: all === "success" ? undefined : all,
        children: mine.map((s) => ({ id: s.id, label: s.id, icon: s.icon, tone: now.get(s.id)!.health === "success" ? undefined : now.get(s.id)!.health, detail: `${now.get(s.id)!.ms} ms` })),
      };
    }));
    flow.emit("numbers", numbers());
    for (const extra of extras.values()) extra();
    sendReport();
    status();
  });
}

function status(): void {
  const bad = p.SERVICES.filter((s) => health.get(s.id) !== "success").length;
  ui.status([
    { id: "health", icon: "heart-pulse", text: bad ? `${bad} of ${p.SERVICES.length} need a look` : "All healthy", tone: bad ? "warning" : "success" },
    { id: "selected", icon: "crosshair", text: selected },
    ...(drawnBy ? [{ id: "drawn", icon: "sparkles", text: `Flow by ${drawnBy}`, tone: "muted" as const }] : []),
  ]);
}

// ── the native panels ────────────────────────────────────────────────────────

table.render(() => (
  <Table fill rowKey="id" rows={bind("/rows")} selected={bind("/selected")} sort={bind("/sort")} onRow={(e) => select(e.context.key, "table")}
    columns={[
      { key: "id", title: "Service", kind: "mono", minWidth: 90 },
      { key: "state", title: "Health", kind: "status", width: 92 },
      { key: "rate", title: "Req/s", kind: "number", width: 64, align: "end" },
      { key: "ms", title: "p95", kind: "mono", width: 72, align: "end" },
      { key: "errors", title: "Errors", kind: "mono", width: 72, align: "end" },
      { key: "trend", title: "Trend", kind: "spark", width: 72 },
    ]} />
));
tree.render(() => (
  <Tree fill nodes={bind("/nodes")} selected={bind("/selected")} expanded={bind("/open")}
    onSelect={(e) => { if (!p.TEAMS.includes(e.context.id)) select(e.context.id, "tree"); }} />
));
log.render(() => <Log fill follow lines={bind("/lines")} />);

// ── the layout, and panels that open later ───────────────────────────────────

/** What to draw again for each open extra panel, by the id of the panel. */
const extras = new Map<string, () => void>();
let made = 0;

function reset(): void {
  extras.clear();
  layout.set({
    left: { size: 200, panels: [{ id: "tree", title: "Teams", icon: "users", surface: tree, dock: true }] },
    centre: {
      direction: "column", groups: [
        {
          share: 1.7, direction: "row", groups: [
            { panels: [{ id: "map", title: "Map", icon: "waypoints", surface: map, flush: true }] },
            { panels: [{ id: "flow", title: "Flow", icon: "sparkles", surface: flow, flush: true }] },
          ],
        },
        { panels: [{ id: "services", title: "Services", icon: "table-2", badge: String(p.SERVICES.length), surface: table, flush: true }] },
      ],
    },
    right: { size: 260, panels: [{ id: "report", title: `Report: ${selected}`, icon: "file-text", surface: report, flush: true, dock: true }] },
    bottom: { size: 130, panels: [{ id: "log", title: "Log", icon: "scroll-text", surface: log, flush: true }] },
  });
}

function add(region: "centre" | "bottom", panel: Panel, near: string, split: "row" | "column", redraw: () => void): void {
  extras.set(panel.id, redraw);
  layout.open(region, { ...panel, closable: true }, { near, split });
  redraw();
}

/** The neighbours of the selection, on a canvas of its own. */
function addCanvas(): void {
  const id = `near-${++made}`;
  const board = ui.canvas(id, { readonly: true, controls: false, locked: true, fit: true });
  let tall = 36;
  // `fit()` keeps 40 px free on each side, which is most of a panel this low.
  const place = () => {
    const { w, h, zoom: now } = board.viewport;
    const [width, height] = [w * now, h * now];
    if (!(width > 0 && height > 0)) return;
    const zoom = Math.min(1, (width - 24) / 530, (height - 20) / tall);
    board.view({ x: 265 - width / zoom / 2, y: 18 - height / zoom / 2, zoom });
  };
  board.on("view", (v) => { if (v.resized) place(); });
  add("bottom", { id, title: "Neighbours", icon: "share-2", surface: board, flush: true }, "log", "row", () => {
    const from = p.LINKS.filter((l) => l.to === selected).map((l) => l.from);
    const to = p.LINKS.filter((l) => l.from === selected).map((l) => l.to);
    const column = (ids: string[], x: number) => ids.map((s, i) => ({ id: s, x, y: (i - (ids.length - 1) / 2) * 44, w: 130, h: 36, title: s, icon: p.byId(s).icon, status: p.at(s, t, load).health, tone: s === selected ? "accent" as const : "default" as const }));
    board.reset({
      nodes: [...column(from, 0), ...column([selected], 200), ...column(to, 400)],
      edges: p.LINKS.filter((l) => l.to === selected || l.from === selected).map((l) => ({ id: l.id, from: l.from, to: l.to, fromSide: "right" as const, toSide: "left" as const, animated: true })),
    });
    tall = (Math.max(from.length, to.length, 1) - 1) * 44 + 36;
    place();
  });
}

/** The same page as in the dock, for a service that stays. */
function addPage(): void {
  const id = `page-${++made}`;
  const second = ui.html(id, "web/flow.html", { render: "picture", data: shape() });
  const send = () => { second.emit("numbers", numbers()); second.emit("selected", selected); };
  second.on("ready", send);
  second.on("pick", (s: string) => select(s, "second page"));
  add("centre", { id, title: "Flow as pictures", icon: "image", surface: second, flush: true }, "flow", "column", send);
}

/** A form that changes the simulation. */
function addForm(): void {
  const id = `load-${++made}`;
  const form = ui.a2ui(id, { load: Math.round(load * 100) });
  form.onInput(() => { load = form.model.load / 100; draw(); });
  form.render(() => {
    const now = p.at(selected, t, load);
    return (
      <Column gap={12}>
        <Slider id="load" label="Traffic, in percent of today" value={bind("/load")} min={50} max={250} step={10} />
        <Status text={`${selected}: ${p.WORD[now.health]}`} tone={now.health} />
        <KeyValue items={[{ key: "Requests", value: `${now.rate} req/s` }, { key: "p95", value: `${now.ms} ms` }, { key: "Errors", value: `${now.errors.toFixed(2)} %` }]} />
        <Text variant="caption" tone="muted" text="The gateway is the first to feel more traffic." />
      </Column>
    );
  });
  add("centre", { id, title: "Load test", icon: "sliders-horizontal", surface: form }, "services", "row", () => form.refresh());
}

layout.on("close", (id) => extras.delete(id));

function pauseCommand(): void {
  commands.add({ id: "pause", title: paused ? "Resume" : "Pause", icon: paused ? "play" : "pause", pinned: true, run: () => { paused = !paused; pauseCommand(); } });
}
pauseCommand();
commands.add({ id: "add-canvas", title: "Add a canvas", icon: "share-2", pinned: true, run: addCanvas });
commands.add({ id: "add-page", title: "Add a page", icon: "image", pinned: true, run: addPage });
commands.add({ id: "add-form", title: "Add a form", icon: "sliders-horizontal", pinned: true, run: addForm });
commands.add({ id: "reset", title: "Reset the layout", icon: "layout-dashboard", pinned: true, run: reset });
commands.add({ id: "second", title: "One second later", icon: "step-forward", run: () => { t += 1; draw(); } });

reset();
say("info", "desk", "Choose a service in any panel. The others follow.");
draw();
map.select([selected]);
map.on("view", (e) => { if (e.resized) map.fit(); });
setInterval(() => { if (!paused) { t += 1; draw(); } }, 1000);
