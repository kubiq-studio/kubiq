// Docker Live: the panels, the commands and the first look for Docker.

import { ui, layout, commands, batch } from "kubiq";
import { app, hooks, open } from "./app";
import { drawList, list } from "./view/list";
import { detail } from "./view/detail";

hooks.redraw = () => batch(() => {
  drawList();
  detail.refresh();
  status();
});

/** Without Docker there is nothing to put in a second panel. */
hooks.arrange = () => {
  const centre = { panels: [{ id: "list", surface: list, flush: true }] };
  pauseCommand();
  if (app.phase !== "ready") layout.set({ centre });
  else layout.set({ centre, right: { size: 288, panels: [{ id: "detail", title: "Details", icon: "panel-right", surface: detail, flush: true }] } });
};

function status(): void {
  if (app.phase !== "ready") {
    ui.status([{ id: "docker", text: app.phase === "looking" ? "looking for Docker" : "no Docker", icon: "container", tone: app.phase === "looking" ? "muted" : "warning" }]);
    return;
  }
  const running = app.containers.filter((c) => c.state === "running").length;
  const sick = app.containers.filter((c) => c.state === "running" && c.health === "unhealthy").length;
  ui.status([
    { id: "docker", text: app.version, icon: app.sample ? "flask-conical" : "container", tone: app.sample ? "warning" : "default" },
    { id: "running", text: `${running} of ${app.containers.length} running`, icon: "box", tone: "muted" },
    ...(sick ? [{ id: "sick", text: `${sick} unhealthy`, icon: "heart-pulse", tone: "danger" as const }] : []),
    { id: "live", text: app.paused ? "paused" : "live", icon: app.paused ? "pause" : "activity", tone: "muted" },
  ]);
}

/** The title row has the button only while there is something to pause. */
let pause: (() => void) | null = null;
function pauseCommand(): void {
  pause?.();
  pause = null;
  if (app.phase !== "ready") return;
  pause = commands.add({
    id: "pause", title: app.paused ? "Resume" : "Pause", icon: app.paused ? "play" : "pause", pinned: true,
    run: () => { app.paused = !app.paused; pauseCommand(); hooks.redraw(); },
  });
}

commands.add({ id: "look", title: "Look for Docker again", icon: "rotate-cw", run: () => void open(false) });
commands.add({ id: "sample", title: "Show sample data", icon: "flask-conical", run: () => void open(true) });
hooks.arrange();
void open(false);
