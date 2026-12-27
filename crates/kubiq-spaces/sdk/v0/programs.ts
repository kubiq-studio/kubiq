// The programs that run beside the script: `proc.spawn` and `shell.spawn`. No space can import this
// module.

import { host } from "./host";
import { call } from "./calls";
import { guard } from "./globals";

/** The programs that run, by the id of their call. */
const programs = new Map<number, Set<Function>>();

export function output(msg: { id: number; lines: any[]; dropped: number }): void {
  const set = programs.get(msg.id);
  if (set) for (const fn of [...set]) guard(fn, msg.lines, msg.dropped);
}

export function spawn(op: string, args: unknown) {
  const listeners = new Set<Function>();
  let id = -1;
  const done = call(op, args, (n) => {
    id = n;
    programs.set(n, listeners);
  }).finally(() => { programs.delete(id); });
  return {
    done,
    onLines(fn: (lines: any[], dropped: number) => void) {
      listeners.add(fn);
      return () => { listeners.delete(fn); };
    },
    kill(): void { host.kill(id); },
  };
}
