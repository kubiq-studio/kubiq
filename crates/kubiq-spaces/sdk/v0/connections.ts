// `connections`: requests with a connection that the user selected. No credential comes here.

import { call, response, str } from "./calls";

export const connections = {
  list: (): Promise<any[]> => call("connections.list", {}),
  pick: (options: { provider: string; reason?: string }): Promise<any> =>
    call("connections.pick", { provider: str(options?.provider, "provider"), reason: options.reason }),
  use: (options: { provider: string; reason?: string }): Promise<any> =>
    call("connections.use", { provider: str(options?.provider, "provider"), reason: options.reason }),
  fetch: (connection: string, path: string, init: any = {}): Promise<any> =>
    call("connections.fetch", {
      connection: str(connection, "connection"),
      path: str(path, "path"),
      method: init.method,
      headers: init.headers,
      body: init.body,
      timeoutMs: init.timeoutMs,
    }).then(response),
};
