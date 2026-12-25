// The centre: a table of the chosen kind, its filters, and under a pod table the live log.

import { ui, bind, type Tone } from "kubiq";
import { Column, Row, Text, Table, Toolbar, Spacer, Select, TextField, Segmented, Split, Log, Badge, Empty, Status, Button, Icon } from "kubiq/a2ui";
import { NAMESPACES, type Pod } from "../sim";
import { age, percent, since } from "../format";
import { cluster, view, inNs, select, follow, deletePod, restartPod, restartDeployment, scale, showLogs, go, hooks, KINDS } from "./app";
import { phaseCell, phaseTone } from "./cells";

export const list = ui.a2ui("main", {
  rows: [] as any[],
  log: [] as any[],
  selected: null as string | null,
  sort: { key: "name", desc: false } as { key: string; desc?: boolean } | null,
  filter: "",
  show: "all",
  ns: "shop",
});

const col = (key: string, title: string, extra: object = {}) => ({ key, title, ...extra });

function columns() {
  const nsCol = view.ns === "all" ? [col("ns", "Namespace", { width: 104 })] : [];
  switch (view.kind) {
    case "pods":
      return [
        col("name", "Name", { kind: "mono", cut: "middle" }), ...nsCol,
        col("status", "Status", { kind: "status", width: 150 }),
        col("restarts", "Restarts", { kind: "number", align: "end", width: 84 }),
        col("cpu", "CPU", { kind: "spark", width: 52 }),
        col("memory", "Memory", { kind: "progress", width: 74 }),
        col("age", "Age", { kind: "mono", align: "end", width: 74 }),
      ];
    case "deployments":
      return [
        col("name", "Name", { kind: "mono" }), ...nsCol,
        col("status", "Status", { kind: "status", width: 132 }),
        col("ready", "Ready", { align: "center", width: 56 }),
        col("image", "Image tag", { kind: "mono", width: 80 }),
        col("rev", "Revision", { kind: "number", align: "end", width: 80 }),
        col("age", "Age", { kind: "mono", align: "end", width: 68 }),
      ];
    case "services":
      return [
        col("name", "Name", { kind: "mono" }), ...nsCol,
        col("type", "Type", { kind: "badge", width: 112, tones: { LoadBalancer: "accent", NodePort: "info" } }),
        col("ip", "Cluster IP", { kind: "mono", width: 112 }),
        col("ports", "Ports", { kind: "mono", width: 96 }),
        col("endpoints", "Endpoints", { kind: "status", width: 96 }),
        col("age", "Age", { kind: "mono", align: "end", width: 68 }),
      ];
    case "configmaps":
      return [
        col("name", "Name", { kind: "mono" }), ...nsCol,
        col("keys", "Keys", { kind: "number", align: "end", width: 64 }),
        col("size", "Size", { kind: "mono", align: "end", width: 80 }),
        col("age", "Age", { kind: "mono", align: "end", width: 68 }),
      ];
    case "events":
      return [
        col("type", "Type", { kind: "badge", width: 92, tones: { Warning: "warning", Normal: "muted" } }),
        col("reason", "Reason", { width: 150 }),
        col("object", "Object", { kind: "mono", width: 200 }),
        col("message", "Message"),
        col("count", "Count", { kind: "number", align: "end", width: 60 }),
        col("seen", "Last seen", { kind: "mono", align: "end", width: 80 }),
      ];
    case "nodes":
      return [
        col("name", "Name", { kind: "mono" }),
        col("status", "Status", { kind: "status", width: 140 }),
        col("pods", "Pods", { kind: "number", align: "end", width: 52 }),
        col("cpu", "CPU", { kind: "progress", width: 98 }),
        col("memory", "Memory", { kind: "progress", width: 98 }),
        col("age", "Age", { kind: "mono", align: "end", width: 68 }),
      ];
  }
}

function podRow(p: Pod) {
  return {
    key: p.name, name: p.name, ns: p.ns, app: p.app,
    status: phaseCell(p),
    restarts: p.restarts,
    cpu: p.cpu ? p.cpuHist.slice(-16) : [],
    memory: p.mem ? { value: Math.round((p.mem / p.memLimit) * 100) / 100, tone: p.mem / p.memLimit > 0.85 ? "warning" : undefined } : null,
    age: age(cluster.now - p.born),
  };
}

