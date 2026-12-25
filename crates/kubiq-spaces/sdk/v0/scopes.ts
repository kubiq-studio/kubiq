// `scopes`: which parts of the API this space has now. The host answers, and it checks each call again.

import { call, str } from "./calls";

const all = (): Promise<Array<{ id: string; state: string }>> => call("scopes.list", {}).then((r) => r.scopes);

export const scopes = {
  list: all,
  state: (id: string): Promise<string> => {
    const wanted = str(id, "id");
    return all().then((list) => list.find((s) => s.id === wanted)?.state ?? "off");
  },
  has: (id: string): Promise<boolean> => scopes.state(id).then((state) => state === "granted"),
};
