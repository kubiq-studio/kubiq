// The standard globals a space expects and QuickJS does not bring: timers, console, URL, text
// coding, structuredClone. Each one is plain JavaScript over a few natives.

import { host } from "./host";

const g: any = globalThis;

// ── format ──────────────────────────────────────────────────────────────────

const MAX_TEXT = 16_000;

/** A readable form of any value, for the console and for the prompt's answer. */
export function format(value: unknown, depth = 4): string {
  const seen = new Set<unknown>();
  const out = show(value, depth, seen, true);
  return out.length > MAX_TEXT ? out.slice(0, MAX_TEXT) + " …" : out;
}

function show(v: any, depth: number, seen: Set<unknown>, top: boolean): string {
  switch (typeof v) {
    case "string": return top ? v : JSON.stringify(v);
    case "number": return Object.is(v, -0) ? "-0" : String(v);
    case "bigint": return `${v}n`;
    case "boolean": case "undefined": return String(v);
    case "symbol": return v.toString();
    case "function": return `[Function ${v.name || "(anonymous)"}]`;
  }
  if (v === null) return "null";
  if (seen.has(v)) return "[Circular]";
  if (v instanceof Error) return describeError(v);
  if (v instanceof Date) return isNaN(v.getTime()) ? "Invalid Date" : v.toISOString();
  if (v instanceof RegExp) return String(v);
  if (v instanceof Promise) return "Promise {}";
  if (depth <= 0) return Array.isArray(v) ? `[Array(${v.length})]` : "[Object]";
  seen.add(v);
  let text: string;
  if (Array.isArray(v) || ArrayBuffer.isView(v)) {
    const list = Array.from(v as any).slice(0, 100).map((x) => show(x, depth - 1, seen, false));
    const more = (v as any).length - list.length;
    if (more > 0) list.push(`… ${more} more`);
    text = wrap("[", list, "]");
  } else if (v instanceof Map) {
    const list = [...v].slice(0, 50).map(([k, x]) => `${show(k, depth - 1, seen, false)} => ${show(x, depth - 1, seen, false)}`);
    text = `Map(${v.size}) ` + wrap("{", list, "}");
  } else if (v instanceof Set) {
    const list = [...v].slice(0, 50).map((x) => show(x, depth - 1, seen, false));
    text = `Set(${v.size}) ` + wrap("{", list, "}");
  } else {
    const keys = Object.keys(v);
    const list = keys.slice(0, 50).map((k) => {
      const name = /^[A-Za-z_$][\w$]*$/.test(k) ? k : JSON.stringify(k);
      let x: string;
      try { x = show(v[k], depth - 1, seen, false); } catch (e) { x = "[Getter threw]"; }
      return `${name}: ${x}`;
    });
    if (keys.length > 50) list.push(`… ${keys.length - 50} more`);
    const proto = Object.getPrototypeOf(v);
    const name = proto && proto.constructor && proto.constructor.name;
    text = (name && name !== "Object" ? name + " " : "") + wrap("{", list, "}");
  }
  seen.delete(v);
  return text;
}

function wrap(open: string, list: string[], close: string): string {
  if (list.length === 0) return open + close;
  const pad = open === "[" ? "" : " ";
  const flat = open + pad + list.join(", ") + pad + close;
  if (flat.length <= 76 && !flat.includes("\n")) return flat;
  return open + "\n" + list.map((l) => "  " + l.replace(/\n/g, "\n  ")).join(",\n") + "\n" + close;
}

export function describeError(e: any): string {
  if (e instanceof Error) {
    const name = e.name || "Error";
    return e.message ? `${name}: ${e.message}` : name;
  }
  return format(e);
}

/** Put an error on the console with the stack of the place that threw it. */
export function reportError(e: any, prefix = ""): void {
  const stack = e instanceof Error && typeof e.stack === "string" ? e.stack : "";
  host.console("error", prefix + describeError(e), stack || "\n");
}

/** Run a callback of the space. One that throws is reported and does not stop the others. */
export function guard(fn: Function, ...args: any[]): any {
  try {
    const out = fn(...args);
    if (out && typeof out.then === "function") out.then(undefined, (e: any) => reportError(e));
    return out;
  } catch (e) {
    reportError(e);
  }
}

// ── console ─────────────────────────────────────────────────────────────────

