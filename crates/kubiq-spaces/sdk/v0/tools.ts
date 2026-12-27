// `tools`: the tools of Kubiq that `space.toml` names.

import { call, str } from "./calls";

export const tools = {
  list: (): Promise<any[]> => call("tools.list", {}),
  call: (server: string, tool: string, args: object = {}, options: { project?: string } = {}): Promise<any> =>
    call("tools.call", { server: str(server, "server"), tool: str(tool, "tool"), args, project: options.project }),
};
