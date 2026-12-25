// What the three panels share: the cluster, what is chosen, and the actions.

import { ui, layout, space } from "kubiq";
import { Cluster, type Pod } from "../sim";

export type Kind = "pods" | "deployments" | "services" | "configmaps" | "events" | "nodes";
export const KINDS: Array<{ id: Kind; title: string; icon: string }> = [
  { id: "pods", title: "Pods", icon: "box" },
  { id: "deployments", title: "Deployments", icon: "layers" },
  { id: "services", title: "Services", icon: "network" },
  { id: "configmaps", title: "Config maps", icon: "file-cog" },
  { id: "events", title: "Events", icon: "bell" },
];

export const view = {
  /** A namespace, or "all". */
  ns: "shop",
  kind: "pods" as Kind,
  offline: false,
  /** The key of the chosen row of the chosen kind. */
  selected: null as string | null,
  show: "all",
  filter: "",
};

export const cluster = new Cluster(Number(space.settings.seed) || 7);

/** Set by main: draw everything again. */
export const hooks = { redraw: () => {} };

export const inNs = <T extends { ns: string }>(list: T[]) => (view.ns === "all" ? list : list.filter((x) => x.ns === view.ns));

export function go(ns: string, kind: Kind, selected: string | null = null): void {
  view.offline = false;
  view.ns = ns;
  view.kind = kind;
  view.selected = selected;
  view.filter = "";
  view.show = "all";
  hooks.redraw();
}

export function select(key: string | null): void {
  view.selected = key;
  hooks.redraw();
}

/** Keep a row chosen. When a pod leaves, the newest pod of its deployment takes its place. */
export function follow(keys: string[], app: string | null): void {
  if (view.selected && keys.includes(view.selected)) return;
  const heir = app ? cluster.pods.filter((p) => p.app === app && keys.includes(p.name)).sort((a, b) => b.born - a.born)[0] : undefined;
  view.selected = heir?.name ?? (view.kind === "pods" ? firstPod(keys) : keys[0]) ?? null;
}

/** At the start, show the pod that needs a look. */
function firstPod(keys: string[]): string | undefined {
  const bad = cluster.pods.find((p) => keys.includes(p.name) && !cluster.healthy(p));
  return bad?.name ?? keys[0];
}

export async function deletePod(pod: Pod): Promise<void> {
  const yes = await ui.confirm({
    title: "Delete this pod?",
    text: `${pod.name} stops. The deployment ${pod.app} starts a new pod in its place.`,
    ok: "Delete pod",
    danger: true,
  });
  if (!yes) return;
  cluster.deletePod(pod.name);
  ui.toast(`Deleting ${pod.name}`, "warning");
  hooks.redraw();
}

export function restartPod(name: string): void {
  cluster.restartPod(name);
  ui.toast(`Restarting ${name}`, "info");
  hooks.redraw();
}

export function scale(name: string, by: number): void {
  const dep = cluster.deployments.find((d) => d.name === name);
  if (!dep) return;
  cluster.scale(name, dep.desired + by);
  ui.toast(`${name} scaled to ${dep.desired}`, "info");
  hooks.redraw();
}

export async function restartDeployment(name: string): Promise<void> {
  const dep = cluster.deployments.find((d) => d.name === name);
  if (!dep) return;
  const yes = await ui.confirm({ title: `Restart deployment ${name}?`, text: "A rolling restart replaces each pod, one at a time.", ok: "Restart" });
  if (!yes) return;
  cluster.rollout(dep.ns, name);
  ui.toast(`Rolling restart of ${name}`, "info");
  hooks.redraw();
}

export function showLogs(pod: string): void {
  view.selected = pod;
  hooks.redraw();
  layout.focus("main");
}
