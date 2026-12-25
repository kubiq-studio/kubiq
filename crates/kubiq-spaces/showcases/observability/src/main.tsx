// Observability: one dashboard surface, the clock and the commands.

import { ui, layout, commands, space, batch } from "kubiq";
import { Column, Scroll } from "kubiq/a2ui";
import { view, model, zoomTo, RANGES } from "./view/data";
import { toolbar, type Controls } from "./view/toolbar";
import { panels, traffic, type Picks } from "./view/panels";

const dash = ui.a2ui<any>("dash");
const sent = new Map<string, string>();

function put(pointer: string, value: unknown): void {
  const text = JSON.stringify(value) ?? "";
  if (sent.get(pointer) === text) return;
  sent.set(pointer, text);
  dash.set(pointer, value);
}

/** Every number goes through the model. Only what changed crosses to the interface. */
function draw(): void {
  batch(() => {
    const m = model() as any;
    traffic.keys = m.traffic.keys;
    put("/env", view.env);
    put("/service", view.service);
    put("/range", view.zoom ? "" : view.range);
    put("/refresh", view.refresh);
    put("/window", m.window);
    put("/subtitle", `${m.firing} firing`);
    put("/selected", view.service === "all" ? null : view.service);
    for (const [key, s] of Object.entries(m.stats as Record<string, Record<string, unknown>>)) {
      for (const [field, value] of Object.entries(s)) put(`/stats/${key}/${field}`, value);
    }
    for (const chart of ["requests", "latency", "cpu"]) {
      put(`/${chart}/labels`, m[chart].labels);
      put(`/${chart}/series`, m[chart].series);
    }
    put("/traffic/labels", m.traffic.labels);
    put("/traffic/series", m.traffic.series);
    for (const key of ["budget", "alerts", "services", "slow"]) put(`/${key}`, m[key]);
    dash.refresh();
    ui.status([
      { id: "env", text: view.env, icon: "server", tone: "muted" },
      { id: "alerts", text: `${m.firing} ${m.firing === "1" ? "alert" : "alerts"} firing`, icon: "bell", tone: m.firing === "0" ? "success" : "warning" },
    ]);
  });
}

function pick(service: string): void {
  view.service = view.service === service ? "all" : service;
  draw();
}

const controls: Controls = {
  env: (v) => { view.env = v; draw(); },
  service: (v) => { view.service = v; draw(); },
  range: (v) => { if (RANGES[v]) { view.range = v; view.zoom = null; draw(); } },
  refresh: (v) => { view.refresh = v; draw(); },
  reset: () => { view.zoom = null; draw(); },
};

const picks: Picks = {
  zoom: (chart, from, to) => { if (zoomTo(chart, from, to)) draw(); },
  service: pick,
};

function pauseCommand(): void {
  commands.add({
    id: "pause", title: view.paused ? "Resume" : "Pause", icon: view.paused ? "play" : "pause", pinned: true,
    run: () => { view.paused = !view.paused; pauseCommand(); draw(); },
  });
}

function step(seconds: number): void {
  view.now += seconds;
  draw();
}

dash.render(() => (
  <Column>
    {toolbar(controls)}
    <Scroll>{panels(picks)}</Scroll>
  </Column>
));

layout.set({ centre: { panels: [{ id: "dash", surface: dash, flush: true }] } });

pauseCommand();
commands.add({ id: "refresh", title: "Refresh", icon: "rotate-cw", run: () => step(1) });
commands.add({ id: "reset-zoom", title: "Reset zoom", icon: "zoom-out", run: () => controls.reset() });

draw();

// Time passes each second. The screen follows at the chosen rate.
let waited = 0;
setTimeout(() => setInterval(() => {
  if (view.paused) return;
  view.now += 1;
  waited += 1;
  const every = Number(view.refresh);
  if (every && waited >= every && !view.zoom) { waited = 0; draw(); }
}, Number(space.settings.tickMs) || 1000), 4000);
