// The calls of the powers, and their answers. No space can import this module.

import { host, parse, stringify } from "./host";

export class PermissionError extends Error {
  readonly permission: string;
  readonly code: string;
  constructor(message: string, permission: string, code = "not-granted") {
    super(message);
    this.name = "PermissionError";
    this.permission = permission;
    this.code = code;
  }
}

export const pending = new Map<number, { resolve: (v: any) => void; reject: (e: any) => void; stack: string }>();

/** What takes a message of the host that `index.ts` does not know, by its kind. */
export const takers = new Map<string, (msg: any) => void>();

export function call(op: string, args: unknown, started?: (id: number) => void): Promise<any> {
  // The stack of the call site. The answer comes in another turn, where it would be lost.
  const stack = new Error().stack || "";
  return new Promise((resolve, reject) => {
    const id = host.call(op, stringify(args) ?? "null");
    pending.set(id, { resolve, reject, stack });
    if (started) started(id);
  });
}

export function answer(msg: { id: number; ok: boolean; value?: any; error?: any }): void {
  const p = pending.get(msg.id);
  if (!p) return;
  pending.delete(msg.id);
  if (msg.ok) return p.resolve(msg.value);
  const e = msg.error || {};
  const code = e.code || "failed";
  const error = e.name === "PermissionError"
    ? new PermissionError(e.message, e.permission || "", code)
    : Object.assign(new Error(e.message || "The call failed."), { code });
  error.stack = p.stack.split("\n").filter((l) => !l.includes("kubiq:internal/")).join("\n");
  p.reject(error);
}

/** An answer of `http.fetch` and of `connections.fetch`. */
export const response = (r: any) => ({
  status: r.status,
  ok: r.status >= 200 && r.status < 300,
  url: r.url,
  headers: r.headers,
  text: () => r.body,
  json: () => parse(r.body),
});

export const str = (v: unknown, what: string): string => {
  if (typeof v !== "string") throw new TypeError(`${what} must be a string.`);
  return v;
};
