// The agents and the tasks of the project that the window shows, in the shape that the canvas draws.

import { projects, tasks, agents, PermissionError, type Agent as LiveAgent, type Task as LiveTask, type TaskStatus } from "kubiq";
import type { Agent, Team } from "./sim";
import type { State, Task } from "./scene";

export const STATUS: Record<string, string> = {
  backlog: "Backlog", ready: "Ready", blocked: "Blocked", "in-progress": "In progress", "in-review": "In review", done: "Done", abandoned: "Abandoned",
};
export const statusWord = (s: string): string => STATUS[s] ?? s;

// A later version can add a word. An unknown one is idle, and it says its own name in the note.
const ACTIVITY: Record<string, State> = { thinking: "thinking", writing: "writing", tools: "tools", "needs-you": "needsYou", ended: "done", failed: "failed" };

function card(a: LiveAgent, known: Set<string>): Agent {
  return {
    id: a.id, name: a.title || a.name, kind: a.title ? a.name : "", harness: a.harness, model: a.model, live: true, branch: a.branch,
    task: a.task && known.has(a.task) ? a.task : null, by: a.parent,
    state: ACTIVITY[a.activity] ?? "idle", note: a.branch || a.activity, ctx: a.contextPercent,
    tokens: 0, log: [], pending: null, tools: [], spend: [], cached: 0,
  };
}

/** The live side. It listens between `start` and `stop`. */
export class Live implements Team {
  agents: Agent[] = [];
  tasks: Task[] = [];
  /** The tasks as Kubiq gives them, for the list. */
  all: LiveTask[] = [];
  project: { id: string; name: string } | null = null;
  #raw: LiveAgent[] = [];
  #off: (() => void)[] = [];
  #changed: () => void;

  constructor(changed: () => void) {
    this.#changed = changed;
  }

  agent(id: string): Agent | undefined {
    return this.agents.find((a) => a.id === id);
  }

  /** Ask once for everything, so that a refusal comes here and nobody listens in vain. */
  async start(): Promise<void> {
    const [project, all, raw] = await Promise.all([projects.current(), tasks.list(), agents.list()]);
    this.stop();
    this.project = project;
    this.all = all;
    this.#raw = raw;
    this.#build();
    this.#off = [
      projects.on("change", (e) => {
        this.project = e.projects.find((p) => p.id === e.current) ?? null;
        this.#changed();
      }),
      tasks.on("change", (e) => { this.all = e.tasks; this.#build(); this.#changed(); }),
      agents.on("change", (e) => { this.#raw = e.agents; this.#build(); this.#changed(); }),
    ];
  }

  stop(): void {
    for (const off of this.#off) off();
    this.#off = [];
  }

  #build(): void {
    const known = new Set(this.all.map((t) => t.id));
    this.agents = this.#raw.map((a) => card(a, known));
    this.tasks = this.all.map((t) => ({ id: t.id, title: t.title, shape: statusWord(t.status), session: "", blocked: t.waitsOn.length > 0 }));
  }

  // The project goes with each change, so a switch in between does not send it to another one.
  #here(): string {
    if (!this.project) throw new Error("No project is open.");
    return this.project.id;
  }
  async create(title: string): Promise<void> { await tasks.create(this.#here(), { title }); }
  async move(task: string, status: string): Promise<void> { await tasks.move(this.#here(), task, status as TaskStatus); }
}

/** What to tell a person about an error of `start`. */
export function why(e: unknown): string {
  return e instanceof PermissionError
    ? "This space may not see your agents and tasks. The Permissions button changes that."
    : `The live team is not there. ${(e as Error).message}`;
}
