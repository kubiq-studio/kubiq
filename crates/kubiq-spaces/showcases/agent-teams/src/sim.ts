// The simulation: seeded, advanced by `tick`. No `kubiq` import.

import { SEATS, TASKS, type Act, type Line, type Permission, type Seat, type State, type Task } from "./scene";

export interface Agent extends Omit<Seat, "acts" | "refused" | "log" | "later"> {
  state: State;
  note: string;
  log: Line[];
  pending: Permission | null;
  tools: { name: string; uses: number }[];
  spend: number[];
  cached: number;
  /** An agent of Kubiq, and not of the simulation. It has no tokens and no log. */
  live?: boolean;
  branch?: string;
}

/** What the canvas and the panels need: the simulation or the live side. */
export interface Team {
  agents: Agent[];
  tasks: Task[];
  agent(id: string): Agent | undefined;
}

export type Bucket = "running" | "waiting" | "error" | "ended";

export const working = (s: State): boolean => s === "thinking" || s === "writing" || s === "tools";

export function bucket(s: State): Bucket {
  if (s === "failed") return "error";
  if (working(s)) return "running";
  if (s === "needsYou" || s === "idle") return "waiting";
  return "ended";
}

/** Dollars for a million tokens, to show a spend. Invented. */
const RATE: Record<string, number> = { opus: 9, sonnet: 3, haiku: 0.8, "gemini-2.5-pro": 2.5, "gpt-5-codex": 3, "gpt-5": 3, "gpt-5-mini": 0.5, "qwen3-coder": 0.4 };
export const cost = (a: Agent): number => (a.tokens / 1e6) * (RATE[a.model] ?? 1);

/** A tool is the first word of what was run. */
function count(a: Agent, line: string): void {
  const name = line.split(/[ :]/)[0]!;
  const used = a.tools.find((t) => t.name === name);
  if (used) used.uses++;
  else a.tools.push({ name, uses: 1 });
}

interface Run { acts: Act[]; at: number; left: number }

export class Sim implements Team {
  agents: Agent[] = [];
  tasks: Task[] = TASKS.map((t) => ({ ...t }));
  time = 0;
  #runs = new Map<string, Run>();
  #seed: number;
  #added = 0;

  constructor(seed: number) {
    this.#seed = seed >>> 0 || 1;
    for (const seat of SEATS) if (!seat.later) this.#start(seat);
  }

  #random(): number {
    let x = this.#seed;
    x ^= x << 13; x ^= x >>> 17; x ^= x << 5;
    this.#seed = x >>> 0;
    return this.#seed / 0x1_0000_0000;
  }

  agent(id: string): Agent | undefined {
    return this.agents.find((a) => a.id === id);
  }

  #start(seat: Seat): Agent {
    const { acts, refused, log, later, ...facts } = seat;
    const spend = Array.from({ length: 16 }, () => Math.round(this.#random() * seat.tokens / 20));
    const agent: Agent = { ...facts, state: "queued", note: "", log: [...log], pending: null, tools: [], spend, cached: 0.55 + this.#random() * 0.35 };
    for (const line of log) if (line.who === "tool") count(agent, line.text);
    this.agents.push(agent);
    this.#runs.set(agent.id, { acts, at: -1, left: 0 });
    this.#next(agent);
    return agent;
  }

  #next(a: Agent): void {
    const run = this.#runs.get(a.id)!;
    let at = run.at + 1;
    // A script with no end state goes round again.
    if (at >= run.acts.length) at = 0;
    const act = run.acts[at]!;
    run.at = at;
    run.left = act.ticks;
    a.state = act.state;
    a.note = act.note;
    a.pending = act.ask ?? null;
    if (act.say) a.log.push({ who: "agent", text: act.say });
    if (act.state === "tools") {
      a.log.push({ who: "tool", text: act.note });
      count(a, act.note);
    }
    if (act.spawn && !this.agent(act.spawn)) {
      const seat = SEATS.find((s) => s.id === act.spawn);
      if (seat) this.#start(seat);
    }
  }

  tick(): void {
    this.time++;
    for (const a of [...this.agents]) {
      const run = this.#runs.get(a.id)!;
      if (working(a.state)) {
        const used = Math.round(800 + this.#random() * (a.delegate ? 2_400 : 9_000));
        a.tokens += used;
        a.ctx = Math.min(96, a.ctx + (this.#random() < 0.35 ? 1 : 0));
        a.spend = [...a.spend.slice(1), used];
      }
      // Zero ticks holds for ever. A permission holds until the answer.
      if (a.pending || run.left === 0) continue;
      if (--run.left === 0) this.#next(a);
    }
  }

  answer(id: string, allow: boolean): void {
    const a = this.agent(id);
    if (!a?.pending) return;
    const run = this.#runs.get(id)!;
    a.log.push({ who: "you", text: `${allow ? "Allowed" : "Denied"}: ${a.pending.command}` });
    a.pending = null;
    if (!allow) {
      const seat = SEATS.find((s) => s.id === id);
      run.acts = seat?.refused ?? [{ state: "idle", note: "Waiting for you", ticks: 0 }];
      run.at = -1;
    }
    this.#next(a);
  }

  /** A message from the user: the agent thinks about it, then answers. */
  send(id: string, text: string): void {
    const a = this.agent(id);
    if (!a || a.pending) return;
    a.log.push({ who: "you", text });
    this.#runs.set(id, {
      at: -1, left: 0,
      acts: [
        { state: "thinking", note: "Reading your message", ticks: 3 },
        { state: "idle", note: "Waiting for you", ticks: 0, say: "Done. I changed the plan as you asked." },
      ],
    });
    this.#next(a);
  }

  /** A new agent, started by the user on a task. */
  add(task: string): Agent {
    const n = ++this.#added;
    return this.#start({
      id: `new-${n}`, name: `Worker ${n + 1}`, kind: "worker", harness: "claude-code", model: "sonnet",
      task, by: "lead", ctx: 3, tokens: 0, log: [],
      acts: [
        { state: "starting", note: "Starting the harness", ticks: 2 },
        { state: "thinking", note: "Reading the task", ticks: 4 },
        { state: "tools", note: "rg -n TODO src", ticks: 3 },
      ],
    });
  }

  assign(id: string, task: string): void {
    const a = this.agent(id);
    if (!a) return;
    a.task = task;
    for (const d of this.agents) if (d.delegate && d.by === id) d.task = task;
  }
}
