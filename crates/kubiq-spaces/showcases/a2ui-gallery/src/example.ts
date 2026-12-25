// What an example is. Each file of `groups/` makes one group.

import type { Element } from "kubiq";

export interface Example {
  id: string;
  title: string;
  /** The components that it shows. The tree counts them, and the start checks that none is missing. */
  uses: string[];
  note: string;
  /** Of the 12 columns of the grid. */
  span?: number;
  render: () => Element;
}

export interface Group {
  id: string;
  title: string;
  icon: string;
  about: string;
  /** The first state of the data model of the surface. */
  model: Record<string, any>;
  examples: Example[];
}

/** What the page round the examples gives them. */
export interface Tools {
  /** A handler that writes the event to the list on the right. */
  log(name: string): (event: any) => void;
  /** The value of the model of this group now. */
  get(pointer: string): any;
  set(pointer: string, value: unknown): void;
}

export type MakeGroup = (tools: Tools) => Group;
