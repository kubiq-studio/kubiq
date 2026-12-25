// Agent Teams: wires the simulation or the live team, the canvas, the filter bar, the inspector and the clock.

import { ui, layout, commands, space, state, bind, batch } from "kubiq";
import { Column, Toolbar, Select, Segmented, CheckBox, Button, IconButton, Spacer, Table, Surface } from "kubiq/a2ui";
import { Sim, bucket, type Team } from "./sim";
import { Live, why } from "./live";
import { liveAgent, liveTasks, liveTeam, nobody } from "./live-panels";
import { SESSIONS } from "./scene";
import { map, draw, rearrange, moved, places, tokens, STATE, type Filter } from "./draw";
import { panel, agent, team, type Actions } from "./inspector";

const sim = new Sim(Number(space.settings.seed) || 11);
let selected: string | null = null;
let paused = false;

const page = ui.a2ui("page", { source: "sample", session: "all", state: "all", hideDone: false });
const tasks = ui.a2ui("tasks", { draft: "" });

// One of the two is on the screen. The other one stands still.
let source = "sample" as "sample" | "live";
let fitted = false;
const live = new Live(() => { if (source === "live") render(); });
const shownTeam = (): Team => (source === "live" ? live : sim);
const filter = (): Filter => (source === "live" ? { ...page.model, session: "all" } : page.model) as Filter;

function render(): void {
  batch(() => {
    draw(shownTeam(), filter());
    page.refresh();
    panel.refresh();
    tasks.refresh();
    if (source === "live") {
      // The first cards come when they come. After that, the view is the one of the user.
      if (!fitted && live.agents.length) { fitted = true; rearrange(live, filter()); draw(live, filter()); map.fit(); }
      const asks = live.agents.filter((a) => a.state === "needsYou").length;
      ui.status([
        { id: "agents", text: `${live.agents.length} agents · ${live.tasks.length} tasks`, icon: "bot" },
        ...(asks ? [{ id: "needs", text: `${asks} needs you`, tone: "warning" as const, icon: "shield-alert" }] : []),
        { id: "live", text: live.project ? `live from ${live.project.name}` : "no project", tone: "muted", icon: "activity" },
      ]);
      return;
    }
    const needs = sim.agents.filter((a) => a.pending).length;
    ui.status([
      { id: "agents", text: `${sim.agents.filter((a) => !a.delegate).length} agents · ${sim.agents.filter((a) => a.delegate).length} delegates`, icon: "bot" },
      ...(needs ? [{ id: "needs", text: `${needs} needs you`, tone: "warning" as const, icon: "shield-alert" }] : []),
      { id: "spend", text: `${tokens(sim.agents.reduce((n, a) => n + a.tokens, 0))} tokens`, icon: "coins" },
      { id: "live", text: paused ? "paused" : "live", tone: "muted", icon: paused ? "pause" : "activity" },
    ]);
  });
}

function select(id: string | null): void {
  if (id === selected) return;
  selected = id;
  panel.set("/draft", "");
  panel.refresh();
}

const actions: Actions = {
  answer(id, allow) {
    const a = sim.agent(id);
    if (!a) return;
    sim.answer(id, allow);
    ui.toast(allow ? `${a.name} goes on` : `${a.name} was told no`, allow ? "success" : "warning");
    render();
  },
  send(id) {
    const text = String(panel.model.draft).trim();
    if (!text) return;
    sim.send(id, text);
    panel.set("/draft", "");
    render();
  },
  select(id) {
    map.select(id ? [id] : []);
    select(id);
  },
};

map.on("select", (e) => select(e.ids.length === 1 && shownTeam().agent(e.ids[0]!) ? e.ids[0]! : null));

// Delegates follow their card, so a drag reports them too.
map.on("move", (e) => {
  for (const m of e.nodes) {
    const a = shownTeam().agent(m.id);
    if (!a) continue;
    moved(a.id, { x: m.x, y: m.y });
    // Onto open ground is not a hand-over: the card keeps its task, and the fence follows it.
    // A space cannot give a live agent another task.
    if (!a.live && !a.delegate && m.group && m.group !== a.task) {
      sim.assign(a.id, m.group);
      ui.toast(`${a.name} now serves “${sim.tasks.find((t) => t.id === m.group)!.title}”`);
    }
  }
  render();
});

page.onInput(() => render());

/** Go to the other team. A refusal, or no Kubiq behind this space, leaves the simulated one. */
async function choose(next: string): Promise<void> {
  if (next === source) return;
  if (next === "live") {
    try { await live.start(); } catch (e) {
      page.set("/source", "sample");
      ui.toast(why(e), "warning");
      return;
    }
  } else live.stop();
  source = next === "live" ? "live" : "sample";
  state.set("source", source);
  page.set("/source", source);
  page.set("/state", "all");
  fitted = false;
  map.select([]);
  select(null);
  rearrange(shownTeam(), filter());
  render();
  map.fit();
}
const toSample = () => void choose("sample");

