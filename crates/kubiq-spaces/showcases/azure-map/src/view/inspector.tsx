// The inspector: what is known about the chosen resource, group or line. With no choice, the
// subscription.

import { ui, type Tone } from "kubiq";
import { Column, Row, Text, Icon, Status, Stat, KeyValue, Button, Divider, Chart, Table, Log, Badge, Spacer, Empty } from "kubiq/a2ui";
import { GROUPS, SUBSCRIPTION, type Resource } from "../sim";
import { usd, count, ms, percent } from "../format";
import { estate, chosen, hooks } from "../app";
import { bill } from "./boxes";

export const inspector = ui.a2ui("inspector");

const TONE: Record<string, Tone> = { success: "success", warning: "warning", danger: "danger", muted: "muted" };
const section = (text: string) => <Text variant="caption" tone="muted" text={text.toUpperCase()} />;

function head(icon: string, title: string, subtitle: string, tone: Tone = "accent") {
  return (
    <Row gap={10} align="center">
      <Icon name={icon} tone={tone} size={22} />
      <Column gap={0} weight={1}>
        <Text variant="h3" text={title} />
        <Text variant="caption" tone="muted" text={subtitle} />
      </Column>
    </Row>
  );
}

function stats(r: Resource) {
  const cpu = estate.last(r, "cpu"), errors = estate.last(r, "errors");
  return (
    <Row gap={8}>
      <Stat weight={1} label="Load" value={count(estate.last(r, "load"))} unit={r.kind.unit} spark={r.metrics.load} tone="info" />
      <Stat weight={1} label={r.id === "sql" ? "DTU" : "CPU"} value={percent(cpu)} spark={r.metrics.cpu} tone={cpu > 85 ? "warning" : "default"} />
    </Row>
  );
}

function links(r: Resource) {
  const rows = estate.flows.filter((f) => f.from === r.id || f.to === r.id).map((f) => {
    const out = f.from === r.id;
    const other = estate.resource(out ? f.to : f.from)!;
    return { id: other.id, name: `${out ? "to" : "from"} ${other.name}`, rate: f.quiet ? (f.label ?? "") : `${count(f.rps)}/s` };
  });
  return (
    <Table rowKey="id" rows={rows} empty="No connection" onRow={(e) => hooks.select(e.context.row.id, "panel")}
      columns={[{ key: "name", title: "Resource" }, { key: "rate", title: "Traffic", kind: "mono", width: 88 }]} />
  );
}

async function stop(r: Resource): Promise<void> {
  if (r.state !== "Stopped") {
    const ok = await ui.confirm({ title: `Stop ${r.name}?`, text: "Traffic to it is cut until you start it again.", ok: "Stop", danger: true });
    if (!ok) return;
  }
  estate.toggle(r.id);
  ui.toast(r.state === "Stopped" ? `${r.name} is stopped` : `${r.name} is started`, r.state === "Stopped" ? "warning" : "success");
  hooks.redraw();
}

function resource(r: Resource) {
  const group = estate.group(r.group)!;
  const alert = estate.alerts().find((a) => a.resource === r.id);
  return (
    <Column gap={12}>
      {head(r.kind.icon, r.name, r.kind.title, TONE[estate.health(r)] === "success" ? "accent" : TONE[estate.health(r)])}
      <Row gap={8} align="center">
        <Status text={r.state} tone={TONE[estate.health(r)]} busy={r.state === "Restarting"} />
        <Spacer />
        {alert ? <Badge text={alert.title} tone={alert.severity} icon="triangle-alert" /> : <Badge text="No alert" tone="muted" />}
      </Row>
      {stats(r)}
      <Row gap={8}>
        <Button label="Restart" icon="rotate-cw" variant={r.state === "Running" || r.state === "Degraded" || r.state === "Failed" ? "primary" : "default"} disabled={r.state === "Stopped" || r.state === "Restarting"}
          onClick={() => { estate.restart(r.id); ui.toast(`${r.name} restarts`, "info"); hooks.redraw(); }} />
        <Button label={r.state === "Stopped" ? "Start" : "Stop"} icon={r.state === "Stopped" ? "play" : "square"} variant={r.state === "Stopped" ? "default" : "danger"} onClick={() => void stop(r)} />
      </Row>
      <Divider />
      {section("Properties")}
      <KeyValue items={[
        { key: "Latency", value: ms(estate.last(r, "latency")) },
        { key: "Errors", value: percent(estate.last(r, "errors")), tone: estate.last(r, "errors") > 5 ? "danger" : undefined },
        { key: "Group", value: group.title, mono: true },
        { key: "Region", value: r.region },
        { key: "SKU", value: r.sku },
        { key: "Cost", value: `${usd(r.costDay)} a day` },
        { key: "Tags", value: `owner=${r.tags.owner}`, mono: true },
      ]} />
      {section("Connections")}
      {links(r)}
    </Column>
  );
}