function line(level: string, args: any[]): void {
  let stack = "";
  const parts = args.map((a) => {
    if (a instanceof Error && !stack) stack = String(a.stack || "\n");
    return format(a);
  });
  // Without an error argument the stack only says where the call is. `@` marks that form.
  host.console(level, parts.join(" "), stack || "@" + (new Error().stack || ""));
}

const clocks = new Map<string, number>();
const counts = new Map<string, number>();

g.console = {
  log: (...a: any[]) => line("info", a),
  info: (...a: any[]) => line("info", a),
  debug: (...a: any[]) => line("debug", a),
  warn: (...a: any[]) => line("warn", a),
  error: (...a: any[]) => line("error", a),
  trace: (...a: any[]) => host.console("debug", a.map((x) => format(x)).join(" "), new Error().stack || ""),
  dir: (v: any) => line("info", [v]),
  assert: (ok: any, ...a: any[]) => { if (!ok) line("error", ["Assertion failed:", ...a]); },
  count: (label = "default") => {
    const n = (counts.get(label) || 0) + 1;
    counts.set(label, n);
    line("info", [`${label}: ${n}`]);
  },
  time: (label = "default") => { clocks.set(label, host.now()); },
  timeLog: (label = "default", ...a: any[]) => {
    const t = clocks.get(label);
    if (t !== undefined) line("info", [`${label}: ${(host.now() - t).toFixed(2)} ms`, ...a]);
  },
  timeEnd: (label = "default") => {
    const t = clocks.get(label);
    if (t === undefined) return;
    clocks.delete(label);
    line("info", [`${label}: ${(host.now() - t).toFixed(2)} ms`]);
  },
  group: (...a: any[]) => { if (a.length) line("info", a); },
  groupEnd: () => {},
  table: (rows: any, columns?: string[]) => line("info", [table(rows, columns)]),
};

function table(rows: any, columns?: string[]): string {
  if (rows === null || typeof rows !== "object") return format(rows);
  const entries: [string, any][] = Array.isArray(rows) ? rows.map((r, i) => [String(i), r]) : Object.entries(rows);
  const cols: string[] = columns ? [...columns] : [];
  let values = false;
  for (const [, r] of entries) {
    if (r !== null && typeof r === "object") {
      if (!columns) for (const k of Object.keys(r)) if (!cols.includes(k)) cols.push(k);
    } else values = true;
  }
  const head = ["(index)", ...cols, ...(values ? ["Values"] : [])];
  const body = entries.slice(0, 200).map(([i, r]) => {
    const isRow = r !== null && typeof r === "object";
    return [i, ...cols.map((c) => (isRow && c in r ? show(r[c], 1, new Set(), false) : "")), ...(values ? [isRow ? "" : show(r, 1, new Set(), false)] : [])];
  });
  const width = head.map((h, i) => Math.max(h.length, ...body.map((b) => b[i].length)));
  const row = (cells: string[]) => "│ " + cells.map((c, i) => c.padEnd(width[i])).join(" │ ") + " │";
  const rule = (l: string, m: string, r: string) => l + width.map((w) => "─".repeat(w + 2)).join(m) + r;
  return [rule("┌", "┬", "┐"), row(head), rule("├", "┼", "┤"), ...body.map(row), rule("└", "┴", "┘")].join("\n");
}

g.reportError = (e: any) => reportError(e);

// ── deprecated names ────────────────────────────────────────────────────────

const old = new Set<string>();

/**
 * Say that the space used an old name. The code behind a name marked `@deprecated` calls it.
 * The first use in a run writes one line, with the place of the call.
 */
export function deprecated(name: string, since: string, use: string): void {
  if (old.has(name)) return;
  old.add(name);
  host.console("warn", `${name} is deprecated since API ${since}. Use ${use}.`, "@" + (new Error().stack || ""));
}

// ── timers ──────────────────────────────────────────────────────────────────

interface Timer { fn: Function; args: any[]; every?: number }
const timers = new Map<number, Timer>();
let nextTimer = 1;

function addTimer(fn: any, ms: any, args: any[], repeat: boolean): number {
  if (typeof fn !== "function") throw new TypeError("The callback of a timer must be a function.");
  const delay = Math.min(Math.max(Number(ms) || 0, repeat ? 1 : 0), 2_147_483_647);
  const id = nextTimer++;
  timers.set(id, { fn, args, every: repeat ? delay : undefined });
  host.timer(id, delay);
  return id;
}

