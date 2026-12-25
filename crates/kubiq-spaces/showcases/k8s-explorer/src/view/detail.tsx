// The right panel: overview, manifest and events of the chosen object.

import { ui, type Tone } from "kubiq";
import { Column, Row, Text, Tabs, KeyValue, Table, Code, Chart, Scroll, Button, Empty, Icon, Status, Spacer } from "kubiq/a2ui";
import { age, cpu, mem } from "../format";
import { cluster, hooks, view, deletePod, restartPod, restartDeployment, scale, showLogs } from "./app";
import { phaseTone } from "./cells";
import { podYaml, deploymentYaml, serviceYaml, configYaml, nodeYaml } from "./yaml";

export const detail = ui.a2ui("detail");

interface Doc {
  icon: string; title: string; kind: string; state: { text: string; tone: Tone; busy?: boolean };
  actions: any; facts: Array<{ key: string; value: string | number; tone?: Tone; mono?: boolean }>;
  conditions: Array<{ type: string; status: any; reason: string }>;
  yaml: string; object: string; charts?: any; note?: string;
}

const cond = (type: string, ok: boolean, reason: string, bad: Tone = "danger") => ({
  type, status: { text: ok ? "True" : "False", tone: ok ? "success" : bad }, reason: ok ? "" : reason,
});

function usage(cpuHist: number[], memHist: number[], cpuLimit: number, memLimit: number) {
  const labels = cpuHist.map((_, i) => `-${cpuHist.length - 1 - i}s`);
  return (
    <Column key="usage">
      <Text text={`CPU, limit ${cpu(cpuLimit)}`} variant="caption" tone="muted" />
      <Chart key="cpu" kind="area" height={96} labels={labels} unit="m" min={0} legend={false} series={[{ name: "CPU", tone: "chart-1", values: cpuHist }]} />
      <Text text={`Memory, limit ${mem(memLimit)}`} variant="caption" tone="muted" />
      <Chart key="mem" kind="area" height={96} labels={labels} unit="bytes" min={0} legend={false}
        series={[{ name: "Memory", tone: "chart-2", values: memHist.map((m) => m * 1048576) }]} />
    </Column>
  );
}

