// The state of the space: which source, what it said last, and the loops that ask it again.

import { ui, space } from "kubiq";
import { DockerProblem, type Container, type Image, type LogLine, type Source, type Usage, type Verb } from "./model";
import { docker } from "./docker";
import { sample } from "./sample";

const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));
const REFRESH = Math.max(500, Number(space.settings.refreshMs) || 2000);
const LINES = Math.min(999, Math.max(1, Number(space.settings.logLines) || 200));
const KEEP = 60;

export interface History { cpu: number[]; memory: number[]; last: Usage }

export const app = {
  phase: "looking" as "looking" | "ready" | "problem",
  problem: null as DockerProblem | null,
  version: "",
  sample: false,
  paused: false,
  view: "containers" as "containers" | "images",
  show: "all", filter: "",
  containers: [] as Container[],
  images: [] as Image[],
  log: [] as LogLine[],
  history: new Map<string, History>(),
  total: { cpu: [] as number[], memory: [] as number[] },
  selected: null as string | null,
  image: null as string | null,
  /** What a container does now, until Docker says that it is done. */
  pending: new Map<string, Verb>(),
  /** A command that failed by itself, for example because the user denied only that one. */
  notes: {} as Partial<Record<"images" | "usage" | "logs", string>>,
};

/** Set by main: draw everything again, and arrange the panels for the phase. */
export const hooks = { redraw: () => {}, arrange: () => {} };
export const chosen = (): Container | undefined => app.containers.find((c) => c.id === app.selected);

let source: Source = docker;
let sim: ReturnType<typeof sample> | null = null;
/** An answer of an earlier source is dropped. */
let epoch = 0;

function fail(e: unknown): void {
  app.problem = e instanceof DockerProblem ? e : new DockerProblem("failed", e instanceof Error ? e.message : String(e));
  app.phase = "problem";
  console.warn(`Docker: ${app.problem.why}. ${app.problem.message}`);
  hooks.arrange();
  hooks.redraw();
}

/** Ask for one part. When it fails alone, the rest of the screen stays. */
async function part<T>(name: keyof typeof app.notes, ask: Promise<T>, other: T): Promise<T> {
  try {
    const got = await ask;
    delete app.notes[name];
    return got;
  } catch (e) {
    if (e instanceof DockerProblem && e.why === "stopped") throw e;
    note(name, e);
    return other;
  }
}

function note(name: keyof typeof app.notes, e: unknown): void {
  app.notes[name] = e instanceof DockerProblem && e.why === "denied" ? "You denied this command." : (e as Error).message;
}

export async function open(useSample: boolean): Promise<void> {
  const mine = ++epoch;
  unfollow();
  sim = useSample ? sample(sleep) : null;
  source = sim ?? docker;
  Object.assign(app, { phase: "looking", problem: null, sample: useSample, containers: [], images: [], log: [], selected: null, image: null, notes: {}, view: "containers", show: "all", filter: "" });
  app.history.clear();
  app.pending.clear();
  app.total = { cpu: [], memory: [] };
  hooks.redraw();
  try {
    app.version = await source.open();
    if (mine !== epoch) return;
    if (sim) {
      // A past, so that the charts of the sample are not empty at the start.
      for (let i = 0; i < 40; i += 1) { sim.advance(REFRESH / 1000); take(await sim.usage()); }
    }
    await refresh(mine);
    if (mine !== epoch) return;
    app.phase = "ready";
    hooks.arrange();
    hooks.redraw();
    void loop(mine, refresh, 0);
    if (!sim) void loop(mine, measure, 1);
  } catch (e) {
    if (mine === epoch) fail(e);
  }
}

/** Ask, wait for the answer, sleep, ask again. A slow Docker never gets two questions of one kind. */
async function loop(mine: number, step: (mine: number) => Promise<void>, first: 0 | 1): Promise<void> {
  // The sample stands still for a moment first, so that the first picture is always the same.
  if (!first) await sleep(sim ? 4000 : REFRESH);
  while (mine === epoch) {
    if (!app.paused) {
      try {
        if (sim) { sim.advance(REFRESH / 1000); take(await sim.usage()); }
        await step(mine);
        if (mine !== epoch) return;
        hooks.redraw();
      } catch (e) {
        if (mine === epoch) stop(e);
        return;
      }
    }
    await sleep(REFRESH);
  }
}

