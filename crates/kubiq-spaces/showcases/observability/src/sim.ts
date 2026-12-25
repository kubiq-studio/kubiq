// A simulated shop platform. Pure: no `kubiq` import, no clock, no Math.random.
// Every value is a function of absolute time, so any window and any zoom agree.

export interface Route { path: string; share: number; slow: number }
export interface Service { id: string; rps: number; ms: number; errors: number; used: number; routes: Route[] }

const route = (path: string, share: number, slow = 1): Route => ({ path, share, slow });

export const SERVICES: Service[] = [
  { id: "gateway", rps: 910, ms: 24, errors: 0.0012, used: 22, routes: [route("GET /", 0.5), route("POST /graphql", 0.3, 1.8), route("GET /health", 0.2, 0.3)] },
  { id: "catalog", rps: 640, ms: 38, errors: 0.0009, used: 18, routes: [route("GET /api/products", 0.6), route("GET /api/products/{id}", 0.3, 0.8), route("GET /api/categories", 0.1, 1.4)] },
  { id: "search", rps: 380, ms: 118, errors: 0.0021, used: 58, routes: [route("GET /api/search", 0.7, 1.3), route("GET /api/suggest", 0.3, 0.5)] },
  { id: "cart", rps: 290, ms: 46, errors: 0.0014, used: 31, routes: [route("GET /api/cart", 0.55), route("POST /api/cart/items", 0.35, 1.5), route("DELETE /api/cart/items/{id}", 0.1, 1.2)] },
  { id: "checkout", rps: 170, ms: 92, errors: 0.0032, used: 47, routes: [route("POST /api/checkout", 0.45, 2.1), route("GET /api/checkout/{id}", 0.35, 0.7), route("POST /api/checkout/quote", 0.2, 1.2)] },
  { id: "payments", rps: 120, ms: 134, errors: 0.0038, used: 63, routes: [route("POST /api/payments", 0.6, 1.9), route("POST /api/payments/webhook", 0.25, 0.8), route("GET /api/payments/{id}", 0.15, 0.6)] },
];

export const ENVS: Record<string, { load: number; errors: number; ms: number }> = {
  production: { load: 1, errors: 1, ms: 1 },
  staging: { load: 0.07, errors: 2.4, ms: 1.25 },
};

/** Seconds since midnight when the space starts: 14:32:00. */
export const START = 14 * 3600 + 32 * 60;
/** The payment provider is slow for three minutes. */
export const INCIDENT = { from: START - 9 * 60, to: START - 6 * 60 };
export const SLO_MS = 500;

const seeds = new Map<string, number>();

function seed(key: string): number {
  let h = seeds.get(key);
  if (h === undefined) {
    h = 2166136261;
    for (let i = 0; i < key.length; i++) h = Math.imul(h ^ key.charCodeAt(i), 16777619);
    seeds.set(key, h);
  }
  return h;
}

function hash(key: string, n: number): number {
  let h = Math.imul(seed(key) ^ n, 2246822507);
  h = Math.imul(h ^ (h >>> 13), 3266489909);
  return ((h ^ (h >>> 16)) >>> 0) / 4294967296;
}

/** Smooth noise in -1..1. */
function wave(key: string, t: number, period: number): number {
  const x = t / period;
  const i = Math.floor(x);
  const f = x - i;
  const s = f * f * (3 - 2 * f);
  return (hash(key, i) * (1 - s) + hash(key, i + 1) * s) * 2 - 1;
}

const noise = (key: string, t: number) => wave(key, t, 37) * 0.45 + wave(key + "m", t, 420) * 0.35 + wave(key + "h", t, 5400) * 0.2;

/** 0..1: how hard the incident hits at `t`. */
function incident(env: string, service: string, t: number): number {
  if (env !== "production") return 0;
  const weight = service === "payments" ? 1 : service === "checkout" ? 0.55 : service === "gateway" ? 0.1 : 0;
  const ramp = 25;
  const k = Math.min((t - INCIDENT.from) / ramp, (INCIDENT.to - t) / ramp, 1);
  return weight * Math.max(0, k);
}

export interface Point { rps: number; ok: number; redirect: number; client: number; server: number; p50: number; p95: number; p99: number }

export function at(env: string, s: Service, time: number): Point {
  // A tick asks for almost the same moments as the last one, so keep them.
  const t = Math.round(time);
  const key = `${env} ${s.id} ${t}`;
  let p = points.get(key);
  if (!p) {
    if (points.size > 20000) points.clear();
    points.set(key, (p = sample(env, s, t)));
  }
  return p;
}

const points = new Map<string, Point>();

function sample(env: string, s: Service, t: number): Point {
  const e = ENVS[env] ?? ENVS.production!;
  const hit = incident(env, s.id, t);
  const day = 1 + 0.22 * Math.sin(((t / 3600 - 9) / 24) * 2 * Math.PI);
  const rps = s.rps * e.load * day * (1 + 0.16 * noise(s.id + env, t));
  const server = rps * Math.max(0, s.errors * e.errors * (1 + 0.9 * noise(s.id + "e", t)) + hit * 0.085);
  const client = rps * Math.max(0.002, 0.014 * (1 + 0.5 * noise(s.id + "c", t)) + hit * 0.02);
  const redirect = rps * (0.04 + 0.008 * noise(s.id + "r", t));
  const p50 = s.ms * e.ms * (1 + 0.14 * noise(s.id + "l", t)) * (1 + hit * 2.2);
  const p95 = p50 * (2.3 + 0.35 * noise(s.id + "q", t)) * (1 + hit * 0.9);
  const p99 = p95 * (1.55 + 0.25 * noise(s.id + "z", t));
  return { rps, ok: rps - server - client - redirect, redirect, client, server, p50, p95, p99 };
}

