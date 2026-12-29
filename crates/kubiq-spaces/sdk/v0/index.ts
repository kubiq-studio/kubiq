// The `kubiq` module of 0.1, and the part of it that every version has (`kubiq.ts` adds the rest).
// It also takes every message the host sends in.

import { host, send, stringify, parse } from "./host";
import { PermissionError, answer, call, pending, response, str, takers } from "./calls";
import { output, spawn } from "./programs";
import { format, guard, reportError, describeError, fireTimer, timerCount } from "./globals";
import { Base, registry, embedded, schedule, flush, surfaceId, isSurface } from "./surface";
import { a2ui, A2ui } from "./a2ui";
import { canvas, Canvas } from "./canvas";

const info = parse(host.info());

// ── powers ──────────────────────────────────────────────────────────────────

export { PermissionError };

export const fs = {
  read: (path: string): Promise<string> => call("fs.read", { path: str(path, "path") }),
  write: (path: string, text: string): Promise<void> => call("fs.write", { path: str(path, "path"), text: str(text, "text") }).then(() => undefined),
  list: (path: string): Promise<any[]> => call("fs.list", { path: str(path, "path") }),
  exists: (path: string): Promise<boolean> => call("fs.exists", { path: str(path, "path") }),
};

export const http = {
  fetch: (url: string, init: any = {}): Promise<any> =>
    call("http.fetch", { url: String(url), method: init.method, headers: init.headers, body: init.body, timeoutMs: init.timeoutMs }).then(response),
};

export const proc = {
  spawn: (name: string, args: string[] = []) => spawn("proc.spawn", { name: str(name, "name"), args }),
  exec: (name: string, args: string[] = [], options: any = {}): Promise<any> =>
    call("proc.exec", { name: str(name, "name"), args, stdin: options.stdin, timeoutMs: options.timeoutMs }),
};

// ── HTML surfaces ───────────────────────────────────────────────────────────

/** A surface whose inside is code of its own: a page or a view. The two sides exchange messages. */
abstract class Linked extends Base {
  #listeners = new Map<string, Set<Function>>();
  #exposed = new Map<string, Function>();

  protected abstract _emit(name: string, json: string): void;
  protected abstract _answer(call: number, ok: boolean, json: string): void;

  emit(name: string, data?: unknown): void {
    if (!this.closed) this._emit(String(name), stringify(data === undefined ? null : data));
  }

  on(name: string, fn: (data: any) => void) {
    let set = this.#listeners.get(name);
    if (!set) this.#listeners.set(name, (set = new Set()));
    set.add(fn);
    return () => { set!.delete(fn); };
  }

  expose(name: string, fn: (...args: any[]) => unknown): void {
    this.#exposed.set(name, fn);
  }

  /** An event or a call from the inside. */
  _message(msg: { kind: string; name: string; data?: any; args?: any[]; call?: number }): void {
    if (msg.kind === "emit") {
      const set = this.#listeners.get(msg.name);
      if (set) for (const fn of [...set]) guard(fn, msg.data);
      return;
    }
    const id = msg.call || 0;
    const done = (ok: boolean, value: any) => {
      let json: string;
      try { json = stringify(value === undefined ? null : value); } catch (e) { ok = false; json = stringify(describeError(e)); }
      if (!this.closed) this._answer(id, ok, json);
    };
    const fn = this.#exposed.get(msg.name);
    if (!fn) return done(false, `There is no exposed function "${msg.name}".`);
    try {
      Promise.resolve(fn(...(Array.isArray(msg.args) ? msg.args : []))).then(
        (v) => done(true, v),
        (e) => { reportError(e); done(false, describeError(e)); },
      );
    } catch (e) {
      reportError(e);
      done(false, describeError(e));
    }
  }

  /** Close again after an open that failed. */
  protected _failed(): void {
    this.closed = true;
    registry.delete(this.id);
    send("close", { surface: this.id });
  }

