// The native functions. This module takes them off the global object before any space code runs.
// Nothing here is a power by itself: every native checks its own arguments and grants in Rust, so
// a leaked reference could not do more than the public API does.

const g: any = globalThis;

export interface Host {
  send(kind: string, json: string): string;
  console(level: string, text: string, stack: string): void;
  call(op: string, json: string): number;
  kill(id: number): void;
  timer(id: number, ms: number): void;
  clearTimer(id: number): void;
  stateGet(key: string): string | undefined;
  stateSet(key: string, json: string): string;
  stateDelete(key: string): void;
  stateKeys(): string;
  stateClear(): void;
  nshOpen(surface: string, file: string, data: string, look: string): string;
  htmlOpen(surface: string, page: string, data: string): string;
  htmlEmit(surface: string, name: string, data: string): void;
  htmlAnswer(surface: string, call: number, ok: boolean, json: string): void;
  now(): number;
  uuid(): string;
  toBase64(bytes: Uint8Array): string | null | undefined;
  fromBase64(text: string): Uint8Array;
  info(): string;
  evaluated(ask: number, ok: boolean, text: string): void;
  setDispatch(dispatch: Function, evaluate: Function): void;
}

export const host: Host = g.__host;
delete g.__host;

// Taken before space code can replace them. The SDK works on these, so a space that breaks its
// own globals breaks only itself.
export const stringify = JSON.stringify;
export const parse = JSON.parse;
export const microtask: (fn: () => void) => void = g.queueMicrotask.bind(g);

/** Send one message to the interface. The host answers with a reason when it refuses one. */
export function send(kind: string, value: unknown): void {
  const refused = host.send(kind, stringify(value) ?? "null");
  if (refused) throw new Error(refused);
}
