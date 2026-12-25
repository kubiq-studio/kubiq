// The map: resource groups as fences, resources as cards, traffic on the lines, and three boxes
// that hold other surfaces.

import { ui, type CanvasNode, type CanvasEdge, type Tone } from "kubiq";
import { GROUPS, SUBSCRIPTION, type Resource, type Flow } from "../sim";
import { count, percent } from "../format";
import { estate, view, hooks } from "../app";
import { costForm, chartForm } from "./boxes";
import { flowPage } from "./flow";

export const board = ui.canvas("map", { grid: true, controls: true, minimap: false, connect: false });

const W = 168;
const H = 84;
const COL = 224;
const ROW = 98;
/** Where each resource stands: a column and a top edge. */
const PLACE: Record<string, [number, number]> = {
  fd: [0, 0], agw: [0, ROW],
  kv: [0, 274], ai: [0, 274 + ROW], log: [0, 274 + 2 * ROW],
  web: [1, 0], api: [1, ROW], sb: [1, 2 * ROW], func: [1, 3 * ROW],
  st: [2, 0], sql: [2, ROW], cosmos: [2, 2 * ROW], redis: [2, 3 * ROW],
};
export const BOXES = ["box-cost", "box-metrics", "box-flow"];

const TONE: Record<string, Tone | undefined> = { success: undefined, warning: "warning", danger: "danger", muted: "muted" };

function card(r: Resource): CanvasNode {
  const health = estate.health(r);
  const cpu = estate.last(r, "cpu");
  const load = estate.last(r, "load");
  const hot = r.state === "Degraded" && cpu > 80;
  const second = r.state === "Stopped" ? { text: "stopped", tone: "muted" as Tone }
    : r.state === "Restarting" ? { text: "restarting", tone: "warning" as Tone }
    : r.state === "Failed" ? { text: `${percent(estate.last(r, "errors"))} errors`, tone: "danger" as Tone }
    : hot ? { text: `${r.id === "sql" ? "DTU" : "CPU"} ${percent(cpu)}`, tone: "warning" as Tone }
    : { text: `${count(load)} ${r.kind.unit}`, tone: (r.state === "Degraded" ? "warning" : "info") as Tone };
  const [col, y] = PLACE[r.id];
  return {
    id: r.id, group: r.group, x: col * COL, y, w: W, h: H, title: r.name, subtitle: r.kind.title, icon: r.kind.icon,
    tone: TONE[health] ?? "default", status: health === "success" ? "success" : (health as Tone),
    busy: r.state === "Degraded" || r.state === "Restarting" || r.state === "Failed",
    badges: [{ text: r.sku }, second],
  };
}

function line(f: Flow): CanvasEdge {
  const to = estate.resource(f.to)!;
  const health = estate.health(to);
  const live = f.rps > 0.5;
  if (f.quiet) {
    return { id: f.id, from: f.from, to: f.to, label: f.label ?? "", dash: "dashed", tone: "muted", animated: false, width: 1 };
  }
  return {
    id: f.id, from: f.from, to: f.to, label: live ? `${count(f.rps)}/s` : "no traffic",
    tone: !live ? "muted" : health === "danger" ? "danger" : health === "warning" ? "warning" : "default",
    dash: live ? "solid" : "dotted", animated: live,
    // The width says how much goes through: 1 to 3.5 units.
    width: live ? Math.round((1 + Math.min(2.5, f.rps / 480)) * 2) / 2 : 1,
  };
}

let drawn = new Map<string, string>();
let moved = new Map<string, { x: number; y: number }>();

/** Send what changed since the last call. A tick changes badges and labels, not the whole map. */
export function drawBoard(): void {
  const next = new Map<string, string>();
  const put = <T extends { id: string }>(record: T, send: (r: T) => void) => {
    const text = JSON.stringify(record);
    next.set(record.id, text);
    if (drawn.get(record.id) !== text) send(record);
  };
  for (const g of GROUPS) {
    const list = estate.inGroup(g.id);
    const bad = list.filter((r) => estate.health(r) !== "success").length;
    put({
      id: g.id, title: g.title, icon: g.icon, tone: g.tone, layout: "free" as const, pad: 16, accepts: false,
      badges: bad ? [{ text: `${bad} alert`, tone: "warning" as Tone }] : [{ text: "ok", tone: "success" as Tone }],
    }, (r) => board.group(r));
  }
  for (const r of estate.resources) {
    const node = card(r);
    // A card that the user moved keeps its place.
    const at = moved.get(r.id);
    put(at ? { ...node, ...at } : node, (n) => board.node(n));
  }
  for (const f of estate.flows) put(line(f), (e) => board.edge(e));
  drawn = new Map([...drawn, ...next]);
  const want = view.selected && !BOXES.includes(view.selected) && view.selected !== "sub" ? [view.selected] : [];
  const has = board.selection.filter((id) => !BOXES.includes(id));
  if (JSON.stringify(has) !== JSON.stringify(want)) board.select(want);
}

// The boxes: a form, a chart and a page, each a surface of its own inside a node.
board.node({ id: "box-cost", title: "Cost this month", icon: "circle-dollar-sign", tone: "accent", surface: costForm, x: 3 * COL - 24, y: -30, w: 264, h: 392, resizable: true });
board.node({ id: "box-metrics", title: "Live metrics", icon: "chart-line", tone: "info", surface: chartForm, x: 3 * COL - 24, y: 376, w: 264, h: 318, resizable: true });
board.node({ id: "box-flow", title: "Request flow", icon: "git-fork", tone: "chart-2", surface: flowPage, x: COL, y: 414, w: 2 * COL - 56 - 24, h: 264, resizable: true });
void SUBSCRIPTION;

board.on("select", (e) => {
  const id = e.ids.find((x) => !BOXES.includes(x));
  // The title row of a box selects the box. That is not a choice of a resource.
  if (!id && e.ids.length) return;
  hooks.select(id ?? null, "board");
});
board.on("move", (e) => { for (const m of e.nodes) if (!BOXES.includes(m.id)) moved.set(m.id, { x: m.x, y: m.y }); });
board.on("open", (e) => { if (estate.resource(e.id)) board.fit({ ids: [e.id, ...estate.flows.filter((f) => f.from === e.id || f.to === e.id).map((f) => (f.from === e.id ? f.to : f.from))] }); });

export function resetPlaces(): void {
  moved = new Map();
  drawn = new Map();
  drawBoard();
  board.fit();
}
