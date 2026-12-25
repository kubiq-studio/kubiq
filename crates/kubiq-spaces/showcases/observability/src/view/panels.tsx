import { bind } from "kubiq";
import { Grid, Cell, Panel, Stat, Chart, Table } from "kubiq/a2ui";
import { SLO_MS } from "../sim";
import { view, type times } from "./data";

export interface Picks {
  zoom(chart: keyof typeof times, from: number, to: number): void;
  service(id: string): void;
}

const stat = (key: string, label: string, caption: string, unit?: string) => (
  <Cell span={3}>
    <Stat label={label} value={bind(`/stats/${key}/value`)} unit={unit} delta={bind(`/stats/${key}/delta`)} deltaTone={bind(`/stats/${key}/deltaTone`)} tone={bind(`/stats/${key}/tone`)} spark={bind(`/stats/${key}/spark`)} caption={caption} />
  </Cell>
);

export function panels(on: Picks) {
  const one = view.service !== "all";
  const onTraffic = one ? undefined : (e: { context: { index: number } }) => on.service(traffic.keys[e.context.index]!);
  return (
    <Grid columns={12} gap={8}>
      {stat("rps", "Requests per second", "mean of the window")}
      {stat("errors", "Error rate", "5xx of all requests", "%")}
      {stat("p95", "p95 latency", `target below ${SLO_MS} ms`, "ms")}
      {stat("apdex", "Apdex", "1.00 is best")}

      <Cell span={8}>
        <Panel title="Requests by status" subtitle="per second" icon="chart-column-stacked">
          <Chart kind="stacked" height={180} labels={bind("/requests/labels")} series={bind("/requests/series")} onRange={(e) => on.zoom("requests", e.context.from, e.context.to)} />
        </Panel>
      </Cell>
      <Cell span={4}>
        <Panel title="Error budget" subtitle="SLO 99.5%" icon="gauge">
          <Chart kind="gauge" height={184} unit="%" min={0} max={100} series={bind("/budget")} thresholds={[{ value: 0, tone: "danger" }, { value: 25, tone: "warning" }, { value: 50, tone: "success" }]} />
        </Panel>
      </Cell>

      <Cell span={7}>
        <Panel title="Latency" subtitle="p50, p95 and p99" icon="timer">
          <Chart kind="line" height={190} unit="ms" min={0} labels={bind("/latency/labels")} series={bind("/latency/series")} thresholds={[{ value: SLO_MS, tone: "danger" }]} onRange={(e) => on.zoom("latency", e.context.from, e.context.to)} />
        </Panel>
      </Cell>
      <Cell span={5}>
        <Panel title={one ? "Traffic by route" : "Traffic by service"} subtitle={one ? "requests per second" : "press a bar to filter"} icon="chart-bar">
          <Chart kind="bar" height={192} labels={bind("/traffic/labels")} series={bind("/traffic/series")} onPoint={onTraffic} />
        </Panel>
      </Cell>

      <Cell span={8}>
        <Panel title="CPU by host" subtitle="percent" icon="cpu">
          <Chart kind="heatmap" height={188} unit="%" min={0} max={100} labels={bind("/cpu/labels")} series={bind("/cpu/series")} />
        </Panel>
      </Cell>
      <Cell span={4}>
        <Panel title="Alerts" subtitle={bind("/subtitle")} icon="bell" flush>
          <Table rowKey="key" height={206} empty="No alerts. All is quiet." rows={bind("/alerts")} onRow={(e) => on.service(e.context.row.service)} columns={[
            { key: "state", title: "State", kind: "status", width: 90 },
            { key: "alert", title: "Alert" },
            { key: "since", title: "Since", kind: "mono", align: "end", width: 52 },
          ]} />
        </Panel>
      </Cell>

      <Cell span={6}>
        <Panel title="Services" subtitle={one ? "press the chosen row to see all" : "press a row to filter"} icon="boxes" flush>
          <Table rowKey="key" height={212} rows={bind("/services")} selected={bind("/selected")} onRow={(e) => on.service(e.context.key)} columns={[
            { key: "name", title: "Service", kind: "mono" },
            { key: "state", title: "State", kind: "status", width: 100 },
            { key: "rps", title: "Req/s", kind: "number", align: "end", width: 60 },
            { key: "errors", title: "Errors", kind: "number", align: "end", width: 64 },
            { key: "p95", title: "p95", kind: "number", align: "end", width: 68 },
            { key: "trend", title: "p95 trend", kind: "spark", width: 76 },
          ]} />
        </Panel>
      </Cell>
      <Cell span={6}>
        <Panel title="Slow endpoints" subtitle="by p95" icon="snail" flush>
          <Table rowKey="key" height={212} rows={bind("/slow")} onRow={(e) => on.service(e.context.row.service)} columns={[
            { key: "route", title: "Route", kind: "mono" },
            { key: "rps", title: "Req/s", kind: "number", align: "end", width: 56 },
            { key: "p95", title: "p95", kind: "number", align: "end", width: 68 },
            { key: "errors", title: "Errors", kind: "number", align: "end", width: 64 },
            { key: "trend", title: "Trend", kind: "spark", width: 64 },
          ]} />
        </Panel>
      </Cell>
    </Grid>
  );
}

/** The services or routes behind the bars, for a press. */
export const traffic = { keys: [] as string[] };