function tidyUp(): void {
  rearrange(shownTeam(), filter());
  render();
  map.fit();
}

// The new card must show: it goes to a task of the chosen session, and the state filter opens.
function add(): void {
  const session = filter().session;
  const mine = sim.tasks.filter((t) => session === "all" || t.session === session);
  const chosen = sim.agent(selected ?? "")?.task;
  const task = mine.find((t) => t.id === chosen) ?? mine[0]!;
  const a = sim.add(task.id);
  page.set("/state", "all");
  render();
  actions.select(a.id);
}

page.render(() => (
  <Column gap={0}>
    <Toolbar>
      <Segmented value={bind("/source")} options={[{ label: "Simulated", value: "sample" }, { label: "Live", value: "live" }]} onChange={(e) => choose(e.context.value)} />
      {source === "live" ? null : <Select value={bind("/session")} width={140} options={[{ label: "All sessions", value: "all" }, ...SESSIONS.map((s) => ({ label: s.name, value: s.id }))]} />}
      <Select value={bind("/state")} width={120} options={[{ label: "All states", value: "all" }, { label: "Running", value: "running" }, { label: "Waiting", value: "waiting" }, { label: "Error", value: "error" }, { label: "Ended", value: "ended" }]} />
      <CheckBox label="Hide done" value={bind("/hideDone")} />
      <Spacer />
      <Button label="Rearrange" variant="borderless" icon="layout-dashboard" onClick={tidyUp} />
      <IconButton icon="maximize" label="Fit" onClick={() => map.fit()} />
      {source === "live" ? null : <Button label="New agent" variant="primary" icon="plus" onClick={add} />}
    </Toolbar>
    {source === "live" && !live.agents.length ? nobody(live, toSample) : <Surface surface={map} />}
  </Column>
));

panel.render(() => {
  if (source === "live") {
    const mine = selected ? live.agent(selected) : undefined;
    return mine ? liveAgent(live, mine, () => actions.select(null)) : liveTeam(live);
  }
  const a = selected ? sim.agent(selected) : undefined;
  return a ? agent(sim, a, actions) : team(sim, actions);
});

tasks.render(() => source === "live" ? liveTasks(live, tasks, (id) => {
  if (live.agents.some((a) => a.task === id)) map.fit({ ids: [id] });
}) : (
  <Table rowKey="id" fill
    columns={[
      { key: "title", title: "Task" },
      { key: "agents", title: "Agents", kind: "number", width: 64, align: "end" },
      { key: "state", title: "State", kind: "status", width: 96 },
    ]}
    rows={sim.tasks.map((t) => {
      const mine = sim.agents.filter((a) => a.task === t.id && !a.delegate);
      const worst = mine.find((a) => a.pending) ?? mine.find((a) => bucket(a.state) === "running") ?? mine[0];
      return { id: t.id, title: t.title, agents: mine.length, state: worst ? { text: STATE[worst.state].word, tone: STATE[worst.state].tone } : "empty" };
    })}
    onRow={(e) => {
      const first = sim.agents.find((a) => a.task === e.context.key && !a.delegate);
      if (!first) return;
      actions.select(first.id);
      map.fit({ ids: [e.context.key] });
      layout.focus("agent");
    }} />
));

function pauseCommand(): void {
  commands.add({
    id: "pause", title: paused ? "Resume" : "Pause", icon: paused ? "play" : "pause", pinned: true,
    run: () => { paused = !paused; pauseCommand(); if (source === "sample") render(); },
  });
}

function step(): void {
  if (source === "live") return;
  sim.tick();
  render();
}

pauseCommand();
commands.add({ id: "step", title: "Step", icon: "step-forward", pinned: true, run: step });
commands.add({ id: "tidy", title: "Rearrange the cards", icon: "layout-dashboard", run: tidyUp });

layout.set({
  centre: { panels: [{ id: "graph", title: "Teams", icon: "mode-teams", surface: page, flush: true }] },
  right: { size: 320, panels: [
    { id: "agent", title: "Agent", icon: "bot", surface: panel },
    { id: "tasks", title: "Tasks", icon: "mode-tasks", surface: tasks, flush: true },
  ] },
});

rearrange(sim, filter());
render();
map.fit();
if (state.get<string>("source", "sample") === "live") void choose("live");

// The first screen stands still for a moment, then the team moves.
setTimeout(() => setInterval(() => {
  if (!paused) step();
}, Number(space.settings.tickMs) || 1500), 3000);