function clearTimer(id: any): void {
  if (timers.delete(Number(id))) host.clearTimer(Number(id));
}

g.setTimeout = (fn: any, ms?: any, ...args: any[]) => addTimer(fn, ms, args, false);
g.setInterval = (fn: any, ms?: any, ...args: any[]) => addTimer(fn, ms, args, true);
g.clearTimeout = clearTimer;
g.clearInterval = clearTimer;

/** Called by the host when a timer is due. */
export function fireTimer(id: number): void {
  const t = timers.get(id);
  if (!t) return;
  if (t.every === undefined) timers.delete(id);
  else host.timer(id, t.every);
  guard(t.fn, ...t.args);
}

export function timerCount(): number {
  return timers.size;
}

if (typeof g.queueMicrotask !== "function") {
  g.queueMicrotask = (fn: () => void) => { Promise.resolve().then(fn); };
}
if (!g.performance || typeof g.performance.now !== "function") {
  g.performance = { now: () => host.now(), timeOrigin: Date.now() };
}
g.crypto = Object.assign(g.crypto || {}, { randomUUID: () => host.uuid() });

// ── structuredClone ─────────────────────────────────────────────────────────

g.structuredClone = (value: any) => clone(value, new Map());

function clone(v: any, seen: Map<any, any>): any {
  if (v === null || typeof v !== "object") {
    if (typeof v === "function" || typeof v === "symbol") throw new TypeError("This value cannot be cloned.");
    return v;
  }
  if (seen.has(v)) return seen.get(v);
  if (v instanceof Date) return new Date(v.getTime());
  if (v instanceof RegExp) return new RegExp(v.source, v.flags);
  if (v instanceof ArrayBuffer) return v.slice(0);
  if (ArrayBuffer.isView(v)) return new (v.constructor as any)(v as any);
  if (v instanceof Error) {
    const e = new (v.constructor as any)(v.message);
    e.stack = v.stack;
    return e;
  }
  if (v instanceof Map) {
    const m = new Map();
    seen.set(v, m);
    for (const [k, x] of v) m.set(clone(k, seen), clone(x, seen));
    return m;
  }
  if (v instanceof Set) {
    const s = new Set();
    seen.set(v, s);
    for (const x of v) s.add(clone(x, seen));
    return s;
  }
  if (Array.isArray(v)) {
    const a: any[] = new Array(v.length);
    seen.set(v, a);
    for (let i = 0; i < v.length; i++) if (i in v) a[i] = clone(v[i], seen);
    return a;
  }
  const o: any = {};
  seen.set(v, o);
  for (const k of Object.keys(v)) o[k] = clone(v[k], seen);
  return o;
}

// ── text coding ─────────────────────────────────────────────────────────────

class TextEncoder {
  readonly encoding = "utf-8";
  encode(text = ""): Uint8Array {
    const s = String(text);
    const out: number[] = [];
    for (let i = 0; i < s.length; i++) {
      let c = s.codePointAt(i)!;
      if (c > 0xffff) i++;
      else if (c >= 0xd800 && c <= 0xdfff) c = 0xfffd;
      if (c < 0x80) out.push(c);
      else if (c < 0x800) out.push(0xc0 | (c >> 6), 0x80 | (c & 63));
      else if (c < 0x10000) out.push(0xe0 | (c >> 12), 0x80 | ((c >> 6) & 63), 0x80 | (c & 63));
      else out.push(0xf0 | (c >> 18), 0x80 | ((c >> 12) & 63), 0x80 | ((c >> 6) & 63), 0x80 | (c & 63));
    }
    return new Uint8Array(out);
  }
}

