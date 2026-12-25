// The choices of the toolbar and the numbers they ask for, as one data model.

import * as sim from "../sim";
import { clock, span, round, ms, percent } from "../format";

export const RANGES: Record<string, number> = { "15m": 900, "1h": 3600, "6h": 21600, "24h": 86400 };

export const view = {
  env: "production",
  service: "all",
  range: "15m",
  refresh: "1",
  zoom: null as null | { from: number; to: number },
  paused: false,
  now: sim.START,
};

export function frame(): { from: number; to: number } {
  return view.zoom ?? { from: view.now - RANGES[view.range]!, to: view.now };
}

/** The times behind the labels of the two time charts, for a zoom. */
export const times = { requests: [] as number[], latency: [] as number[], cpu: [] as number[] };

export function zoomTo(chart: keyof typeof times, a: number, b: number): boolean {
  const t = times[chart];
  if (t.length < 2 || a === b) return false;
  const half = (t[1]! - t[0]!) / 2;
  let from = t[Math.min(a, b)]! - half;
  let to = t[Math.max(a, b)]! + half;
  if (to - from < 60) { const mid = (from + to) / 2; from = mid - 30; to = mid + 30; }
  view.zoom = { from, to };
  return true;
}

function change(now: number, before: number, unit: string, digits: number): string {
  const d = round(now - before, digits);
  if (d === 0) return "no change";
  const size = Math.abs(d);
  const text = unit === " ms" && size >= 1000 ? `${(size / 1000).toFixed(2)} s` : `${size.toFixed(digits)}${unit}`;
  return `${d > 0 ? "+" : "−"}${text}`;
}

const tone = (bad: boolean, worse: boolean) => (worse ? "danger" : bad ? "warning" : "success");

export function model(): Record<string, unknown> {
  const { env, service } = view;
  const { from, to } = frame();
  const width = to - from;
  const seconds = width <= 1800;
  const label = (p: { t: number }) => clock(p.t, seconds);

  const req = sim.series(env, service, from, to, 30);
  const lat = sim.series(env, service, from, to, 45);
  const now = sim.summary(req);
  const prev = sim.summary(sim.series(env, service, from - width, from, 12));
  times.requests = req.map((p) => p.t);
  times.latency = lat.map((p) => p.t);

  const left = sim.budget(env, service, view.now);

  const cpuTimes = sim.buckets(from, to, 30).map((k) => k.t);
  times.cpu = cpuTimes;

  const groups = service === "all"
    ? sim.SERVICES.map((s) => ({ name: s.id, value: sim.summary(sim.series(env, s.id, from, to, 8)).rps }))
    : sim.SERVICES.find((s) => s.id === service)!.routes.map((r) => ({ name: r.path, value: now.rps * r.share }));
  groups.sort((a, b) => b.value - a.value);

  const firing = sim.alerts(env, service, to > view.now - 5 ? view.now : to);

  const services = sim.SERVICES.map((s) => {
    const points = sim.series(env, s.id, from, to, 20);
    const sum = sim.summary(points);
    const live = sim.summary([sim.total(env, s.id, to)]);
    const bad = live.errorRate > 0.02;
    const slow = live.p95 > 300 || sum.errorRate > 0.01;
    return {
      key: s.id, name: s.id,
      state: bad ? { text: "Failing", tone: "danger" } : slow ? { text: "Degraded", tone: "warning" } : { text: "Healthy", tone: "success" },
      rps: Math.round(sum.rps), errors: percent(sum.errorRate), p95: ms(sum.p95),
      trend: points.map((p) => Math.round(p.p95)),
    };
  });

  const slow = sim.endpoints(env, service, from, to).sort((a, b) => b.p95 - a.p95).slice(0, 6)
    .map((e) => ({ key: e.key, route: e.route, service: e.service, rps: Math.round(e.rps), p95: ms(e.p95), errors: percent(e.errorRate), trend: e.trend }));

  return {
    stats: {
      rps: { value: Math.round(now.rps), delta: change(now.rps, prev.rps, "", 0), deltaTone: "muted", spark: req.map((p) => Math.round(p.rps)) },
      errors: { value: round(now.errorRate * 100, 2), delta: change(now.errorRate * 100, prev.errorRate * 100, " pt", 2), deltaTone: now.errorRate > prev.errorRate + 0.0005 ? "danger" : "success", tone: tone(now.errorRate > 0.005, now.errorRate > 0.02), spark: req.map((p) => round((p.server / p.rps) * 100, 2)) },
      p95: { value: Math.round(now.p95), delta: change(now.p95, prev.p95, " ms", 0), deltaTone: now.p95 > prev.p95 + 5 ? "danger" : "success", tone: tone(now.p95 > 250, now.p95 > sim.SLO_MS), spark: req.map((p) => Math.round(p.p95)) },
      apdex: { value: now.apdex.toFixed(2), delta: change(now.apdex, prev.apdex, "", 2), deltaTone: now.apdex < prev.apdex - 0.005 ? "danger" : "success", tone: tone(now.apdex < 0.92, now.apdex < 0.8), spark: req.map((p) => round(sim.apdex(p.p95, p.server / p.rps), 3)) },
    },
    requests: {
      labels: req.map(label),
      series: [
        { name: "2xx", tone: "chart-1", values: req.map((p) => Math.round(p.ok)) },
        { name: "3xx", tone: "muted", values: req.map((p) => Math.round(p.redirect)) },
        { name: "4xx", tone: "warning", values: req.map((p) => Math.round(p.client)) },
        { name: "5xx", tone: "danger", values: req.map((p) => Math.round(p.server)) },
      ],
    },
    latency: {
      labels: lat.map(label),
      series: [
        { name: "p50", tone: "chart-1", values: lat.map((p) => Math.round(p.p50)) },
        { name: "p95", tone: "chart-2", values: lat.map((p) => Math.round(p.p95)) },
        { name: "p99", tone: "chart-3", values: lat.map((p) => Math.round(p.p99)) },
      ],
    },
    budget: [{ name: "of 30 days left", values: [Math.round(left)] }],
    traffic: {
      // Short, so that the axis can name every bar.
      labels: groups.map((g) => g.name.replace(`/api/${service}`, "/").replace("//", "/").replace(" /api/", " ")),
      series: [{ name: "Requests/s", tone: "chart-1", values: groups.map((g) => Math.round(g.value)) }],
      keys: groups.map((g) => g.name),
    },
    cpu: {
      labels: cpuTimes.map((t) => clock(t, seconds)),
      series: sim.HOSTS.map((h) => ({ name: h, values: cpuTimes.map((t) => Math.round(sim.cpu(env, h, Math.min(t, to)))) })),
    },
    alerts: firing.map((a) => ({
      key: a.id,
      state: { text: a.severity === "resolved" ? "Resolved" : a.severity === "critical" ? "Critical" : "Warning", tone: a.severity === "resolved" ? "muted" : a.severity === "critical" ? "danger" : "warning", busy: a.severity === "critical" },
      alert: `${a.service}: ${a.name}`, service: a.service, since: span(a.since),
    })),
    firing: String(firing.filter((a) => a.severity !== "resolved").length),
    services,
    slow,
    window: view.zoom ? `${clock(from, seconds)} – ${clock(to, seconds)}` : "",
  };
}
