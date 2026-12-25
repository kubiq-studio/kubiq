// Azure map: one simulated subscription in a tree, on a board and in an inspector. A choice in
// one of them is the choice in all of them.

import { ui, layout, commands, batch, space } from "kubiq";
import { estate, view, hooks } from "./app";
import { count, usd } from "./format";
import { board, drawBoard, resetPlaces } from "./view/board";
import { tree, drawTree } from "./view/tree";
import { inspector } from "./view/inspector";
import { costForm, chartForm, bill } from "./view/boxes";
import { drawFlow } from "./view/flow";

function status(): void {
  const alerts = estate.alerts();
  ui.status([
    { id: "clock", text: view.paused ? `Paused at ${estate.time()}` : `Live ${estate.time()}`, icon: view.paused ? "pause" : "radio", tone: view.paused ? "warning" : "success" },
    { id: "traffic", text: `${count(estate.traffic())} req/s`, icon: "activity" },
    { id: "alerts", text: alerts.length ? `${alerts.length} open ${alerts.length === 1 ? "alert" : "alerts"}` : "No open alert", icon: "triangle-alert", tone: alerts.length ? "warning" : "muted" },
    { id: "cost", text: `${usd(bill().forecast)} forecast`, icon: "circle-dollar-sign", tone: "muted" },
    { id: "seed", text: `seed ${space.settings.seed}`, tone: "muted" },
  ]);
  layout.update("inspector", { badge: alerts.length ? String(alerts.length) : undefined });
}

function draw(): void {
  batch(() => {
    drawBoard();
    drawTree();
    inspector.refresh();
    costForm.refresh();
    chartForm.refresh();
    drawFlow();
    status();
  });
}
hooks.redraw = draw;

hooks.select = (id) => {
  if (view.selected === id) return;
  view.selected = id;
  draw();
};

layout.set({
  left: { size: 216, panels: [{ id: "tree", title: "Resources", icon: "list-tree", surface: tree }] },
  centre: { panels: [{ id: "map", title: "Map", icon: "map", surface: board, flush: true }] },
  right: { size: 284, panels: [{ id: "inspector", title: "Inspector", icon: "sliders-horizontal", surface: inspector }] },
});

commands.add({ id: "pause", title: "Pause", icon: "pause", pinned: true, run: () => { view.paused = !view.paused; draw(); } });
commands.add({ id: "step", title: "Step 30 s", icon: "fast-forward", pinned: true, run: () => { for (let i = 0; i < 30; i++) estate.tick(); draw(); } });
commands.add({ id: "fit", title: "Show the whole map", icon: "maximize", run: () => board.fit() });
commands.add({ id: "reset", title: "Put every card back in its place", icon: "layout-grid", run: resetPlaces });

draw();
board.fit();
setInterval(() => { if (!view.paused) { estate.tick(); draw(); } }, Number(space.settings.tickMs) || 1000);
console.log(`Azure map: ${estate.resources.length} resources, ${estate.flows.length} flows, seed ${space.settings.seed}`);
