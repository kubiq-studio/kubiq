// `agents` since 0.5: messages to an agent that the user selected, and agents that the space starts.

import { call, str } from "./calls";
import { guard } from "./globals";
import { agents as seen } from "./work";

const nothing = () => undefined;
const EVENTS = ["text", "activity", "end"];

/** What the script holds of an agent that it started. */
class AgentRun {
  readonly agent: string;
  readonly done: Promise<{ text: string; ok: boolean; reason?: string }>;
  #listeners = new Map<string, Set<Function>>();

  constructor(agent: string) {
    this.agent = agent;
    let first: (end: any) => void = nothing;
    let failed: (e: unknown) => void = nothing;
    this.done = new Promise((resolve, reject) => { first = resolve; failed = reject; });
    // A script that does not look at `done` gets no error line about it.
    this.done.catch(nothing);
    this.#listen(first).catch(failed);
  }

  /** Ask for news until the agent is gone. The host answers when there is some, or after a time. */
  async #listen(first: (end: any) => void): Promise<void> {
    let after = 0;
    for (;;) {
      const { events, gone, dropped } = await call("agents.next", { agent: this.agent, after });
      if (dropped) console.warn(`The space did not listen in time, and old news of the agent ${this.agent} are gone.`);
      for (const { n, type, ...said } of events) {
        after = n;
        if (type === "end") first(said);
        const value = type === "end" ? said : said[type];
        for (const fn of [...(this.#listeners.get(type) ?? [])]) guard(fn, value);
      }
      if (gone) return first({ text: "", ok: false, reason: "The agent is gone." });
    }
  }

  on(name: string, fn: Function) {
    if (!EVENTS.includes(name)) throw new TypeError(`"${name}" is not an event of an agent.`);
    if (typeof fn !== "function") throw new TypeError("An event needs a function.");
    let set = this.#listeners.get(name);
    if (!set) this.#listeners.set(name, (set = new Set()));
    // Each listener is its own object, so the same function can listen twice.
    const mine = (value: any) => fn(value);
    set.add(mine);
    return () => { set!.delete(mine); };
  }
  send(text: string): Promise<void> { return agents.send(this.agent, text); }
  cancel(): Promise<void> { return agents.cancel(this.agent); }
  stop(): Promise<void> { return agents.stop(this.agent); }
}

export const agents = {
  ...seen,
  pick: (options: { reason?: string } = {}): Promise<any> => call("agents.pick", { reason: options.reason }),
  send: (agent: string, text: string): Promise<void> =>
    call("agents.send", { agent: str(agent, "agent"), text: str(text, "text") }).then(nothing),
  cancel: (agent: string): Promise<void> => call("agents.cancel", { agent: str(agent, "agent") }).then(nothing),
  stop: (agent: string): Promise<void> => call("agents.stop", { agent: str(agent, "agent") }).then(nothing),
  start: (options: any): Promise<AgentRun> =>
    call("agents.start", { ...options, prompt: str(options?.prompt, "prompt") }).then((r) => new AgentRun(r.agent)),
};