function doc(): Doc | null {
  const c = cluster;
  const key = view.selected;
  if (view.offline || !key) return null;
  if (view.kind === "pods") {
    const p = c.pods.find((x) => x.name === key);
    if (!p) return null;
    const scheduled = p.phase !== "Pending";
    return {
      icon: "box", title: p.name, kind: `Pod · ${p.ns}`,
      state: { text: p.phase, tone: phaseTone(p), busy: !p.ready && p.phase !== "CrashLoopBackOff" && p.phase !== "Evicted" },
      actions: (
        <Row key="pod-actions">
          <Button label="Logs" icon="scroll-text" onClick={() => showLogs(p.name)} />
          <Button label="Restart" icon="rotate-cw" onClick={() => restartPod(p.name)} />
          <Button label="Delete" icon="trash-2" variant="danger" onClick={() => deletePod(p)} />
        </Row>
      ),
      facts: [
        { key: "Node", value: scheduled ? p.node : "not scheduled" },
        { key: "Pod IP", value: scheduled ? p.ip : "none", mono: true },
        { key: "Template hash", value: p.rs, mono: true },
        { key: "Image tag", value: p.image.split(":")[1], mono: true },
        { key: "Restarts", value: p.restarts, tone: p.restarts > 3 ? "danger" : undefined },
        { key: "Age", value: age(c.now - p.born) },
        { key: "CPU", value: p.cpu ? `${cpu(p.cpu)} of ${cpu(p.cpuLimit)}` : "no data" },
        { key: "Memory", value: p.mem ? `${mem(p.mem)} of ${mem(p.memLimit)}` : "no data" },
      ],
      conditions: [
        cond("PodScheduled", scheduled, "Unschedulable", "warning"),
        cond("Initialized", scheduled, "ContainersNotInitialized", "warning"),
        cond("ContainersReady", p.ready, p.phase),
        cond("Ready", p.ready, p.phase),
      ],
      yaml: podYaml(p), object: `pod/${p.name}`,
      charts: p.ready ? usage(p.cpuHist, p.memHist, p.cpuLimit, p.memLimit) : (
        <Empty key="nodata" icon="activity" title="No usage data" text={`The container is not running (${p.phase}).`} />
      ),
    };
  }
  if (view.kind === "deployments") {
    const d = c.deployments.find((x) => x.name === key);
    if (!d) return null;
    const pods = c.podsOf(d);
    const ready = pods.filter((p) => p.ready).length;
    const updated = pods.filter((p) => p.rs === d.rs).length;
    const ok = ready >= d.desired && updated >= d.desired;
    return {
      icon: "layers", title: d.name, kind: `Deployment · ${d.ns}`,
      state: ok ? { text: "Available", tone: "success" } : { text: "Progressing", tone: "info", busy: true },
      actions: (
        <Column key="dep-actions">
          <Row align="center">
            <Text text="Replicas" variant="caption" tone="muted" />
            <Button label="−" onClick={() => scale(d.name, -1)} />
            <Text text={String(d.desired)} variant="h2" />
            <Button label="+" onClick={() => scale(d.name, 1)} />
            <Spacer />
            <Button label="Restart" icon="rotate-cw" onClick={() => restartDeployment(d.name)} />
          </Row>
        </Column>
      ),
      facts: [
        { key: "Ready", value: `${ready} of ${d.desired}`, tone: ok ? "success" : "warning" },
        { key: "Up to date", value: updated },
        { key: "Revision", value: d.revision },
        { key: "Strategy", value: "Rolling, surge 1" },
        { key: "Image tag", value: d.image.split(":")[1], mono: true },
        { key: "Age", value: age(c.now - d.born) },
      ],
      conditions: [cond("Available", ready > 0, "MinimumReplicasUnavailable"), cond("Progressing", true, ""), cond("Complete", ok, "ReplicaSetUpdating", "warning")],
      yaml: deploymentYaml(d), object: `deployment/${d.name}`,
      charts: (
        <Column key="dep-pods">
          <Text text="Pods" variant="caption" tone="muted" />
          <Table key="dep-table" rowKey="name" columns={[{ key: "name", title: "Name", kind: "mono", width: 100 }, { key: "status", title: "Status", kind: "status", width: 156 }]}
            rows={pods.map((p) => ({ name: p.name.slice(d.name.length + 1), status: { text: p.phase, tone: phaseTone(p) } }))} />
        </Column>
      ),
    };
  }
  if (view.kind === "services") {
    const s = c.services.find((x) => x.name === key);
    if (!s) return null;
    const pods = c.pods.filter((p) => p.app === s.app);
    return {
      icon: "network", title: s.name, kind: `Service · ${s.ns}`,
      state: pods.some((p) => p.ready) ? { text: "Serving", tone: "success" } : { text: "No endpoints", tone: "danger" },
      actions: null,
      facts: [
        { key: "Type", value: s.type },
        { key: "Cluster IP", value: s.clusterIp, mono: true },
        { key: "Port", value: `${s.port} → ${s.target}`, mono: true },
        { key: "Selector", value: `app=${s.app}`, mono: true },
        { key: "DNS", value: `${s.name}.${s.ns}.svc`, mono: true },
      ],
      conditions: pods.map((p) => ({ type: p.ip, status: { text: p.ready ? "Ready" : "Not ready", tone: p.ready ? "success" : "danger" }, reason: "" })),
      yaml: serviceYaml(s), object: `service/${s.name}`,
    };
  }
  if (view.kind === "configmaps") {
    const m = c.configMaps.find((x) => x.name === key);
    if (!m) return null;
    return {
      icon: "file-cog", title: m.name, kind: `ConfigMap · ${m.ns}`, state: { text: "Mounted", tone: "success" }, actions: null,
      facts: Object.entries(m.data).map(([k, v]) => ({ key: k, value: v.replace(/\n/g, " "), mono: true })),
      conditions: [], yaml: configYaml(m), object: `configmap/${m.name}`,
    };
  }
  if (view.kind === "nodes") {
    const n = c.nodes.find((x) => x.name === key);
    if (!n) return null;
    return {
      icon: "server", title: n.name, kind: `Node · ${n.role}`,
      state: n.memPressure ? { text: "MemoryPressure", tone: "warning", busy: true } : { text: "Ready", tone: "success" },
      actions: (
        <Row key="node-actions">
          <Button label={n.cordoned ? "Uncordon" : "Cordon"} icon={n.cordoned ? "circle-play" : "ban"}
            onClick={() => { c.setCordon(n.name, !n.cordoned); ui.toast(`${n.name} ${n.cordoned ? "cordoned" : "uncordoned"}`, "info"); hooks.redraw(); }} />
        </Row>
      ),
      facts: [
        { key: "CPU", value: `${(n.cpu / 1000).toFixed(1)} of ${n.cpuCap / 1000} cores` },
        { key: "Memory", value: `${(n.mem / 1024).toFixed(1)} of ${n.memCap / 1024} GiB`, tone: n.memPressure ? "warning" : undefined },
        { key: "Pods", value: `${c.pods.filter((p) => p.node === n.name).length} of 110` },
        { key: "Kubelet", value: n.version, mono: true },
        { key: "Age", value: age(c.now - n.born) },
      ],
      conditions: [
        cond("Ready", true, ""),
        { type: "MemoryPressure", status: { text: n.memPressure ? "True" : "False", tone: n.memPressure ? "warning" : "success" }, reason: n.memPressure ? "Memory is low" : "" },
        { type: "DiskPressure", status: { text: "False", tone: "success" }, reason: "" },
        { type: "PIDPressure", status: { text: "False", tone: "success" }, reason: "" },
      ],
      yaml: nodeYaml(n, c), object: `node/${n.name}`,
    };
  }
  const e = c.events.find((x) => String(x.id) === key);
  if (!e) return null;
  return {
    icon: "bell", title: e.reason, kind: `Event · ${e.ns}`, state: { text: e.type, tone: e.type === "Warning" ? "warning" : "muted" }, actions: null,
    facts: [{ key: "Object", value: e.object, mono: true }, { key: "Count", value: e.count }, { key: "Last seen", value: c.time(e.at) }],
    note: e.message,
    conditions: [], yaml: `reason: ${e.reason}\nmessage: ${e.message}`, object: e.object,
  };
}