const chosen = (service: string) => (service === "all" ? SERVICES : SERVICES.filter((s) => s.id === service));

/** Add the services up. A latency is weighted by traffic. */
export function total(env: string, service: string, t: number): Point {
  const sum: Point = { rps: 0, ok: 0, redirect: 0, client: 0, server: 0, p50: 0, p95: 0, p99: 0 };
  for (const s of chosen(service)) {
    const p = at(env, s, t);
    sum.rps += p.rps; sum.ok += p.ok; sum.redirect += p.redirect; sum.client += p.client; sum.server += p.server;
    sum.p50 += p.p50 * p.rps; sum.p95 += p.p95 * p.rps; sum.p99 += p.p99 * p.rps;
  }
  sum.p50 /= sum.rps; sum.p95 /= sum.rps; sum.p99 /= sum.rps;
  return sum;
}

/**
 * `n` buckets that end at `to`. The edges are on multiples of the step, as in a time series
 * database, so an old bucket never changes and the newest one grows until it is full.
 */
export function buckets(from: number, to: number, n: number): Array<{ from: number; to: number; t: number }> {
  const step = (to - from) / n;
  const start = Math.ceil(to / step) * step - n * step;
  return Array.from({ length: n }, (_, i) => {
    const a = start + i * step;
    return { from: a, to: Math.min(a + step, to), t: a + step / 2 };
  });
}

/** The mean of three samples in each bucket. */
export function series(env: string, service: string, from: number, to: number, n: number): Array<Point & { t: number }> {
  return buckets(from, to, n).map((k) => {
    const width = k.to - k.from;
    const a = total(env, service, k.from + width / 6);
    const b = total(env, service, k.from + width / 2);
    const c = total(env, service, k.from + (width * 5) / 6);
    const mean = (key: keyof Point) => (a[key] + b[key] + c[key]) / 3;
    return { t: k.t, rps: mean("rps"), ok: mean("ok"), redirect: mean("redirect"), client: mean("client"), server: mean("server"), p50: mean("p50"), p95: mean("p95"), p99: mean("p99") };
  });
}

export interface Summary { rps: number; errorRate: number; p95: number; apdex: number }

export function summary(points: Point[]): Summary {
  const rps = points.reduce((a, p) => a + p.rps, 0) / points.length;
  const errorRate = points.reduce((a, p) => a + p.server, 0) / points.length / rps;
  const p95 = points.reduce((a, p) => a + p.p95, 0) / points.length;
  return { rps, errorRate, p95, apdex: apdex(p95, errorRate) };
}

export function apdex(p95: number, errorRate: number): number {
  return Math.max(0.4, Math.min(0.99, 0.99 - Math.max(0, p95 - 180) / 1600 - errorRate * 2.5));
}

/** What is left of the 30 day error budget, in percent. */
export function budget(env: string, service: string, now: number): number {
  const list = chosen(service);
  const left = list.map((s) => {
    const spent = env === "production" && now > INCIDENT.from ? (s.id === "payments" ? 14 : s.id === "checkout" ? 8 : 1) : 0;
    return 100 - s.used * (env === "production" ? 1 : 0.6) - spent;
  });
  return left.reduce((a, b) => a + b, 0) / left.length;
}

export const HOSTS = ["web-01", "web-02", "web-03", "api-01", "api-02", "db-01"];

export function cpu(env: string, host: string, t: number): number {
  const base = host === "db-01" ? 62 : host.startsWith("api") ? 48 : 34;
  const load = env === "production" ? 1 : 0.45;
  const hot = incident(env, "payments", t) * (host.startsWith("api") ? 38 : host === "db-01" ? 20 : 4);
  return Math.max(3, Math.min(99, (base + 16 * noise(host + env, t)) * load + hot));
}

export interface Alert { id: string; severity: "critical" | "warning" | "resolved"; name: string; service: string; since: number }

export function alerts(env: string, service: string, now: number): Alert[] {
  const out: Alert[] = [];
  for (const s of chosen(service)) {
    const p = at(env, s, now);
    const rate = p.server / p.rps;
    if (rate > 0.02) out.push({ id: `${s.id}-err`, severity: "critical", name: "Error rate above 2%", service: s.id, since: now - INCIDENT.from });
    if (p.p99 > SLO_MS) out.push({ id: `${s.id}-slow`, severity: "warning", name: `p99 above ${SLO_MS} ms`, service: s.id, since: 4 * 60 + (now - START) });
  }
  if (service === "all" || service === "search") out.push({ id: "disk", severity: "warning", name: "Index disk 81% full", service: "search", since: 3 * 3600 + (now - START) });
  if (env === "production" && now > INCIDENT.to && (service === "all" || service === "payments" || service === "checkout")) {
    out.push({ id: "old-err", severity: "resolved", name: "Error rate above 2%", service: "payments", since: now - INCIDENT.to });
    out.push({ id: "old-slow", severity: "resolved", name: "Provider timeouts", service: "checkout", since: now - INCIDENT.to + 20 });
  }
  return out;
}

export interface Endpoint { key: string; route: string; service: string; rps: number; p95: number; errorRate: number; trend: number[] }

export function endpoints(env: string, service: string, from: number, to: number): Endpoint[] {
  const out: Endpoint[] = [];
  for (const s of chosen(service)) {
    const points = series(env, s.id, from, to, 16);
    const sum = summary(points);
    for (const r of s.routes) {
      const k = r.slow * (1 + 0.12 * (hash(r.path, 1) - 0.5));
      out.push({ key: `${s.id} ${r.path}`, route: r.path, service: s.id, rps: sum.rps * r.share, p95: sum.p95 * k, errorRate: sum.errorRate * r.slow, trend: points.map((p) => Math.round(p.p95 * k)) });
    }
  }
  return out;
}
