// `projects`, `tasks` and `agents`: Kubiq itself, as a space may see it. The host checks each call and
// each event. Nothing here decides anything.

import { call, str, takers } from "./calls";
import { guard, reportError } from "./globals";

/** The listeners of each list, by its name and the project that they named. */
const listeners = new Map<string, Set<Function>>();
const keyOf = (list: string, project: string | null) => `${list}\n${project ?? ""}`;

takers.set("kubiq", (msg: { list: string; asked: string | null; value: any }) => {
  const set = listeners.get(keyOf(msg.list, msg.asked));
  if (set) for (const fn of [...set]) guard(fn, msg.value);
});

function listen(list: string, name: string, fn: Function, project?: string) {
  if (name !== "change") throw new TypeError(`"${name}" is not an event of ${list}.`);
  if (typeof fn !== "function") throw new TypeError("An event needs a function.");
  const asked = project === undefined ? null : str(project, "project");
  const key = keyOf(list, asked);
  // Each listener is its own object, so the same function can listen twice.
  const mine = (value: any) => fn(value);
  let set = listeners.get(key);
  if (!set) listeners.set(key, (set = new Set()));
  set.add(mine);
  // A refusal is an error line at the call of `on`. The host then sends nothing.
  call("kubiq.watch", { list, project: asked, on: true }).catch(reportError);
  return () => {
    if (!set!.delete(mine) || set!.size || listeners.get(key) !== set) return;
    listeners.delete(key);
    call("kubiq.watch", { list, project: asked, on: false }).catch(reportError);
  };
}

const optional = (project: unknown) => (project === undefined ? undefined : str(project, "project"));

export const projects = {
  list: (): Promise<any[]> => call("kubiq.projects", {}).then((r) => r.projects),
  current: (): Promise<any> => call("kubiq.projects", {}).then((r) => r.projects.find((p: any) => p.id === r.current) ?? null),
  on: (name: string, fn: Function) => listen("projects", name, fn),
};

export const tasks = {
  list: (project?: string): Promise<any[]> => call("kubiq.tasks", { project: optional(project) }).then((r) => r.tasks),
  create: (project: string, task: { title: string }): Promise<any> =>
    call("kubiq.create", { project: str(project, "project"), title: str(task?.title, "title") }),
  move: (project: string, task: string, status: string): Promise<any> =>
    call("kubiq.move", { project: str(project, "project"), task: str(task, "task"), status: str(status, "status") }),
  setTitle: (project: string, task: string, title: string): Promise<any> =>
    call("kubiq.setTitle", { project: str(project, "project"), task: str(task, "task"), title: str(title, "title") }),
  comment: (project: string, task: string, text: string): Promise<void> =>
    call("kubiq.comment", { project: str(project, "project"), task: str(task, "task"), text: str(text, "text") }).then(() => undefined),
  on: (name: string, fn: Function, project?: string) => listen("tasks", name, fn, project),
};

export const agents = {
  list: (project?: string): Promise<any[]> => call("kubiq.agents", { project: optional(project) }).then((r) => r.agents),
  on: (name: string, fn: Function, project?: string) => listen("agents", name, fn, project),
};
