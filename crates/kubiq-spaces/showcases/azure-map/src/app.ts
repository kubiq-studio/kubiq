// What the views share: the estate, the selection and the hooks between them.

import { space } from "kubiq";
import { Estate } from "./sim";

export const estate = new Estate(Number(space.settings.seed) || 11);

export const view = {
  /** A resource id, a group id, a flow id, `sub`, or null. */
  selected: null as string | null,
  paused: false,
  /** The tree shows only what has a problem. */
  issues: false,
};

/** Set by `main.tsx`. `redraw` draws every view. `select` moves the selection in every view. */
export const hooks = {
  redraw: () => {},
  select: (_id: string | null, _from: "tree" | "board" | "page" | "panel") => {},
};

export type Chosen =
  | { kind: "resource"; id: string }
  | { kind: "group"; id: string }
  | { kind: "flow"; id: string }
  | { kind: "sub" };

export function chosen(): Chosen {
  const id = view.selected;
  if (id && estate.resource(id)) return { kind: "resource", id };
  if (id && estate.group(id)) return { kind: "group", id };
  if (id && estate.flows.some((f) => f.id === id)) return { kind: "flow", id };
  return { kind: "sub" };
}
