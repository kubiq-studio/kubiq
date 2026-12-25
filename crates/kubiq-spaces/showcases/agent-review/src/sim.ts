// The desk: the state of each agent, and what a tick or an answer of the user does to it. Pure.

import { JOBS, type Ask, type Job } from "./work";

export type Phase = "working" | "asking" | "review" | "approved" | "stopped";
export interface Entry { id: string; time: string; title: string; text?: string; icon: string; tone?: "info" | "success" | "warning" | "danger" | "accent"; mono?: boolean }
export interface PlanStep { id: string; title: string; state: "waiting" | "active" | "done" | "failed" | "skipped"; time?: string; detail?: string }
export interface Agent {
  job: Job; phase: Phase; done: number; entries: Entry[]; context: number;
  tokens: Job["tokens"]; cost: number; ask: Ask | null; viewed: string[];
  /** The rounds of changes that the user asked for, with the words. */
  rounds: Array<{ text: string; done: boolean }>;
}

export const START = 9 * 3600 + 41 * 60;
const two = (n: number) => String(n).padStart(2, "0");
export const clock = (t: number) => `${two(Math.floor(t / 3600) % 24)}:${two(Math.floor(t / 60) % 60)}`;

function add(agent: Agent, now: number, entry: Omit<Entry, "id" | "time">): void {
  agent.entries.push({ id: String(agent.entries.length), time: clock(now), ...entry });
}

function play(agent: Agent, now: number): void {
  const beat = agent.job.beats[agent.done]!;
  agent.done += 1;
  add(agent, now, { title: beat.title, text: beat.text, icon: beat.icon, mono: beat.mono, tone: beat.ask ? "warning" : undefined });
  if (beat.ask) { agent.phase = "asking"; agent.ask = beat.ask; }
}

function finish(agent: Agent, now: number): void {
  agent.phase = "review";
  add(agent, now, { title: "Asked for your review", text: agent.job.checks, icon: "git-pull-request", tone: "accent" });
}

export function start(): Agent[] {
  return JOBS.map((job, i) => {
    const agent: Agent = { job, phase: "working", done: 0, entries: [], context: job.context, tokens: { ...job.tokens }, cost: job.cost, ask: null, viewed: [], rounds: [] };
    const from = START - job.done * 150 - i * 40;
    add(agent, from - 60, { title: "Started", text: `On ${job.branch}`, icon: "play", tone: "info" });
    while (agent.done < job.done) play(agent, from + agent.done * 150);
    if (agent.done === job.beats.length) finish(agent, from + agent.done * 150);
    return agent;
  });
}

/** One agent makes one move. The turn goes round, so two runs are the same. */
export function tick(agents: Agent[], turn: number, now: number): Agent | null {
  const busy = agents.filter((a) => a.phase === "working");
  const agent = busy[turn % Math.max(1, busy.length)];
  if (!agent) return null;
  agent.context = Math.min(97, agent.context + 3);
  agent.tokens = { cached: agent.tokens.cached + 38, input: agent.tokens.input + 6, output: agent.tokens.output + 2 };
  agent.cost = Math.round((agent.cost + 0.09) * 100) / 100;
  const round = agent.rounds.find((r) => !r.done);
  if (agent.done < agent.job.beats.length) play(agent, now);
  else if (round) {
    round.done = true;
    add(agent, now, { title: "Did the changes you asked for", text: round.text, icon: "pencil" });
    finish(agent, now);
  } else finish(agent, now);
  return agent;
}

export function answer(agent: Agent, yes: boolean, now: number): void {
  if (!agent.ask) return;
  add(agent, now, { title: yes ? "You allowed it" : "You said no", icon: yes ? "check" : "x", tone: yes ? "success" : "danger" });
  agent.ask = null;
  agent.phase = yes ? "working" : "stopped";
}

export function approve(agent: Agent, now: number): void {
  agent.phase = "approved";
  agent.viewed = agent.job.files.map((f) => f.path);
  add(agent, now, { title: "You approved the work", text: `${agent.job.branch} is merged`, icon: "git-merge", tone: "success" });
}

export function askForChanges(agent: Agent, text: string, now: number): void {
  agent.phase = "working";
  agent.viewed = [];
  agent.rounds.push({ text, done: false });
  add(agent, now, { title: "You asked for changes", text, icon: "message-square", tone: "warning" });
}

export function resume(agent: Agent, now: number): void {
  agent.phase = "working";
  // The question comes again, as a real agent would ask it again.
  agent.done = Math.max(0, agent.done - 1);
  add(agent, now, { title: "You started it again", icon: "play", tone: "info" });
}

export const activity = (a: Agent): string =>
  a.phase === "asking" ? "needs-you" : a.phase === "working" ? (a.job.beats[Math.min(a.done, a.job.beats.length - 1)]!.activity === "needs-you" ? "thinking" : a.job.beats[Math.min(a.done, a.job.beats.length - 1)]!.activity)
    : a.phase === "stopped" ? "failed" : "ended";

export const PHASE: Record<Phase, { text: string; tone: "info" | "warning" | "accent" | "success" | "danger"; status: string }> = {
  working: { text: "Working", tone: "info", status: "in-progress" },
  asking: { text: "Needs you", tone: "warning", status: "blocked" },
  review: { text: "Ready for review", tone: "accent", status: "in-review" },
  approved: { text: "Merged", tone: "success", status: "done" },
  stopped: { text: "Stopped", tone: "danger", status: "blocked" },
};

export function plan(a: Agent): PlanStep[] {
  const { job, done, phase } = a;
  const at = done < job.beats.length ? job.beats[done]!.step : job.plan.length;
  const steps: PlanStep[] = job.plan.map((title, i) => {
    const mine = job.beats.filter((b) => b.step === i).length;
    const played = job.beats.slice(0, done).filter((b) => b.step === i).length;
    const state = i < at ? "done" : i > at ? "waiting" : phase === "stopped" ? "failed" : "active";
    return { id: String(i), title, state, detail: state === "active" && mine > 1 ? `${played} of ${mine}` : undefined };
  });
  a.rounds.forEach((r, i) => steps.push({ id: `round-${i}`, title: "Do the changes you asked for", state: r.done ? "done" : done < job.beats.length ? "waiting" : "active", detail: r.text }));
  steps.push({ id: "review", title: "Your review", state: phase === "approved" ? "done" : phase === "review" ? "active" : "waiting" });
  return steps;
}

export function counts(diff: string): { plus: number; minus: number } {
  const lines = diff.split("\n");
  return {
    plus: lines.filter((l) => l.startsWith("+") && !l.startsWith("+++")).length,
    minus: lines.filter((l) => l.startsWith("-") && !l.startsWith("---")).length,
  };
}

/** The files that exist so far. A file appears with the first beat that writes. */
export function filesOf(a: Agent) {
  const writes = a.job.beats.slice(0, a.done).filter((b) => b.activity === "writing").length;
  return a.done >= a.job.beats.length ? a.job.files : a.job.files.slice(0, writes);
}

export const progress = (a: Agent): number => (a.phase === "approved" ? 1 : a.done / (a.job.beats.length + 1));