class TextDecoder {
  readonly encoding = "utf-8";
  constructor(label = "utf-8") {
    if (!/^utf-?8$/i.test(label)) throw new RangeError("Only utf-8 is supported.");
  }
  decode(input?: ArrayBuffer | ArrayBufferView): string {
    if (input === undefined) return "";
    const b = input instanceof ArrayBuffer ? new Uint8Array(input) : new Uint8Array((input as any).buffer, (input as any).byteOffset, (input as any).byteLength);
    let out = "";
    let i = b[0] === 0xef && b[1] === 0xbb && b[2] === 0xbf ? 3 : 0;
    while (i < b.length) {
      const c = b[i++];
      let need = c < 0x80 ? 0 : c >= 0xc2 && c < 0xe0 ? 1 : c >= 0xe0 && c < 0xf0 ? 2 : c >= 0xf0 && c < 0xf5 ? 3 : -1;
      if (need < 0) { out += "\ufffd"; continue; }
      let cp = need === 0 ? c : c & (0x3f >> need);
      let ok = i + need <= b.length;
      for (let k = 0; ok && k < need; k++) {
        const n = b[i + k];
        if ((n & 0xc0) !== 0x80) ok = false;
        else cp = (cp << 6) | (n & 63);
      }
      if (!ok || (need === 2 && cp < 0x800) || (need === 3 && (cp < 0x10000 || cp > 0x10ffff)) || (cp >= 0xd800 && cp <= 0xdfff)) { out += "\ufffd"; continue; }
      i += need;
      out += String.fromCodePoint(cp);
    }
    return out;
  }
}

g.TextEncoder = TextEncoder;
g.TextDecoder = TextDecoder;

// ── URL ─────────────────────────────────────────────────────────────────────

const PORTS: Record<string, string> = { "http:": "80", "https:": "443", "ws:": "80", "wss:": "443", "ftp:": "21" };

function encode(text: string, keep: RegExp): string {
  let out = "";
  for (const ch of text) {
    if (keep.test(ch)) out += ch;
    else if (ch === "%") out += ch;
    else out += encodeURIComponent(ch);
  }
  return out;
}

