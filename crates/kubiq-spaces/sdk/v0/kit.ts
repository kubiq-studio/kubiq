// The `kubiq/a2ui` module since 0.3: all of 0.1 (`a2ui.ts`), and the components that draw what Kubiq is
// about: agents, tasks and work. The interface draws them.

import { element } from "./a2ui";

export * from "./a2ui";

const component = (name: string) => (props?: Record<string, any>) => element(name, props);

export const AgentCard = component("AgentCard");
export const TaskCard = component("TaskCard");
export const Steps = component("Steps");
export const Timeline = component("Timeline");
export const Diff = component("Diff");
export const Meter = component("Meter");
export const Callout = component("Callout");