function allRows(): any[] {
  const c = cluster;
  switch (view.kind) {
    case "pods":
      return inNs(c.pods).map(podRow);
    case "deployments":
      return inNs(c.deployments).map((d) => {
        const pods = c.podsOf(d);
        const ready = pods.filter((p) => p.ready && p.rs === d.rs).length;
        const rolling = pods.some((p) => p.rs !== d.rs) || ready < d.desired;
        const failing = pods.some((p) => p.phase === "CrashLoopBackOff" || p.phase === "Error");
        return {
          key: d.name, name: d.name, ns: d.ns,
          status: failing ? { text: "Degraded", tone: "danger" } : rolling ? { text: "Progressing", tone: "info", busy: true } : { text: "Available", tone: "success" },
          ready: `${pods.filter((p) => p.ready).length}/${d.desired}`,
          image: d.image.split(":")[1], rev: d.revision, age: age(c.now - d.born),
        };
      });
    case "services":
      return inNs(c.services).map((s) => {
        const pods = c.pods.filter((p) => p.app === s.app && p.ready);
        return {
          key: s.name, name: s.name, ns: s.ns, type: s.type, ip: s.clusterIp, ports: `${s.port} → ${s.target}`,
          endpoints: { text: `${pods.length} ready`, tone: pods.length ? "success" : "danger" }, age: age(c.now - s.born),
        };
      });
    case "configmaps":
      return inNs(c.configMaps).map((m) => ({
        key: m.name, name: m.name, ns: m.ns, keys: Object.keys(m.data).length,
        size: `${Object.entries(m.data).reduce((a, [k, v]) => a + k.length + v.length, 0)} B`, age: age(c.now - m.born),
      }));
    case "events":
      return [...(view.ns === "all" ? c.events : c.events.filter((e) => e.ns === view.ns))]
        .sort((a, b) => b.at - a.at || b.id - a.id)
        .map((e) => ({ key: String(e.id), name: e.reason, type: e.type, reason: e.reason, object: e.object, message: e.message, count: e.count, seen: since(c.now - e.at) }));
    case "nodes":
      return c.nodes.map((n) => ({
        key: n.name, name: n.name,
        status: n.memPressure ? { text: "MemoryPressure", tone: "warning", busy: true } : n.cordoned ? { text: "Cordoned", tone: "muted" } : { text: "Ready", tone: "success" },
        role: n.role,
        pods: c.pods.filter((p) => p.node === n.name).length,
        cpu: { value: percent(n.cpu, n.cpuCap) / 100 },
        memory: { value: percent(n.mem, n.memCap) / 100, tone: n.mem / n.memCap > 0.85 ? "danger" : undefined },
        age: age(c.now - n.born),
      }));
  }
}

const ACTIONS: Record<string, Array<{ icon: string; label: string; name: string; tone?: Tone }>> = {
  pods: [
    { icon: "scroll-text", label: "Logs", name: "logs" },
    { icon: "rotate-cw", label: "Restart", name: "restart" },
    { icon: "trash-2", label: "Delete", name: "delete", tone: "danger" },
  ],
  deployments: [
    { icon: "minus", label: "Scale down", name: "down" },
    { icon: "plus", label: "Scale up", name: "up" },
    { icon: "rotate-cw", label: "Rolling restart", name: "rollout" },
  ],
};

function onAction(action: string, key: string): void {
  if (action === "logs") showLogs(key);
  else if (action === "restart") restartPod(key);
  else if (action === "delete") { const p = cluster.pods.find((x) => x.name === key); if (p) deletePod(p); }
  else if (action === "up") scale(key, 1);
  else if (action === "down") scale(key, -1);
  else if (action === "rollout") restartDeployment(key);
}