class URLSearchParams {
  #list: [string, string][] = [];
  #url: URL | null = null;
  constructor(init?: any) {
    if (init === undefined || init === null) return;
    if (typeof init === "string") this.#parse(init);
    else if (init instanceof URLSearchParams) this.#list = init.#list.map(([k, v]) => [k, v]);
    else if (typeof init[Symbol.iterator] === "function") for (const [k, v] of init) this.#list.push([String(k), String(v)]);
    else for (const k of Object.keys(init)) this.#list.push([k, String(init[k])]);
  }
  #parse(text: string) {
    const dec = (s: string) => { try { return decodeURIComponent(s.replace(/\+/g, " ")); } catch { return s; } };
    this.#list = [];
    for (const part of text.replace(/^\?/, "").split("&")) {
      if (!part) continue;
      const at = part.indexOf("=");
      this.#list.push(at < 0 ? [dec(part), ""] : [dec(part.slice(0, at)), dec(part.slice(at + 1))]);
    }
  }
  static _bind(params: URLSearchParams, url: URL, text: string) { params.#url = null; params.#parse(text); params.#url = url; }
  #changed() { if (this.#url) (this.#url as any)._query(this.toString()); }
  append(k: string, v: string) { this.#list.push([String(k), String(v)]); this.#changed(); }
  delete(k: string) { this.#list = this.#list.filter(([n]) => n !== k); this.#changed(); }
  get(k: string) { const e = this.#list.find(([n]) => n === k); return e ? e[1] : null; }
  getAll(k: string) { return this.#list.filter(([n]) => n === k).map(([, v]) => v); }
  has(k: string) { return this.#list.some(([n]) => n === k); }
  set(k: string, v: string) {
    const i = this.#list.findIndex(([n]) => n === k);
    if (i < 0) this.#list.push([String(k), String(v)]);
    else { this.#list[i][1] = String(v); this.#list = this.#list.filter(([n], j) => n !== k || j === i); }
    this.#changed();
  }
  sort() { this.#list.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0)); this.#changed(); }
  forEach(fn: (v: string, k: string, p: URLSearchParams) => void) { for (const [k, v] of this.#list) fn(v, k, this); }
  keys() { return this.#list.map(([k]) => k)[Symbol.iterator](); }
  values() { return this.#list.map(([, v]) => v)[Symbol.iterator](); }
  entries() { return this.#list.map(([k, v]) => [k, v] as [string, string])[Symbol.iterator](); }
  [Symbol.iterator]() { return this.entries(); }
  get size() { return this.#list.length; }
  toString() {
    const enc = (s: string) => encodeURIComponent(s).replace(/%20/g, "+").replace(/[!'()~]/g, (c) => "%" + c.charCodeAt(0).toString(16).toUpperCase());
    return this.#list.map(([k, v]) => `${enc(k)}=${enc(v)}`).join("&");
  }
}

const URL_RE = /^([A-Za-z][A-Za-z0-9+.\-]*:)?(?:\/\/([^\/?#]*))?([^?#]*)(\?[^#]*)?(#.*)?$/s;

function dots(path: string): string {
  const out: string[] = [];
  const parts = path.split("/");
  for (let i = 0; i < parts.length; i++) {
    const p = parts[i];
    const last = i === parts.length - 1;
    if (p === "." || p === "%2e" || p === "%2E") { if (last) out.push(""); }
    else if (p === "..") { if (out.length > 1) out.pop(); if (last) out.push(""); }
    else out.push(p);
  }
  return out.join("/");
}

class URL {
  protocol = ""; username = ""; password = ""; hostname = ""; port = ""; pathname = ""; hash = "";
  #search = "";
  #params = new URLSearchParams();
  constructor(input: any, base?: any) {
    let text = String(input).trim();
    const first = URL_RE.exec(text);
    if (!first) throw new TypeError(`Invalid URL: ${text}`);
    if (!first[1]) {
      if (base === undefined) throw new TypeError(`Invalid URL: ${text}`);
      const b = base instanceof URL ? base : new URL(base);
      if (first[2] !== undefined) text = b.protocol + text;
      else if (text.startsWith("/")) text = b.origin + text;
      else if (text.startsWith("?")) text = b.origin + b.pathname + text;
      else if (text.startsWith("#") || text === "") text = b.origin + b.pathname + b.search + text;
      else text = b.origin + b.pathname.replace(/[^\/]*$/, "") + text;
    }
    const m = URL_RE.exec(text)!;
    this.protocol = m[1]!.toLowerCase();
    const special = this.protocol in PORTS || this.protocol === "file:";
    let authority = m[2];
    if (special && authority === undefined && this.protocol !== "file:") throw new TypeError(`Invalid URL: ${text}`);
    if (authority !== undefined) {
      const at = authority.lastIndexOf("@");
      if (at >= 0) {
        const cred = authority.slice(0, at);
        const colon = cred.indexOf(":");
        this.username = colon < 0 ? cred : cred.slice(0, colon);
        this.password = colon < 0 ? "" : cred.slice(colon + 1);
        authority = authority.slice(at + 1);
      }
      const hp = /^(\[[^\]]*\]|[^:]*)(?::(\d*))?$/.exec(authority);
      if (!hp) throw new TypeError(`Invalid URL: ${text}`);
      this.hostname = hp[1].toLowerCase();
      const port = hp[2] || "";
      if (port && Number(port) > 65535) throw new TypeError(`Invalid URL: ${text}`);
      this.port = port && String(Number(port)) !== PORTS[this.protocol] ? String(Number(port)) : "";
      if (special && this.protocol !== "file:" && !this.hostname) throw new TypeError(`Invalid URL: ${text}`);
    }
    let path = m[3] || "";
    if (special) path = dots(path.replace(/\\/g, "/")) || "/";
    this.pathname = encode(path, /[A-Za-z0-9\-._~!$&'()*+,;=:@\/\[\]]/);
    this._query(m[4] && m[4].length > 1 ? m[4].slice(1) : "");
    this.hash = m[5] && m[5].length > 1 ? "#" + encode(m[5].slice(1), /[A-Za-z0-9\-._~!$&'()*+,;=:@\/?\[\]#]/) : "";
  }
  /** Used by `searchParams` to write its text back. */
  _query(text: string) { this.#search = text ? "?" + encode(text, /[A-Za-z0-9\-._~!$&'()*+,;=:@\/?\[\]]/) : ""; }
  get search() { return this.#search; }
  set search(v: string) { this._query(String(v).replace(/^\?/, "")); URLSearchParams._bind(this.#params, this, this.#search); }
  get searchParams() { URLSearchParams._bind(this.#params, this, this.#search); return this.#params; }
  get host() { return this.hostname + (this.port ? ":" + this.port : ""); }
  get origin() { return this.protocol in PORTS ? `${this.protocol}//${this.host}` : "null"; }
  get href() {
    const cred = this.username ? this.username + (this.password ? ":" + this.password : "") + "@" : "";
    const auth = this.hostname || this.protocol === "file:" ? "//" + cred + this.host : "";
    return this.protocol + auth + this.pathname + this.#search + this.hash;
  }
  toString() { return this.href; }
  toJSON() { return this.href; }
  static canParse(input: any, base?: any) { try { new URL(input, base); return true; } catch { return false; } }
}

g.URL = URL;
g.URLSearchParams = URLSearchParams;