  _flush(): void {}
  _inspect(): any {
    return { listeners: [...this.#listeners.keys()], exposed: [...this.#exposed.keys()] };
  }
}

class Html extends Linked {
  static KIND = "html";
  readonly kind = "html";
  url = "";
  page: string;

  constructor(id: string, page: string, data: unknown, live: boolean) {
    super(id, live ? { live } : {});
    this.page = page;
    const out = parse(host.htmlOpen(id, page, stringify(data === undefined ? null : data)));
    if (out.error) {
      this._failed();
      throw new Error(out.error);
    }
    this.url = out.url;
  }

  protected _emit(name: string, json: string): void { host.htmlEmit(this.id, name, json); }
  protected _answer(call: number, ok: boolean, json: string): void { host.htmlAnswer(this.id, call, ok, json); }
  _inspect(): any { return { page: this.page, url: this.url, ...super._inspect() }; }
}

// ── NSH surfaces ────────────────────────────────────────────────────────────

class Nsh extends Linked {
  static KIND = "nsh";
  readonly kind = "nsh";
  file: string;

  constructor(id: string, file: string, data: unknown, look: string) {
    super(id);
    this.file = file;
    const out = parse(host.nshOpen(id, file, stringify(data === undefined ? null : data), look));
    if (out.error) {
      this._failed();
      if (out.error.startsWith("ui.nsh: the permission")) throw new PermissionError(out.error, "ui:nsh");
      throw new Error(out.error);
    }
  }

  protected _emit(name: string, json: string): void {
    send("nsh", { surface: this.id, told: { kind: "emit", name, data: parse(json) } });
  }
  protected _answer(call: number, ok: boolean, json: string): void {
    send("nsh", { surface: this.id, told: { kind: "answer", call, ok, data: parse(json) } });
  }
  _inspect(): any { return { file: this.file, ...super._inspect() }; }
}

// ── ui ──────────────────────────────────────────────────────────────────────

const theme = { dark: !!info.theme.dark, tokens: info.theme.tokens || {} };
const themeListeners = new Set<Function>();
let statusItems: any[] | null = null;

export const ui = {
  a2ui,
  canvas,
  html(id: string, page: string, options: { data?: unknown; render?: string } = {}) {
    const { data, render = "picture" } = options;
    if (render !== "picture" && render !== "live") throw new TypeError(`render is "picture" or "live", not "${render}".`);
    const old = registry.get(id);
    if (old) {
      if (old.kind !== "html") throw new Error(`The surface "${id}" exists and is a ${old.kind} surface.`);
      return old;
    }
    return new Html(id, str(page, "page"), data, render === "live");
  },
  nsh(id: string, file: string, options: { data?: unknown; look?: string } = {}) {
    const { data, look = "kubiq" } = options;
    if (look !== "kubiq" && look !== "standard") throw new TypeError(`look is "kubiq" or "standard", not "${look}".`);
    const old = registry.get(id);
    if (old) {
      if (old.kind !== "nsh") throw new Error(`The surface "${id}" exists and is a ${old.kind} surface.`);
      return old;
    }
    return new Nsh(id, str(file, "file"), data, look);
  },
  toast(text: string, options: any = {}): void {
    const { tone, id } = typeof options === "string" ? { tone: options, id: undefined } : options;
    send("toast", { text: String(text), tone: tone || "default", id: id === undefined ? null : String(id) });
  },
  clipboard: {
    write(text: string): void { send("clipboard", str(text, "text")); },
  },
  confirm(spec: any): Promise<boolean> {
    const s = typeof spec === "string" ? { title: spec } : spec;
    return call("ui.dialog", { type: "confirm", title: String(s.title), text: s.text || "", ok: s.ok, danger: !!s.danger }).then((v) => v === true);
  },
  prompt(spec: any): Promise<string | null> {
    const s = typeof spec === "string" ? { title: spec } : spec;
    return call("ui.dialog", { type: "prompt", title: String(s.title), text: s.text || "", value: s.value || "", placeholder: s.placeholder || "" }).then((v) =>
      v === null || v === undefined ? null : String(v),
    );
  },
  status(items: any[]): void {
    statusItems = items.map((i) => ({ id: String(i.id), text: String(i.text), tone: i.tone || "default", icon: i.icon ?? null }));
    schedule(undefined, sendStatus);
  },
  get theme() { return theme; },
  onTheme(fn: () => void) {
    themeListeners.add(fn);
    return () => { themeListeners.delete(fn); };
  },
};

function sendStatus(): void {
  if (statusItems) send("status", statusItems);
}

// ── layout ──────────────────────────────────────────────────────────────────

const REGIONS = ["left", "centre", "right", "bottom"] as const;
let current: Record<string, any> = {};
let layoutSet = false;
/** The panels of `layout.dock`. `layout.set` does not change them. */
const DOCKS = 8;
let docks: { side: string; panel: any; raise: number }[] = [];
/** A later number says that the panel comes to the front again. It never goes back in one run. */
let raises = 0;
const layoutListeners = { activate: new Set<Function>(), close: new Set<Function>() };

function panel(p: any): any {
  if (isSurface(p)) return { id: p.id, title: p.id, icon: null, badge: null, surface: p.id, closable: false, flush: false, dock: null };
  if (!p || typeof p !== "object" || p.surface === undefined) throw new TypeError("A panel needs a surface.");
  const surface = surfaceId(p.surface);
  const id = typeof p.id === "string" && p.id ? p.id : surface;
  return { id, title: p.title ?? id, icon: p.icon ?? null, badge: p.badge ?? null, surface, closable: !!p.closable, flush: !!p.flush, dock: p.dock == null ? null : !!p.dock };
}

function region(r: any): any {
  if (r === null || r === undefined) return null;
  if (isSurface(r)) return { size: null, panels: [panel(r)], active: null };
  if (Array.isArray(r)) return { size: null, panels: r.map(panel), active: null };
  if (Array.isArray(r.groups)) {
    const groups = r.groups.map(region).filter((g: any) => g);
    const direction = r.direction ?? "row";
    if (direction !== "row" && direction !== "column") throw new TypeError(`direction is "row" or "column", not "${direction}".`);
    return { size: r.size ?? null, share: r.share ?? null, panels: [], active: null, direction, groups };
  }
  if (Array.isArray(r.panels)) return { size: r.size ?? null, share: r.share ?? null, panels: r.panels.map(panel), active: r.active ?? null };
  return { size: r.size ?? null, panels: [panel(r)], active: null };
}

function sendLayout(): void {
  send("layout", { ...current, docks });
}

/** Every stack of panels in a region. */
const stacks = (r: any): any[] => (r ? (r.groups?.length ? r.groups.flatMap(stacks) : [r]) : []);

/** The region of a panel, its stack, and its place in the stack. */
function find(id: string): [string, any, number] | null {
  for (const name of REGIONS) {
    for (const r of stacks(current[name])) {
      const at = r.panels.findIndex((p: any) => p.id === id);
      if (at >= 0) return [name, r, at];
    }
  }
  return null;
}

/** A region without its empty groups. A split with one group left is that group. */
function tidy(r: any): any {
  if (!r?.groups?.length) return r?.panels.length ? r : null;
  const groups = r.groups.map(tidy).filter((g: any) => g);
  if (!groups.length) return null;
  if (groups.length === 1) return { ...groups[0], size: r.size, share: r.share };
  r.groups = groups;
  return r;
}

/** Put a new stack beside a stack, in the place where that one is. */
function splitAt(r: any, stack: any, next: any, direction: string): any {
  if (r === stack) {
    const { size, share } = r;
    return { size, share, panels: [], active: null, direction, groups: [{ ...r, size: null, share: null }, next] };
  }
  const at = (r.groups || []).indexOf(stack);
  if (at >= 0 && (r.direction || "row") === direction) {
    r.groups.splice(at + 1, 0, next);
    return r;
  }
  if (r.groups) r.groups = r.groups.map((g: any) => splitAt(g, stack, next, direction));
  return r;
}

const docked = (id: string) => docks.find((d) => d.panel.id === id);

function dropPanel(id: string): boolean {
  if (docked(id)) {
    docks = docks.filter((d) => d.panel.id !== id);
    return true;
  }
  const hit = find(id);
  if (!hit) return false;
  const [name, r, at] = hit;
  r.panels.splice(at, 1);
  if (r.active === id) r.active = r.panels.length ? r.panels[Math.max(0, at - 1)].id : null;
  current[name] = tidy(current[name]);
  return true;
}

export const layout = {
  set(next: any): void {
    const out: Record<string, any> = {};
    for (const name of REGIONS) out[name] = region(next[name] ?? (name === "centre" ? next.center : undefined));
    current = out;
    // A panel stands in one place. The newest call says where.
    docks = docks.filter((d) => !find(d.panel.id));
    layoutSet = true;
    schedule(undefined, sendLayout);
  },
  open(where: string, p: any, options: { near?: string; split?: string } = {}): void {
    const name = where === "center" ? "centre" : where;
    if (!REGIONS.includes(name as any)) throw new TypeError(`"${where}" is not a region.`);
    const next = panel(p);
    dropPanel(next.id);
    const empty = { size: null, panels: [] as any[], active: null };
    const near = options.near === undefined ? null : find(options.near);
    let r = near && near[0] === name ? near[1] : stacks(current[name])[0];
    if (!r) r = current[name] = empty;
    else if (options.split) {
      if (options.split !== "row" && options.split !== "column") throw new TypeError(`split is "row" or "column", not "${options.split}".`);
      current[name] = splitAt(current[name], r, empty, options.split);
      r = empty;
    }
    r.panels.push(next);
    r.active = next.id;
    layoutSet = true;
    schedule(undefined, sendLayout);
  },
  dock(where: string, p: any): void {
    const side = where === "center" ? "centre" : where;
    if (!REGIONS.includes(side as any)) throw new TypeError(`"${where}" is not a side.`);
    const next = panel(isSurface(p) ? { surface: p, closable: true } : { ...p, closable: p?.closable ?? true });
    const old = docked(next.id);
    if (!old && docks.length >= DOCKS) throw new RangeError(`layout.dock holds ${DOCKS} panels at one time. Close one before you open another.`);
    if (old) Object.assign(old, { side, panel: next, raise: ++raises });
    else {
      dropPanel(next.id);
      docks.push({ side, panel: next, raise: ++raises });
    }
    schedule(undefined, sendLayout);
  },
  close(id: string): void {
    if (dropPanel(id)) schedule(undefined, sendLayout);
  },
  focus(id: string): void {
    const dock = docked(id);
    if (dock) {
      dock.raise = ++raises;
      return schedule(undefined, sendLayout);
    }
    const hit = find(id);
    if (!hit) return;
    hit[1].active = id;
    schedule(undefined, sendLayout);
  },
  update(id: string, patch: any): void {
    const dock = docked(id);
    if (dock) {
      dock.panel = panel({ ...dock.panel, ...patch, id, surface: patch.surface ?? dock.panel.surface });
      return schedule(undefined, sendLayout);
    }
    const hit = find(id);
    if (!hit) return;
    const old = hit[1].panels[hit[2]];
    hit[1].panels[hit[2]] = panel({ ...old, ...patch, id: old.id, surface: patch.surface ?? old.surface });
    schedule(undefined, sendLayout);
  },
  on(name: "activate" | "close", fn: (panel: string) => void) {
    const set = layoutListeners[name];
    if (!set) throw new TypeError(`"${name}" is not a layout event.`);
    set.add(fn);
    return () => { set.delete(fn); };
  },
};

// The older versions of 0.x have this same file, and not the names that came later.
const minor = Number(String(info.api).split(".")[1]);
if (minor < 6) delete (layout as any).dock;
if (minor < 7) delete (ui as any).nsh;

function layoutChange(change: any): void {
  if (change.type === "activate") {
    const hit = find(change.panel);
    if (hit) hit[1].active = change.panel;
    for (const fn of [...layoutListeners.activate]) guard(fn, change.panel);
  } else if (change.type === "close") {
    dropPanel(change.panel);
    for (const fn of [...layoutListeners.close]) guard(fn, change.panel);
  } else if (change.type === "resize") {
    const r = current[change.region === "center" ? "centre" : change.region];
    if (r) r.size = change.size;
  } else if (change.type === "share") {
    const [name, ...path] = String(change.group).split("/");
    let r = current[name];
    for (const at of path) r = r?.groups?.[Number(at)];
    r?.groups?.forEach((g: any, i: number) => { g.share = change.shares[i] ?? g.share; });
  }
}

/** A space that never sets a layout gets its top surfaces as tabs in the centre. */
function defaultLayout(): void {
  if (layoutSet) return;
  const tops = [...registry.values()].filter((s) => !embedded.has(s.id) && !docks.some((d) => d.panel.surface === s.id));
  if (!tops.length) return;
  current = { left: null, centre: region(tops), right: null, bottom: null };
  sendLayout();
}

// ── the instance ────────────────────────────────────────────────────────────

const closers = new Set<Function>();

export const space = {
  id: info.id as string,
  name: info.name as string,
  version: info.version as string,
  api: info.api as string,
  settings: Object.freeze(info.settings) as Record<string, any>,
  reloaded: !!info.reloaded,
  onClose(fn: () => void) {
    closers.add(fn);
    return () => { closers.delete(fn); };
  },
};

export const state = {
  get(key: string, fallback?: any): any {
    const json = host.stateGet(String(key));
    return json === undefined || json === null ? fallback : parse(json);
  },
  set(key: string, value: unknown): void {
    const json = stringify(value);
    if (json === undefined) return state.delete(key);
    const refused = host.stateSet(String(key), json);
    if (refused) throw new RangeError(refused);
  },
  delete(key: string): void { host.stateDelete(String(key)); },
  keys(): string[] { return parse(host.stateKeys()); },
  clear(): void { host.stateClear(); },
};

const commandList = new Map<string, any>();

function sendCommands(): void {
  send("commands", [...commandList.values()].map((c) => ({ id: c.id, title: c.title, icon: c.icon ?? null, key: c.key ?? null, pinned: !!c.pinned })));
}

export const commands = {
  add(command: any) {
    if (!command || typeof command.id !== "string" || typeof command.run !== "function") throw new TypeError("A command needs an id and a run function.");
    commandList.set(command.id, { ...command, title: String(command.title ?? command.id) });
    schedule(undefined, sendCommands);
    return () => {
      if (commandList.get(command.id)?.run === command.run) commandList.delete(command.id);
      schedule(undefined, sendCommands);
    };
  },
};

export function bind(pointer: string): any {
  return { path: str(pointer, "pointer") };
}

export function batch(fn: () => void): void {
  try { fn(); } finally { flush(); }
}

// ── messages from the host ──────────────────────────────────────────────────

function dispatch(kind: string, json: string): string | undefined {
  const msg = json ? parse(json) : undefined;
  switch (kind) {
    case "timer": fireTimer(msg); break;
    case "answer": answer(msg); break;
    case "output": output(msg); break;
    case "action": {
      const s = registry.get(msg.surface);
      if (s instanceof A2ui) s._action(msg);
      break;
    }
    case "input": {
      const s = registry.get(msg.surface);
      if (s instanceof A2ui) s._input(msg.pointer, msg.value);
      break;
    }
    case "canvas": {
      const s = registry.get(msg.surface);
      if (s instanceof Canvas) s._event(msg.event);
      break;
    }
    case "html": {
      const s = registry.get(msg.surface);
      if (s instanceof Html) s._message(msg);
      else if (msg.kind === "call") host.htmlAnswer(msg.surface, msg.call || 0, false, stringify("The surface is closed."));
      break;
    }
    case "nsh": {
      const s = registry.get(msg.surface);
      if (s instanceof Nsh) s._message(msg);
      break;
    }
    case "layout": layoutChange(msg.change); break;
    case "command": {
      const c = commandList.get(msg.id);
      if (c) guard(c.run);
      break;
    }
    case "theme":
      theme.dark = !!msg.dark;
      theme.tokens = msg.tokens || {};
      for (const fn of [...themeListeners]) guard(fn);
      break;
    case "ready": defaultLayout(); break;
    case "close":
      for (const fn of [...closers]) guard(fn);
      flush();
      break;
    case "inspect":
      return stringify({
        surfaces: [...registry.values()].map((s) => ({ id: s.id, kind: s.kind, embedded: embedded.has(s.id), ...s._inspect() })),
        layout: { ...current, docks },
        commands: [...commandList.keys()],
        timers: timerCount(),
        pendingCalls: pending.size,
        closers: closers.size,
      });
    default: takers.get(kind)?.(msg);
  }
  return undefined;
}

/**
 * The console's prompt. `run` evaluates in the scope of the entry module when it loaded. The host
 * hears the answer to `ask` too, unless that is 0.
 */
function evaluate(run: ((code: string) => any) | null, code: string, ask: number): void {
  const show = (v: any) => {
    const text = format(v);
    host.console("eval", text, "");
    if (ask) host.evaluated(ask, true, text);
  };
  const fail = (e: any) => {
    reportError(e);
    if (ask) host.evaluated(ask, false, describeError(e));
  };
  try {
    const value = run ? run(code) : (0, eval)(code);
    if (value && typeof value.then === "function") value.then(show, fail);
    else show(value);
  } catch (e) {
    fail(e);
  }
}

host.setDispatch(dispatch, evaluate);
