// `oidc`: a sign-in at a service, in the browser of the user. The script gets its tokens itself.

import { call, str } from "./calls";

export const oidc = {
  authorize: (name: string, options: any): Promise<any> =>
    call("oidc.authorize", {
      name: str(name, "name"),
      url: str(options?.url, "url"),
      clientId: str(options.clientId, "clientId"),
      scope: options.scope,
      params: options.params,
      reason: options.reason,
      timeoutMs: options.timeoutMs,
    }),
};
