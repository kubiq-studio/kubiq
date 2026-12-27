// `secrets`: values that Kubiq keeps. `use` gives a mark, and the host puts the value in its place.

import { call, str } from "./calls";

const name = (v: unknown): string => str(v, "name");

export const secrets = {
  ask: (secret: string, options: { reason?: string } = {}): Promise<boolean> =>
    call("secrets.ask", { name: name(secret), reason: options.reason }),
  set: (secret: string, value: string): Promise<void> =>
    call("secrets.set", { name: name(secret), value: str(value, "value") }).then(() => undefined),
  has: (secret: string): Promise<boolean> => call("secrets.has", { name: name(secret) }),
  delete: (secret: string): Promise<void> => call("secrets.delete", { name: name(secret) }).then(() => undefined),
  use: (secret: string): string => `{{secret:${name(secret)}}}`,
};
