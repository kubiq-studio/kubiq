import { bind } from "kubiq";
import { CheckBox, Chart, Column, Row } from "kubiq/a2ui";
import type { MakeGroup } from "../example";

/** A smooth line with some noise, from a fixed seed. */
function wave(n: number, base: number, swing: number, seed: number): number[] {
  let s = seed;
  return Array.from({ length: n }, (_, i) => {
    s = (s * 16807) % 2147483647;
    return Math.round(base + swing * Math.sin(i / 4 + seed) + swing * 0.5 * (s / 2147483647 - 0.5));
  });
}
const MINUTES = Array.from({ length: 48 }, (_, i) => `${String(9 + Math.floor(i / 12)).padStart(2, "0")}:${String((i % 12) * 5).padStart(2, "0")}`);
const DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const HOSTS = ["web-01", "web-02", "api-01", "api-02", "db-01"];

export const chartsGroup: MakeGroup = ({ log, get }) => ({
  id: "charts",
  title: "Charts",
  icon: "chart-line",
  about: "Eight kinds in one component. Point at them, press a bar, drag a range.",
  model: { smooth: true, legend: true, fuel: [{ name: "Used", tone: "warning", values: [72] }] },
  examples: [
    {
      id: "line", title: "line", uses: ["Chart"], span: 12, note: "A threshold is a line in a tone. A drag gives a range.",
      render: () => (
        <Column gap={8}>
          <Row gap={16}>
            <CheckBox id="smooth" label="smooth" value={bind("/smooth")} />
            <CheckBox id="legend" label="legend" value={bind("/legend")} />
          </Row>
          <Chart kind="line" height={190} unit="ms" min={0} smooth={get("/smooth")} legend={get("/legend")} labels={MINUTES}
            thresholds={[{ value: 300, tone: "danger" }]} onRange={log("onRange")} onPoint={log("onPoint")}
            series={[
              { name: "p50", tone: "chart-1", values: wave(48, 80, 12, 3) },
              { name: "p95", tone: "chart-2", values: wave(48, 170, 34, 8) },
              { name: "p99", tone: "chart-3", values: wave(48, 270, 60, 5) },
            ]} />
        </Column>
      ),
    },
    {
      id: "area", title: "area", uses: ["Chart"], span: 6, note: "One amount over time.",
      render: () => (
        <Chart kind="area" height={160} unit="GB" min={0} labels={MINUTES} series={[{ name: "Memory", tone: "chart-2", values: wave(48, 46, 9, 21) }]} />
      ),
    },
    {
      id: "stacked", title: "stacked", uses: ["Chart"], span: 6, note: "Parts that make a sum.",
      render: () => (
        <Chart kind="stacked" height={160} unit="req/s" legend labels={MINUTES}
          series={[
            { name: "2xx", tone: "success", values: wave(48, 420, 50, 2) },
            { name: "4xx", tone: "warning", values: wave(48, 60, 14, 9) },
            { name: "5xx", tone: "danger", values: wave(48, 22, 9, 6) },
          ]} />
      ),
    },
    {
      id: "bar", title: "bar", uses: ["Chart"], span: 6, note: "Compare categories. A press gives the bar.",
      render: () => (
        <Chart kind="bar" height={170} legend labels={DAYS} onPoint={log("onPoint")}
          series={[
            { name: "Merged", tone: "chart-1", values: [14, 18, 11, 22, 17, 3, 2] },
            { name: "Opened", tone: "chart-2", values: [16, 15, 19, 20, 12, 5, 4] },
          ]} />
      ),
    },
    {
      id: "scatter", title: "scatter", uses: ["Chart"], span: 6, note: "One dot for each value.",
      render: () => (
        <Chart kind="scatter" height={170} unit="s" labels={MINUTES} legend
          series={[
            { name: "Build", tone: "chart-1", values: wave(48, 60, 24, 11) },
            { name: "Test", tone: "chart-4", values: wave(48, 30, 16, 17) },
          ]} />
      ),
    },
    {
      id: "donut", title: "donut", uses: ["Chart"], span: 6, note: "Few parts of a whole.",
      render: () => (
        <Chart kind="donut" height={170} unit="h" legend
          series={[
            { name: "Build", tone: "chart-1", values: [41] },
            { name: "Test", tone: "chart-2", values: [27] },
            { name: "Lint", tone: "chart-3", values: [9] },
            { name: "Deploy", tone: "chart-4", values: [14] },
          ]} />
      ),
    },
    {
      id: "gauge", title: "gauge", uses: ["Chart"], span: 6, note: "One value in its range, with the edges that matter.",
      render: () => (
        <Chart kind="gauge" height={170} unit="%" min={0} max={100} series={bind("/fuel")}
          thresholds={[{ value: 70, tone: "warning" }, { value: 90, tone: "danger" }]} />
      ),
    },
    {
      id: "heatmap", title: "heatmap", uses: ["Chart"], span: 12, note: "One row for each series. The colour is the value.",
      render: () => (
        <Chart kind="heatmap" height={170} unit="%" min={0} max={100} labels={MINUTES}
          series={HOSTS.map((name, i) => ({ name, values: wave(48, 34 + i * 11, 22, i + 4) }))} />
      ),
    },
  ],
});
