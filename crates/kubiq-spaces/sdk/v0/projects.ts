// `projects` since 0.5: one more project, which the user selects.

import { call } from "./calls";
import { projects as seen } from "./work";

export const projects = {
  ...seen,
  pick: (options: { reason?: string } = {}): Promise<any> => call("projects.pick", { reason: options.reason }),
};
