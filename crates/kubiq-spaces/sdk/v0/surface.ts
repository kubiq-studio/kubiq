// What every surface shares: the registry, the close, and the one flush at the end of a turn.

import { send, microtask } from "./host";
import { reportError } from "./globals";

export const registry = new Map<string, Base>();
/** Surfaces that another surface draws. The default layout leaves them out. */
export const embedded = new Set<string>();

export function embed(id: string): void {
  embedded.add(id);
}

export abstract class Base {
  readonly id: string;
  abstract readonly kind: string;
  closed = false;

  constructor(id: string, more: Record<string, unknown> = {}) {
    if (typeof id !== "string" || !id || id.length > 128) throw new TypeError("A surface id is a string of 1 to 128 characters.");
    if (registry.has(id)) throw new Error(`The surface "${id}" exists.`);
    this.id = id;
    registry.set(id, this);
    // The host counts surfaces here, and refuses one over the limit.
    try {
      send("open", { surface: id, kind: (this.constructor as any).KIND, ...more });
    } catch (e) {
      registry.delete(id);
      throw e;
    }
  }

  close(): void {
    if (this.closed) return;
    this._flush();
    this.closed = true;
    registry.delete(this.id);
    embedded.delete(this.id);
    this._close();
    send("close", { surface: this.id });
  }

  abstract _flush(): void;
  _close(): void {}
  abstract _inspect(): any;
}

export function isSurface(v: any): v is Base {
  return v instanceof Base;
}

export function surfaceId(v: any): string {
  if (isSurface(v)) return v.id;
  if (typeof v === "string") return v;
  throw new TypeError("A surface is a surface object or its id.");
}

const dirty = new Set<Base>();
const after: (() => void)[] = [];
let scheduled = false;

/** Mark a surface. All marks of one turn leave together, in one flush. */
export function schedule(surface?: Base, then?: () => void): void {
  if (surface) dirty.add(surface);
  if (then && !after.includes(then)) after.push(then);
  if (scheduled) return;
  scheduled = true;
  microtask(flush);
}

export function flush(): void {
  scheduled = false;
  const list = [...dirty];
  dirty.clear();
  for (const s of list) {
    try { s._flush(); } catch (e) { reportError(e); }
  }
  for (const fn of after.splice(0)) {
    try { fn(); } catch (e) { reportError(e); }
  }
}
