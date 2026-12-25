// The tree on the left: cluster, namespaces and kinds, with counts and a health tone.

import { ui, bind, type Tone } from "kubiq";
import { Column, Tree } from "kubiq/a2ui";
import { NAMESPACES, type Pod } from "../sim";
import { KINDS, cluster, view, go, hooks, type Kind } from "./app";

export const nav = ui.a2ui("nav", {
  nodes: [] as unknown[],
  selected: "shop|pods",
  expanded: ["prod", "ns:shop"],
});

const problem = (p: Pod) => !cluster.healthy(p);
const worst = (pods: Pod[]): Tone | undefined =>
  pods.some((p) => p.phase === "CrashLoopBackOff" || p.phase === "Error" || p.phase === "Evicted") ? "danger" : pods.some(problem) ? "warning" : undefined;

function namespace(ns: string) {
  const of = <T extends { ns: string }>(list: T[]) => (ns === "all" ? list : list.filter((x) => x.ns === ns));
  const pods = of(cluster.pods);
  const bad = pods.filter(problem).length;
  const counts: Record<Exclude<Kind, "nodes">, number> = {
    pods: pods.length,
    deployments: of(cluster.deployments).length,
    services: of(cluster.services).length,
    configmaps: of(cluster.configMaps).length,
    events: of(cluster.events).filter((e) => e.type === "Warning").length,
  };
  return {
    id: `ns:${ns}`,
    label: ns === "all" ? "All namespaces" : ns,
    icon: ns === "all" ? "boxes" : "folder",
    tone: worst(pods),
    badge: bad ? String(bad) : undefined,
    children: KINDS.map((k) => ({
      id: `${ns}|${k.id}`,
      label: k.title,
      icon: k.icon,
      badge: k.id === "events" && !counts.events ? undefined : String(counts[k.id as keyof typeof counts]),
      tone: k.id === "events" && counts.events ? "warning" : k.id === "pods" ? worst(pods) : undefined,
    })),
  };
}

export function drawNav(): void {
  const pressure = cluster.nodes.some((n) => n.memPressure);
  const nodes = [
    {
      id: "prod",
      label: cluster.name,
      icon: "ship-wheel",
      detail: "v1.31",
      children: [
        { id: "nodes", label: "Nodes", icon: "server", badge: String(cluster.nodes.length), tone: pressure ? "warning" : undefined },
        namespace("all"),
        ...NAMESPACES.map(namespace),
      ],
    },
    { id: "staging", label: "staging-eu-2", icon: "cloud-off", tone: "muted", detail: "offline" },
  ];
  const at = view.offline ? "staging" : view.kind === "nodes" ? "nodes" : `${view.ns}|${view.kind}`;
  if (nav.model.selected !== at) nav.set("/selected", at);
  if (JSON.stringify(nodes) !== JSON.stringify(nav.model.nodes)) nav.set("/nodes", nodes);
}

nav.render(
  <Column>
    <Tree fill nodes={bind("/nodes")} selected={bind("/selected")} expanded={bind("/expanded")}
      onSelect={(e) => {
        const id: string = e.context.id;
        if (id === "staging") { view.offline = true; view.selected = null; hooks.redraw(); return; }
        if (id === "nodes") return go("all", "nodes");
        if (id === "prod") return go("all", "pods");
        const open = (node: string) => { if (!nav.model.expanded.includes(node)) nav.set("/expanded", [...nav.model.expanded, node]); };
        if (id.startsWith("ns:")) { open(id); return go(id.slice(3), "pods"); }
        const [ns, kind] = id.split("|");
        go(ns, kind as Kind);
      }} />
  </Column>,
);
