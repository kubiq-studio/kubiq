// Two A2UI surfaces that live inside nodes of the map: a cost form and a live chart.

import { ui, bind, space } from "kubiq";
import { Column, Row, Text, Select, Slider, Progress, Chart, Segmented, Badge, KeyValue, Spacer } from "kubiq/a2ui";
import { GROUPS, cost, type MetricKey } from "../sim";
import { usd, percent } from "../format";
import { estate, chosen, hooks } from "../app";

// ── cost ──────────────────────────────────────────────────────────────────────

export const costForm = ui.a2ui("cost", { scope: "all", reserved: 0, budget: Number(space.settings.budget) || 6000 });

const SCOPES = [{ label: "Whole subscription", value: "all" }, ...GROUPS.map((g) => ({ label: g.title, value: g.id }))];

export function bill() {
  const m = costForm.model;
  return cost(estate, { scope: m.scope, reserved: m.reserved, budget: m.budget });
}

costForm.render(() => {
  const c = bill();
  const over = c.used > 1;
  return (
    <Column gap={8}>
      <Select label="Scope" options={SCOPES} value={bind("/scope")} />
      <Row gap={8} align="end">
        <Column gap={0} weight={1}>
          <Text variant="caption" tone="muted" text="Forecast" />
          <Text variant="h2" tone={over ? "danger" : "default"} text={usd(c.forecast)} />
        </Column>
        <Spacer />
        <Badge text={over ? `${usd(c.forecast - c.budget)} over` : `${usd(c.budget - c.forecast)} left`} tone={over ? "danger" : "success"} />
      </Row>
      <Progress value={Math.min(1, c.used)} tone={over ? "danger" : c.used > 0.9 ? "warning" : "success"} label={`${percent(c.used * 100)} of the ${usd(c.budget)} budget`} />
      <Slider label={`Budget: ${usd(costForm.model.budget)}`} value={bind("/budget")} min={2000} max={10000} step={500} />
      <Slider label={`Reserved capacity: ${costForm.model.reserved} %`} value={bind("/reserved")} min={0} max={100} step={10} />
      <KeyValue items={[
        { key: "Spent so far", value: usd(c.monthToDate) },
        { key: "Reservation saves", value: c.saving > 0 ? usd(c.saving) : "nothing yet", tone: c.saving > 0 ? "success" : "muted" },
      ]} />
    </Column>
  );
});
costForm.onInput(() => hooks.redraw());

// ── metrics ───────────────────────────────────────────────────────────────────

export const chartForm = ui.a2ui("metrics", { metric: "load" as MetricKey });

const METRICS: Array<{ label: string; value: MetricKey }> = [
  { label: "Load", value: "load" }, { label: "CPU", value: "cpu" }, { label: "Lat", value: "latency" }, { label: "Err", value: "errors" },
];
const LABELS = Array.from({ length: 60 }, (_, i) => (i % 15 === 0 ? `-${60 - i}s` : ""));

chartForm.render(() => {
  const metric = chartForm.model.metric;
  const c = chosen();
  // One resource, or every resource of a group, or the two apps that carry the traffic.
  const list = c.kind === "resource" ? [estate.resource(c.id)!]
    : c.kind === "group" ? estate.inGroup(c.id).slice(0, 4)
    : c.kind === "flow" ? c.id.split("-").map((id) => estate.resource(id)!)
    : ["agw", "api", "sql"].map((id) => estate.resource(id)!);
  const tones = ["chart-1", "chart-2", "chart-3", "chart-4"] as const;
  const unit = metric === "load" ? (list.length === 1 ? list[0].kind.unit : "/s") : metric === "cpu" ? "%" : metric === "latency" ? "ms" : "%";
  const title = c.kind === "resource" ? list[0].name : c.kind === "group" ? estate.group(c.id)!.title : c.kind === "flow" ? "Both ends of the line" : "Main path";
  return (
    <Column gap={8}>
      <Row gap={6} align="center">
        <Text variant="strong" text={title} />
        <Spacer />
        <Text variant="caption" tone="muted" text={`last 60 s, ${estate.time()}`} />
      </Row>
      <Segmented options={METRICS} value={bind("/metric")} />
      <Chart kind={list.length === 1 ? "area" : "line"} height={150} smooth legend={list.length > 1} unit={unit} min={0}
        max={metric === "cpu" ? 100 : undefined}
        thresholds={metric === "cpu" ? [{ value: 85, tone: "warning" }] : undefined}
        labels={LABELS}
        series={list.map((r, i) => ({ name: r.name, tone: tones[i], values: r.metrics[metric] }))} />
    </Column>
  );
});
chartForm.onInput(() => chartForm.refresh());
