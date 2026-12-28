// The module `kubiq/nsh` of an NSH view: the way to the program of the space. `view.d.ts` has its
// contract. The interface runs it before the view.

import { host } from "nsh";

const EARLY = 256;
const listeners = new Map();
/** The events that came before the first listener of their name. */
let early = [];

host.on("event", ({ name, data }) => {
  const set = listeners.get(name);
  if (!set || !set.size) {
    early.push({ name, data });
    if (early.length > EARLY) early.shift();
    return;
  }
  for (const fn of [...set]) {
    try { fn(data); } catch (e) { console.error(e); }
  }
});

const text = (v) => {
  if (typeof v === "string") return v;
  if (v instanceof Error) return v.stack ? `${v.name}: ${v.message}\n${v.stack}` : String(v);
  try { return JSON.stringify(v) ?? String(v); } catch { return String(v); }
};
// The console of a view is the console of its space.
for (const level of ["debug", "log", "info", "warn", "error"]) {
  console[level] = (...args) => host.post("line", { level, text: args.map(text).join(" ").slice(0, 8192) });
}

export const space = Object.freeze({
  data: host.params.data,
  emit(name, data) {
    host.post("emit", { name: String(name), data: data === undefined ? null : data });
  },
  on(name, fn) {
    let set = listeners.get(name);
    if (!set) listeners.set(name, (set = new Set()));
    set.add(fn);
    const waiting = early.filter((e) => e.name === name);
    early = early.filter((e) => e.name !== name);
    for (const e of waiting) fn(e.data);
    return () => { set.delete(fn); };
  },
  call(name, ...args) {
    // 0 is no time limit: the program can wait for an answer of the user.
    return host.call("call", { name: String(name), args }, { timeout: 0 });
  },
});