function group(id: string) {
  const g = estate.group(id)!;
  const list = estate.inGroup(id);
  const bad = list.filter((r) => estate.health(r) !== "success").length;
  return (
    <Column gap={12}>
      {head(g.icon, g.title, `${g.purpose} resource group`, g.tone)}
      <Row gap={8}>
        <Stat weight={1} label="Resources" value={list.length} caption={bad ? `${bad} need attention` : "all healthy"} tone={bad ? "warning" : "success"} />
        <Stat weight={1} label="Cost a day" value={usd(list.reduce((s, r) => s + r.costDay, 0))} />
      </Row>
      {section("Resources")}
      <Table rowKey="id" onRow={(e) => hooks.select(e.context.row.id, "panel")}
        rows={list.map((r) => ({ id: r.id, name: r.name, state: r.state }))}
        columns={[{ key: "name", title: "Name" }, { key: "state", title: "State", kind: "status", width: 92, tones: { Running: "success", Degraded: "warning", Failed: "danger", Restarting: "warning", Stopped: "muted" } }]} />
      {section("Load of the group")}
      <Chart kind="stacked" height={130} unit="/s" series={list.slice(0, 4).map((r, i) => ({ name: r.name, tone: (["chart-1", "chart-2", "chart-3", "chart-4"] as const)[i], values: r.metrics.load.slice(-30) }))} legend />
    </Column>
  );
}

function flow(id: string) {
  const f = estate.flows.find((x) => x.id === id)!;
  const from = estate.resource(f.from)!, to = estate.resource(f.to)!;
  return (
    <Column gap={12}>
      {head("arrow-right-left", `${from.name} to ${to.name}`, f.quiet ? `Control traffic: ${f.label}` : "Request traffic")}
      <Row gap={8}>
        <Stat weight={1} label="Now" value={count(f.rps)} unit="/s" tone="info" />
        <Stat weight={1} label="Share of the source" value={percent(f.share * 100)} />
      </Row>
      {section("Both ends")}
      <Table rowKey="id" onRow={(e) => hooks.select(e.context.row.id, "panel")}
        rows={[from, to].map((r, i) => ({ id: r.id, name: `${i ? "to" : "from"} ${r.name}`, state: r.state }))}
        columns={[{ key: "name", title: "Resource" }, { key: "state", title: "State", kind: "status", width: 92, tones: { Running: "success", Degraded: "warning", Failed: "danger", Restarting: "warning", Stopped: "muted" } }]} />
    </Column>
  );
}

function subscription() {
  const alerts = estate.alerts();
  const healthy = estate.resources.filter((r) => estate.health(r) === "success").length;
  const c = bill();
  return (
    <Column gap={12}>
      {head("cloud", SUBSCRIPTION.name, SUBSCRIPTION.guid)}
      <Row gap={8}>
        <Stat weight={1} label="Traffic" value={count(estate.traffic())} unit="req/s" spark={estate.resource("fd")!.metrics.load} tone="info" />
        <Stat weight={1} label="Healthy" value={`${healthy} of ${estate.resources.length}`} tone={healthy === estate.resources.length ? "success" : "warning"} caption={alerts.length ? `${alerts.length} open ${alerts.length === 1 ? "alert" : "alerts"}` : "no open alert"} />
      </Row>
      {section("Alerts")}
      {alerts.length ? (
        <Table rowKey="resource" onRow={(e) => hooks.select(e.context.row.resource, "panel")}
          rows={alerts.map((a) => ({ resource: a.resource, name: estate.resource(a.resource)!.name, title: a.title }))}
          columns={[{ key: "name", title: "Resource" }, { key: "title", title: "Alert", kind: "badge", width: 124, tones: { "Executions fail": "danger", "DTU over 90 %": "warning", "Slow responses": "warning" } }]} />
      ) : <Empty icon="shield-check" title="No open alert" text="Every resource is in its objective." />}
      {section("Cost each day, by group")}
      <Chart kind="donut" height={120} unit="$" legend series={c.byGroup.map((g, i) => ({ name: g.title, tone: (["chart-1", "chart-2", "chart-3", "chart-4"] as const)[i], values: [Math.round(g.day * 10) / 10] }))} />
      {section("Activity")}
      <Log lines={estate.log.slice(-12).map((l) => ({ time: l.time.slice(0, 5), level: l.level, text: `${l.source}: ${l.text}` }))} height={150} follow />
    </Column>
  );
}

inspector.render(() => {
  const c = chosen();
  if (c.kind === "resource") return resource(estate.resource(c.id)!);
  if (c.kind === "group") return group(c.id);
  if (c.kind === "flow") return flow(c.id);
  void GROUPS;
  return subscription();
});
