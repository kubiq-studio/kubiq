// `channel`: functions that agents of Kubiq can call, and events that they can subscribe to.
// `src/channel.rs` checks each message again, and what the user allowed.

import { host, parse, send, stringify } from "./host";
import { PermissionError, str, takers } from "./calls";
import { describeError } from "./globals";
import { schedule } from "./surface";

/** What the manifest has. It does not say what the user allowed. */
const asks: any = parse(host.info()).channel ?? {};

// The numbers of `src/limits.rs`. The error comes here, at the line that is wrong.
const FUNCTIONS = 64;
const EVENTS = 32;
const ABOUT = 1_000;
const SHAPE = 8 << 10;
const ERROR_CHARS = 4_000;
const NAME = /^[a-z][A-Za-z0-9_.-]{0,63}$/;

const functions = new Map<string, any>();
const events = new Map<string, any>();
let changed = false;

function sendChannel(): void {
  if (!changed) return;
  changed = false;
  send("channel", {
    functions: [...functions.values()].map(({ name, about, input, output }) => ({ name, about, input, output })),
    events: [...events.values()],
  });
}

function change(): void {
  changed = true;
  schedule(undefined, sendChannel);
}

/** A copy of a description, so that a later change of the object changes nothing here. */
function shape(value: unknown, what: string): any {
  const json = stringify(value);
  if (json === undefined) return null;
  if (encodeURIComponent(json).replace(/%../g, "x").length > SHAPE) throw new RangeError(`${what} is larger than ${SHAPE >> 10} KiB as JSON.`);
  return parse(json);
}

/** The checks that a function and an event share. */
function named(call: string, table: "functions" | "events", name: unknown, options: any, held: Map<string, any>, most: number): { name: string; about: string } {
  if (!asks[table]) throw new PermissionError(`${call}: not in the manifest. Add \`${table} = true\` under \`[permissions.channel]\` in space.toml.`, "channel");
  const id = str(name, "name");
  if (!NAME.test(id)) throw new TypeError(`${call}: "${id.slice(0, 64)}" is not a name. Start with a small letter. Use letters, digits, "_", "." and "-", 64 at most.`);
  const about = str(options?.about, "about");
  if (!about.trim()) throw new TypeError(`${call}: about is empty. An agent reads there what "${id}" is for.`);
  if ([...about].length > ABOUT) throw new RangeError(`${call}: about of "${id}" is longer than ${ABOUT} characters.`);
  if (!held.has(id) && held.size >= most) throw new RangeError(`${call}: a space has ${most} ${table} at most.`);
  return { name: id, about };
}

export const channel = {
  expose(name: string, options: any, run: (args: any, call: { agent: string }) => unknown): () => void {
    const row = named("channel.expose", "functions", name, options, functions, FUNCTIONS);
    if (typeof run !== "function") throw new TypeError("channel.expose: run must be a function.");
    const own = { ...row, input: shape(options.input, "input"), output: shape(options.output, "output"), run };
    functions.set(name, own);
    change();
    return () => {
      if (functions.get(name) !== own) return;
      functions.delete(name);
      change();
    };
  },
  event(name: string, options: any): (data?: unknown) => void {
    const row = named("channel.event", "events", name, options, events, EVENTS);
    events.set(name, { ...row, data: shape(options.data, "data") });
    change();
    return (data) => {
      // The host sends only what is declared, so the declaration goes first.
      sendChannel();
      send("emit", { event: name, data: data ?? null });
    };
  },
};

takers.set("call", (msg: { ask: string; function: string; args: any; agent: string }) => {
  const reply = (ok: boolean, value: unknown) => send("called", { ask: msg.ask, ok, value });
  const fail = (e: any) => {
    let text = "The function failed.";
    try { text = describeError(e).slice(0, ERROR_CHARS); } catch {}
    reply(false, text);
  };
  const done = (value: unknown) => {
    try { reply(true, value ?? null); } catch (e) { fail(e); }
  };
  const f = functions.get(msg.function);
  if (!f) return reply(false, `The space has no function \`${msg.function}\` now.`);
  try {
    const value = f.run(msg.args, Object.freeze({ agent: msg.agent }));
    if (value && typeof value.then === "function") value.then(done, fail);
    else done(value);
  } catch (e) {
    fail(e);
  }
});