detail.render(() => {
  const d = doc();
  if (!d) {
    return (
      <Column justify="center">
        <Empty icon="mouse-pointer-click" title="Nothing selected" text="Select a row to see its details, manifest and events." />
      </Column>
    );
  }
  const events = cluster.events.filter((e) => e.object === d.object).sort((a, b) => b.at - a.at);
  return (
    <Column>
      <Column key="head">
        <Row align="center">
          <Icon name={d.icon} tone="accent" />
          <Column weight={1}>
            <Text text={d.title} variant="strong" />
          </Column>
        </Row>
        <Row align="center">
          <Status text={d.state.text} tone={d.state.tone} busy={d.state.busy} />
          <Spacer />
          <Text text={d.kind} variant="caption" tone="muted" />
        </Row>
        {d.actions}
      </Column>
      <Tabs key="tabs" tabs={[
        {
          title: "Overview",
          child: (
            <Scroll key="overview">
              <Column>
                {d.note ? <Text text={d.note} /> : null}
                <KeyValue items={d.facts} />
                {d.conditions.length ? <Text text={d.icon === "network" ? "Endpoints" : "Conditions"} variant="h3" /> : null}
                {d.conditions.length ? (
                  <Table key="conditions" rowKey="type" rows={d.conditions}
                    columns={[{ key: "type", title: d.icon === "network" ? "Address" : "Type" }, { key: "status", title: "Status", kind: "status", width: 96 }]} />
                ) : null}
                {d.charts ?? null}
              </Column>
            </Scroll>
          ),
        },
        { title: "YAML", child: <Code key={`yaml-${d.object}`} fill language="yaml" text={d.yaml} /> },
        {
          title: events.length ? `Events (${events.length})` : "Events",
          child: events.length ? (
            <Scroll key="events">
              <Column>
                {events.map((e) => (
                  <Column key={e.id}>
                    <Row align="center">
                      <Status text={e.reason} tone={e.type === "Warning" ? "warning" : "muted"} />
                      <Spacer />
                      <Text text={`${e.count > 1 ? `×${e.count} · ` : ""}${cluster.time(e.at)}`} variant="caption" tone="muted" />
                    </Row>
                    <Text text={e.message} variant="caption" />
                  </Column>
                ))}
              </Column>
            </Scroll>
          ) : <Empty key="no-events" icon="bell-off" title="No events" text="Nothing happened to this object recently." />,
        },
      ]} />
    </Column>
  );
});
