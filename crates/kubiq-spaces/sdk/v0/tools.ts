// `tools`: the tools of Kubiq that `space.toml` names.

import { call, str } from "./calls";

export const tools = {
  list: (): Promise<any[]> => call("tools.list", {}),
  pick: (options: { kind: string; reason?: string }): Promise<any> =>
    call("tools.pick", { kind: str(options?.kind, "kind"), reason: options.reason }),
  call: (server: string, tool: string, args: object = {}, options: { project?: string } = {}): Promise<any> =>
    call("tools.call", { server: str(server, "server"), tool: str(tool, "tool"), args, project: options.project }),
};
