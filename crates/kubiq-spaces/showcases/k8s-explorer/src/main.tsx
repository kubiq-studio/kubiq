// K8s Explorer: wires the three panels, the clock and the commands.

import { ui, layout, commands, space, batch } from "kubiq";
import { cluster, hooks, view } from "./view/app";
import { nav, drawNav } from "./view/nav";
import { list, drawList } from "./view/list";
import { detail } from "./view/detail";

let paused = false;

function draw(): void {
  batch(() => {
    drawList();
    drawNav();
    detail.refresh();
    status();
  });
}
hooks.redraw = draw;

function status(): void {
  const ready = cluster.pods.filter((p) => p.ready).length;
  const bad = cluster.pods.filter((p) => !cluster.healthy(p)).length;
  const pressure = cluster.nodes.filter((n) => n.memPressure).length;
  ui.status([
    { id: "cluster", text: view.offline ? "staging-eu-2: offline" : cluster.name, icon: "ship-wheel", tone: view.offline ? "muted" : "default" },
    { id: "pods", text: `${ready}/${cluster.pods.length} pods ready`, tone: bad ? "warning" : "success", icon: "box" },
    ...(pressure ? [{ id: "nodes", text: "node-c: memory pressure", tone: "warning" as const, icon: "triangle-alert" }] : []),
    { id: "live", text: paused ? "paused" : `live · ${cluster.time()}`, tone: "muted", icon: paused ? "pause" : "activity" },
  ]);
}

function pauseCommand(): void {
  commands.add({
    id: "pause", title: paused ? "Resume" : "Pause", icon: paused ? "play" : "pause", pinned: true,
    run: () => { paused = !paused; pauseCommand(); status(); },
  });
}

layout.set({
  left: { size: 200, panels: [{ id: "nav", title: "Explorer", icon: "list-tree", surface: nav, flush: true }] },
  centre: { panels: [{ id: "main", surface: list, flush: true }] },
  right: { size: 284, panels: [{ id: "detail", title: "Details", icon: "panel-right", surface: detail }] },
});

pauseCommand();
commands.add({ id: "refresh", title: "Refresh", icon: "rotate-cw", run: () => { cluster.tick(); draw(); } });

draw();
// The first screen stands still for a moment, then the cluster moves.
setTimeout(() => setInterval(() => {
  if (paused) return;
  cluster.tick();
  draw();
}, Number(space.settings.tickMs) || 1000), 4000);