async function refresh(mine: number): Promise<void> {
  const [containers, images] = await Promise.all([source.containers(), part("images", source.images(), [])]);
  if (mine !== epoch) return;
  app.containers = containers.sort((a, b) => (a.name < b.name ? -1 : 1));
  app.images = images;
  if (!chosen()) app.selected = (app.containers.find((c) => c.state === "running" && c.health === "unhealthy") ?? app.containers.find((c) => c.state === "running") ?? app.containers[0])?.id ?? null;
  follow();
}

/** Docker is gone: every loop ends, and the log too. */
function stop(e: unknown): void {
  epoch += 1;
  unfollow();
  fail(e);
}

/** `docker stats` takes about two seconds to measure, so it has its own loop. */
async function measure(mine: number): Promise<void> {
  const list = await part("usage", source.usage(), []);
  if (mine === epoch && !app.notes.usage) take(list);
}

/** The log that is open: of which container, and if it ran at the start. */
let log: { id: string; live: boolean; stop(): void } | null = null;
let drawn = false;

function unfollow(): void {
  log?.stop();
  log = null;
}

/** Keep the log of the chosen container open. Docker ends it with the container, so a start opens it again. */
function follow(): void {
  const c = chosen();
  const live = c?.state === "running";
  if (c && log?.id === c.id && (log.live || !live)) {
    log.live = live;
    return;
  }
  unfollow();
  app.log = [];
  delete app.notes.logs;
  if (!c) return;
  const { stop, done } = source.follow(c.id, LINES, (lines) => {
    if (log !== mine) return;
    // Docker has two streams for a container. The time puts their lines in one order.
    app.log = [...app.log, ...lines].sort((a, b) => (a.stamp < b.stamp ? -1 : a.stamp > b.stamp ? 1 : 0)).slice(-LINES);
    // A busy container writes more often than a person can read.
    if (drawn || app.paused) return;
    drawn = true;
    setTimeout(() => { drawn = false; hooks.redraw(); }, 100);
  });
  const mine = (log = { id: c.id, live, stop });
  // It ended by itself, so the next look at a container that runs opens it again.
  done.then(() => { mine.live = false; }, (e) => {
    if (log !== mine) return;
    note("logs", e);
    hooks.redraw();
  });
}

/**
 * Keep the last readings of each container. Docker rounds network and disk totals to three digits,
 * so the space shows the totals and draws no rate from them.
 */
function take(list: Usage[]): void {
  const push = (values: number[], v: number) => { values.push(v); if (values.length > KEEP) values.shift(); };
  for (const u of list) {
    const h = app.history.get(u.id) ?? { cpu: [], memory: [], last: u };
    push(h.cpu, u.cpu);
    push(h.memory, u.memory);
    h.last = u;
    app.history.set(u.id, h);
  }
  for (const id of app.history.keys()) if (!list.some((u) => u.id === id)) app.history.delete(id);
  push(app.total.cpu, list.reduce((n, u) => n + u.cpu, 0));
  push(app.total.memory, list.reduce((n, u) => n + u.memory, 0));
}

export function select(id: string): void {
  app.selected = id;
  follow();
  hooks.redraw();
}

const WORDS: Record<Verb, { title: string; ok: string; text: string; done: string }> = {
  start: { title: "Start this container?", ok: "Start", text: "starts with the options that it was created with.", done: "started" },
  stop: { title: "Stop this container?", ok: "Stop", text: "gets a signal to end. After ten seconds Docker kills it.", done: "stopped" },
  restart: { title: "Restart this container?", ok: "Restart", text: "stops and starts again. Its connections break.", done: "restarted" },
};

export async function act(verb: Verb, id: string): Promise<void> {
  const c = app.containers.find((x) => x.id === id);
  if (!c || app.pending.has(id)) return;
  const words = WORDS[verb];
  const yes = await ui.confirm({
    title: words.title, ok: words.ok, danger: verb !== "start",
    text: `${c.name} ${words.text}${app.sample ? " This is sample data: nothing on this machine changes." : ""}`,
  });
  const mine = epoch;
  // The list can change while the question is open.
  if (!yes || app.pending.has(id) || !app.containers.some((x) => x.id === id)) return;
  app.pending.set(id, verb);
  hooks.redraw();
  try {
    await source.act(verb, id);
    if (mine !== epoch) return;
    if (sim) take(await sim.usage());
    ui.toast(`${c.name} ${words.done}`, { tone: "success", id });
  } catch (e) {
    if (mine !== epoch) return;
    ui.toast(`${c.name}: ${(e as Error).message}`, { tone: "danger", id });
  }
  app.pending.delete(id);
  try { await refresh(mine); } catch (e) { if (mine === epoch) stop(e); return; }
  hooks.redraw();
}
