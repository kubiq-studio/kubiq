// `shell`: the lines of the shell that `space.toml` writes down.

import { call, str } from "./calls";
import { spawn } from "./programs";

export const shell = {
  run: (name: string, params: Record<string, string | number> = {}, options: any = {}): Promise<any> =>
    call("shell.run", { name: str(name, "name"), params, stdin: options.stdin, timeoutMs: options.timeoutMs }),
  spawn: (name: string, params: Record<string, string | number> = {}) =>
    spawn("shell.spawn", { name: str(name, "name"), params }),
};
