// Puts a team on the canvas: one node for each agent, a fence for each task, spawn links.

import { ui, type CanvasNode, type Tone } from "kubiq";
import { bucket, working, type Agent, type Team } from "./sim";
import type { State } from "./scene";
import { CARD, SUB, tidy, place, type At } from "./arrange";

export const STATE: Record<State, { word: string; tone: Tone }> = {
  queued: { word: "queued", tone: "muted" },
  starting: { word: "starting", tone: "muted" },
  thinking: { word: "thinking", tone: "info" },
  writing: { word: "writing", tone: "info" },
  tools: { word: "tools", tone: "info" },
  needsYou: { word: "needs you", tone: "warning" },
  idle: { word: "idle", tone: "success" },
  done: { word: "done", tone: "muted" },
  failed: { word: "failed", tone: "danger" },
};

export const tokens = (n: number): string => (n < 1000 ? String(n) : n < 1e6 ? `${(n / 1000).toFixed(n < 1e5 ? 1 : 0)}k` : `${(n / 1e6).toFixed(2)}M`);
export const ctxTone = (pct: number): Tone => (pct >= 90 ? "danger" : pct >= 75 ? "warning" : "default");
export const identity = (a: Agent): string => (a.delegate ? `${a.kind} · ${a.model}` : [a.kind, a.harness, a.model].filter(Boolean).join(" · "));

export interface Filter { session: string; state: string; hideDone: boolean }

/** The agents on the canvas. "Hide done" is about delegates and live agents: a simulated one stays. */
export function shown(team: Team, f: Filter): Agent[] {
  return team.agents.filter((a) => {
    const task = team.tasks.find((t) => t.id === a.task);
    if (f.session !== "all" && task && task.session !== f.session) return false;
    if (f.hideDone && (a.delegate || a.live) && a.state === "done") return false;
    if (f.state === "all") return true;
    // A card and its delegates show together when one of them is in the state.
    const top = a.delegate ? a.by : a.id;
    return team.agents.some((x) => (x.id === top || (x.delegate && x.by === top)) && bucket(x.state) === f.state);
  });
}

export const map = ui.canvas("teams", { controls: true });
export const places = new Map<string, At>();
const drawn = new Map<string, string>();

export function rearrange(team: Team, f: Filter): void {
  places.clear();
  for (const [id, at] of tidy(shown(team, f), team.tasks)) places.set(id, at);
}

function card(team: Team, a: Agent): CanvasNode {
  const s = STATE[a.state];
  const size = a.delegate ? SUB : CARD;
  const task = team.tasks.find((t) => t.id === a.task);
  const badges: { text: string; tone?: Tone }[] = [];
  if (!a.delegate) badges.push({ text: `${a.ctx}% ctx`, tone: ctxTone(a.ctx) });
  if (!a.live) badges.push({ text: `${tokens(a.tokens)} tok` });
  badges.push({ text: s.word, tone: s.tone });
  return {
    id: a.id,
    group: a.task,
    follow: a.delegate ? a.by : null,
    w: size.w,
    h: size.h,
    title: a.name,
    subtitle: identity(a),
    text: a.delegate || !task ? a.note : task.title,
    icon: `harness-${a.harness}`,
    tone: s.tone,
    status: s.tone,
    busy: working(a.state),
    badges,
  };
}

/** Bring the canvas up to date. Only a node that changed is written. */
export function draw(team: Team, f: Filter): void {
  const agents = shown(team, f);
  const ids = new Set(agents.map((a) => a.id));
  const tasks = team.tasks.filter((t) => agents.some((a) => a.task === t.id));

  const stale = [
    ...map.nodes.filter((n) => !ids.has(n.id)).map((n) => n.id),
    ...map.groups.filter((g) => !tasks.some((t) => t.id === g.id)).map((g) => g.id),
  ];
  if (stale.length) {
    for (const id of stale) drawn.delete(id);
    map.remove(...stale);
  }
  // The canvas takes the edges of a removed node with it, so forget those too.
  const kept = new Set([...map.nodes, ...map.groups, ...map.edges].map((x) => x.id));
  for (const id of [...drawn.keys()]) if (!kept.has(id)) drawn.delete(id);

  for (const t of tasks) {
    const before = team.tasks.find((x) => x.id === t.waitsOn);
    const waits = t.blocked || before && !team.agents.filter((a) => a.task === before.id && !a.delegate).every((a) => a.state === "done");
    const group = {
      id: t.id, title: t.title, pad: CARD.pad, tone: (waits ? "warning" : "default") as Tone,
      subtitle: waits ? `${t.shape} · not ready` : t.shape,
    };
    const key = JSON.stringify(group);
    if (drawn.get(t.id) !== key) {
      drawn.set(t.id, key);
      map.group(group);
    }
  }

  for (const a of agents) {
    let at = places.get(a.id);
    if (!at) places.set(a.id, (at = place(a, agents, places)));
    const node = { ...card(team, a), ...at };
    const key = JSON.stringify(node);
    if (drawn.get(a.id) !== key) {
      drawn.set(a.id, key);
      map.node(node);
    }
  }

  const links = agents.filter((a) => a.by && ids.has(a.by));
  const gone = map.edges.filter((e) => !links.some((a) => e.id === `link:${a.id}`)).map((e) => e.id);
  if (gone.length) {
    for (const id of gone) drawn.delete(id);
    map.remove(...gone);
  }
  for (const a of links) {
    const id = `link:${a.id}`;
    // A delegate hangs on a rail at the left of its parent. A spawn goes from card to card. The
    // canvas does not route round a card, so a spawn to a lower card of a column goes down the
    // outer side of the column.
    const loose = a.task !== null && team.agent(a.by!)?.task === null;
    const lower = loose && agents.some((o) => o !== a && !o.delegate && o.task === a.task && places.get(o.id)!.y < places.get(a.id)!.y);
    const tone: Tone = a.state === "needsYou" ? "warning" : "muted";
    const [fromSide, toSide] = lower
      ? places.get(a.id)!.x < places.get(a.by!)!.x - CARD.w / 2 ? (["left", "left"] as const) : (["right", "right"] as const)
      : loose ? (["bottom", "top"] as const) : (["auto", "auto"] as const);
    const edge = a.delegate
      ? { id, from: a.by!, to: a.id, fromSide: "left" as const, toSide: "left" as const, route: "elbow" as const, arrow: "none" as const, tone: "muted" as const }
      : { id, from: a.by!, to: a.id, fromSide, toSide, route: "elbow" as const, arrow: "end" as const, dash: "dashed" as const, tone };
    const key = JSON.stringify(edge);
    if (drawn.get(id) !== key) {
      drawn.set(id, key);
      map.edge(edge);
    }
  }
}

/** The user moved a card: keep the place, and forget what was drawn for it. */
export function moved(id: string, at: At): void {
  places.set(id, at);
  drawn.delete(id);
}