/** Rows and the log go through the model, so a tick sends only what moved. */
export function drawList(): void {
  let rows: any[] = view.offline ? [] : allRows();
  if (view.show === "problems") {
    rows = rows.filter((r) => (r.status && r.status.tone !== "success" && r.status.tone !== "muted") || r.restarts > 3 || r.type === "Warning" || r.endpoints?.tone === "danger");
  }
  const q = view.filter.trim().toLowerCase();
  if (q) rows = rows.filter((r) => `${r.name} ${r.ns ?? ""} ${r.object ?? ""} ${r.message ?? ""}`.toLowerCase().includes(q));
  const app = view.kind === "pods" ? (list.model.rows.find((r) => r.key === view.selected)?.app ?? null) : null;
  if (!view.offline) follow(rows.map((r) => r.key), app);
  const log = view.kind === "pods" && view.selected ? cluster.log(view.selected).slice(-60) : [];
  put("/rows", rows);
  put("/log", log);
  put("/selected", view.selected);
  put("/filter", view.filter);
  put("/show", view.show);
  put("/ns", view.ns);
  total = view.offline ? 0 : allRows().length;
  list.refresh();
}

const sent = new Map<string, string>();
function put(pointer: string, value: unknown): void {
  const text = JSON.stringify(value) ?? "";
  if (sent.get(pointer) === text && JSON.stringify(list.get(pointer)) === text) return;
  sent.set(pointer, text);
  list.set(pointer, value);
}

let total = 0;

list.render(() => {
  if (view.offline) {
    return (
      <Column justify="center" align="center">
        <Empty icon="cloud-off" title="staging-eu-2 is offline" text="The API server did not answer. Check the VPN or the kubeconfig context.">
          <Button label="Back to prod-eu-1" icon="arrow-left" onClick={() => go("shop", "pods")} />
        </Empty>
      </Column>
    );
  }
  const title = view.kind === "nodes" ? "Nodes" : KINDS.find((k) => k.id === view.kind)!.title;
  const shown = list.model.rows.length;
  const toolbar = (
    <Toolbar>
      <Text text={title} variant="h3" />
      <Badge text={shown === total ? String(total) : `${shown} of ${total}`} tone="muted" />
      <Column key="search" weight={1}>
        <TextField placeholder="Filter by name" value={bind("/filter")} />
      </Column>
      {view.kind === "nodes" ? null : (
        <Select key="ns" width={136} value={bind("/ns")}
          options={[{ label: "All namespaces", value: "all" }, ...NAMESPACES.map((n) => ({ label: n, value: n }))]}
          onChange={(e) => go(e.context.value, view.kind)} />
      )}
      <Segmented key="show" options={[{ label: "All", value: "all" }, { label: "Problems", value: "problems" }]} value={bind("/show")}
        onChange={(e) => { view.show = e.context.value; hooks.redraw(); }} />
    </Toolbar>
  );
  const empty = view.filter ? `No ${title.toLowerCase()} match “${view.filter}”` : view.show === "problems" ? "No problems here" : `No ${title.toLowerCase()} in this namespace`;
  const table = (
    <Table key={`table-${view.kind}`} fill rowKey="key" columns={columns()} rows={bind("/rows")} selected={bind("/selected")} sort={bind("/sort")}
      actions={ACTIONS[view.kind]} empty={empty}
      onRow={(e) => select(e.context.key)}
      onAction={(e) => onAction(e.context.action, e.context.key)} />
  );
  if (view.kind !== "pods") {
    return <Column>{toolbar}{table}</Column>;
  }
  const pod = cluster.pods.find((p) => p.name === view.selected);
  return (
    <Column>
      {toolbar}
      <Split axis="vertical" ratio={0.64}>
        {table}
        <Column key="logs">
          <Toolbar>
            <Icon name="scroll-text" tone="muted" />
            <Text text="Logs" variant="strong" />
            <Text text={pod ? pod.name : "no pod selected"} variant="caption" tone="muted" />
            <Spacer />
            {pod ? <Status text={pod.ready ? "following" : pod.phase} tone={pod.ready ? "success" : phaseTone(pod)} busy={pod.ready} /> : null}
          </Toolbar>
          <Log fill follow lines={bind("/log")} />
        </Column>
      </Split>
    </Column>
  );
});

list.onInput((pointer, value) => {
  if (pointer === "/filter") { view.filter = String(value ?? ""); hooks.redraw(); }
});
