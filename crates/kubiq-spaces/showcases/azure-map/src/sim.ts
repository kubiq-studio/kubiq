// A simulated Azure subscription. Pure: no `kubiq` import, no clock, no `Math.random`. The same
// seed and the same number of ticks give the same estate, so two runs draw the same picture.

export type State = "Running" | "Degraded" | "Failed" | "Restarting" | "Stopped";
export type Health = "success" | "warning" | "danger" | "muted";
export type MetricKey = "load" | "cpu" | "latency" | "errors";

export interface Kind { id: string; title: string; icon: string; unit: string; reservable: boolean }
export interface Group { id: string; title: string; purpose: string; icon: string; tone: "info" | "accent" | "chart-3" | "chart-4" }
export interface Resource {
  id: string; name: string; kind: Kind; group: string; region: string; sku: string;
  /** US dollars a day at list price. */
  costDay: number;
  state: State;
  /** The last `HISTORY` points of each metric, oldest first. */
  metrics: Record<MetricKey, number[]>;
  /** Ticks until a restart is over. */
  restarting: number;
  /** A restart cures the incident of this cycle. */
  cured: boolean;
  tags: Record<string, string>;
}
export interface Flow { id: string; from: string; to: string; share: number; label?: string; quiet?: boolean; rps: number }
export interface Alert { id: string; resource: string; severity: "warning" | "danger"; title: string; since: string }
export interface LogLine { time: string; level: "info" | "warn" | "error"; source: string; text: string }

export const HISTORY = 60;
const CYCLE = 240;
const DAY_OF_MONTH = 18;
const DAYS_IN_MONTH = 31;

const K = (id: string, title: string, icon: string, unit: string, reservable = false): Kind => ({ id, title, icon, unit, reservable });
export const KINDS = {
  frontdoor: K("frontdoor", "Front Door", "door-open", "req/s"),
  gateway: K("gateway", "Application Gateway", "shield-check", "req/s"),
  app: K("app", "App Service", "app-window", "req/s", true),
  func: K("func", "Function App", "zap", "exec/s"),
  bus: K("bus", "Service Bus", "mails", "msg/s"),
  sql: K("sql", "SQL Database", "database", "q/s", true),
  cosmos: K("cosmos", "Cosmos DB", "orbit", "RU/s", true),
  redis: K("redis", "Cache for Redis", "memory-stick", "ops/s", true),
  storage: K("storage", "Storage account", "hard-drive", "req/s"),
  vault: K("vault", "Key Vault", "key-round", "ops/s"),
  insights: K("insights", "Application Insights", "activity", "ev/s"),
  logs: K("logs", "Log Analytics", "scroll-text", "row/s"),
} as const;

export const GROUPS: Group[] = [
  { id: "rg-edge", title: "rg-contoso-edge", purpose: "Edge", icon: "globe", tone: "info" },
  { id: "rg-app", title: "rg-contoso-app", purpose: "Application", icon: "boxes", tone: "accent" },
  { id: "rg-data", title: "rg-contoso-data", purpose: "Data", icon: "database", tone: "chart-3" },
  { id: "rg-ops", title: "rg-contoso-ops", purpose: "Operations", icon: "wrench", tone: "chart-4" },
];

export const SUBSCRIPTION = { id: "sub", name: "Contoso Production", guid: "3f2a9c1e-77b4-4d0a-9e51-5c8d2b6a1f04" };

type Seed = [id: string, name: string, kind: Kind, group: string, sku: string, costDay: number, region?: string];
const SEEDS: Seed[] = [
  ["fd", "fd-contoso", KINDS.frontdoor, "rg-edge", "Premium", 11.5, "Global"],
  ["agw", "agw-prod-weu", KINDS.gateway, "rg-edge", "WAF v2", 8.9],
  ["web", "app-web-prod", KINDS.app, "rg-app", "P1v3 x2", 14.6],
  ["api", "app-api-prod", KINDS.app, "rg-app", "P2v3 x3", 29.2],
  ["sb", "sb-orders", KINDS.bus, "rg-app", "Premium", 22.3],
  ["func", "func-orders", KINDS.func, "rg-app", "EP1", 3.1],
  ["sql", "sql-orders", KINDS.sql, "rg-data", "S3 100 DTU", 49.0],
  ["cosmos", "cosmos-catalog", KINDS.cosmos, "rg-data", "4000 RU/s", 35.4],
  ["redis", "redis-session", KINDS.redis, "rg-data", "C2 Standard", 13.4],
  ["st", "stcontosoassets", KINDS.storage, "rg-data", "GRS Hot", 4.2],
  ["kv", "kv-contoso-prod", KINDS.vault, "rg-ops", "Standard", 0.3],
  ["ai", "appi-contoso", KINDS.insights, "rg-ops", "Workspace", 9.8],
  ["log", "log-contoso", KINDS.logs, "rg-ops", "Pay-as-you-go", 12.6],
];

type FlowSeed = [from: string, to: string, share: number, label?: string, quiet?: boolean];
// In the order the traffic runs: a flow reads the load of its source.
const FLOWS: FlowSeed[] = [
  ["fd", "agw", 1],
  ["agw", "web", 0.42],
  ["agw", "api", 0.58],
  ["web", "api", 0.6],
  ["web", "st", 0.35],
  ["api", "sql", 0.5],
  ["api", "cosmos", 0.3],
  ["api", "redis", 0.9],
  ["api", "sb", 0.08],
  ["sb", "func", 1],
  ["func", "sql", 0.7],
  ["api", "kv", 0.01, "secrets", true],
  ["api", "ai", 0.25, "telemetry", true],
  ["ai", "log", 1, "export", true],
];

/** How much of its capacity a resource uses at 1000 units of load, in percent. */
const WEIGHT: Record<string, number> = {
  fd: 12, agw: 34, web: 96, api: 52, sb: 310, func: 380, sql: 62, cosmos: 118, redis: 28, st: 60, kv: 900, ai: 150, log: 150,
};
const LATENCY: Record<string, number> = {
  fd: 18, agw: 9, web: 84, api: 46, sb: 12, func: 140, sql: 14, cosmos: 7, redis: 1.2, st: 22, kv: 31, ai: 40, log: 55,
};

function mulberry(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
const two = (n: number) => String(n).padStart(2, "0");

export class Estate {
  readonly resources: Resource[];
  readonly flows: Flow[];
  readonly log: LogLine[] = [];
  tickCount = 0;
  #random: () => number;
  #since = new Map<string, string>();

  constructor(seed = 11, warm = 112) {
    this.#random = mulberry(seed);
    this.resources = SEEDS.map(([id, name, kind, group, sku, costDay, region]) => ({
      id, name, kind, group, sku, costDay, region: region ?? "West Europe", state: "Running" as State,
      metrics: { load: [], cpu: [], latency: [], errors: [] }, restarting: 0, cured: false,
      tags: { env: "prod", owner: group === "rg-data" ? "data-platform" : group === "rg-ops" ? "sre" : "shop-team", "cost-center": "CC-4417" },
    }));
    this.flows = FLOWS.map(([from, to, share, label, quiet]) => ({ id: `${from}-${to}`, from, to, share, label, quiet, rps: 0 }));
    for (let i = 0; i < warm; i++) this.tick();
  }

  resource(id: string): Resource | undefined { return this.resources.find((r) => r.id === id); }
  group(id: string): Group | undefined { return GROUPS.find((g) => g.id === id); }
  inGroup(id: string): Resource[] { return this.resources.filter((r) => r.group === id); }

  /** The wall clock of the simulation: one tick is one second. */
  time(): string {
    const s = 9 * 3600 + 41 * 60 + this.tickCount;
    return `${two(Math.floor(s / 3600) % 24)}:${two(Math.floor(s / 60) % 60)}:${two(s % 60)}`;
  }

  #say(level: LogLine["level"], source: string, text: string): void {
    this.log.push({ time: this.time(), level, source, text });
    if (this.log.length > 80) this.log.splice(0, this.log.length - 80);
  }

  /** What the script of incidents says about a resource at this tick. */
  #incident(r: Resource): { state: State; cpu?: number; slow?: number; errors?: number } {
    const p = this.tickCount % CYCLE;
    if (r.cured) return { state: "Running" };
    if (r.id === "sql" && p >= 30 && p < 130) return { state: "Degraded", cpu: 91, slow: 3.2, errors: 0.6 };
    if (r.id === "api" && p >= 44 && p < 130 && !this.resource("sql")!.cured) return { state: "Degraded", slow: 1.9, errors: 1.4 };
    if (r.id === "func" && p >= 100 && p < 170) return { state: "Failed", slow: 4, errors: 38 };
    return { state: "Running" };
  }

  tick(): void {
    this.tickCount += 1;
    const rnd = this.#random;
    if (this.tickCount % CYCLE === 0) for (const r of this.resources) r.cured = false;

    // The traffic at the door: a slow wave, a fast wave and noise.
    const t = this.tickCount;
    const total = 1180 + 260 * Math.sin(t / 47) + 90 * Math.sin(t / 9) + (rnd() - 0.5) * 80;
    const load = new Map<string, number>([["fd", this.#up("fd") ? total : 0]]);
    for (const f of this.flows) {
      const through = this.#up(f.from) && this.#up(f.to) ? (load.get(f.from) ?? 0) * f.share * (0.96 + rnd() * 0.08) : 0;
      f.rps = through;
      load.set(f.to, (load.get(f.to) ?? 0) + through);
    }

    for (const r of this.resources) {
      const before = r.state;
      if (r.state === "Stopped") {
        this.#push(r, 0, 0, 0, 0);
        continue;
      }
      if (r.restarting > 0) {
        r.restarting -= 1;
        r.state = r.restarting > 0 ? "Restarting" : "Running";
        if (r.state === "Running") this.#say("info", r.name, "Restart finished. The resource is running.");
        this.#push(r, 0, 4 + rnd() * 6, 0, 0);
        continue;
      }
      const what = this.#incident(r);
      r.state = what.state;
      const l = load.get(r.id) ?? 0;
      const cpu = clamp(what.cpu !== undefined ? what.cpu + (rnd() - 0.5) * 7 : 6 + (l / 1000) * WEIGHT[r.id] + (rnd() - 0.5) * 6, 1, 99);
      const latency = LATENCY[r.id] * (what.slow ?? 1) * (1 + cpu / 260) * (0.92 + rnd() * 0.16);
      const errors = clamp((what.errors ?? 0.08) * (0.7 + rnd() * 0.6), 0, 100);
      this.#push(r, l, cpu, latency, errors);
      if (before !== r.state) this.#changed(r, before);
    }
  }

  #up(id: string): boolean {
    const r = this.resource(id);
    return !!r && r.state !== "Stopped" && r.restarting === 0;
  }

  #push(r: Resource, load: number, cpu: number, latency: number, errors: number): void {
    const add = (key: MetricKey, v: number) => {
      const list = r.metrics[key];
      list.push(Math.round(v * 10) / 10);
      if (list.length > HISTORY) list.shift();
    };
    add("load", load); add("cpu", cpu); add("latency", latency); add("errors", errors);
  }

  #changed(r: Resource, before: State): void {
    if (r.state === "Running") {
      this.#since.delete(r.id);
      if (before !== "Restarting") this.#say("info", r.name, `Recovered from ${before.toLowerCase()}.`);
      return;
    }
    this.#since.set(r.id, this.time());
    if (r.state === "Degraded") this.#say("warn", r.name, r.id === "sql" ? "DTU use is over 90 %. Queries wait." : "Response time is over the 150 ms objective.");
    if (r.state === "Failed") this.#say("error", r.name, "Executions fail: the host cannot reach the queue trigger.");
  }

  // ── what the user does ──────────────────────────────────────────────────────

  restart(id: string): void {
    const r = this.resource(id);
    if (!r || r.state === "Stopped") return;
    r.restarting = 4;
    r.state = "Restarting";
    r.cured = true;
    this.#since.delete(id);
    this.#say("info", r.name, "Restart requested by the user.");
  }

  toggle(id: string): void {
    const r = this.resource(id);
    if (!r) return;
    if (r.state === "Stopped") { r.state = "Running"; this.#say("info", r.name, "Started by the user."); }
    else { r.state = "Stopped"; r.restarting = 0; this.#since.delete(id); this.#say("warn", r.name, "Stopped by the user. Traffic to it is cut."); }
  }

  // ── what the views read ─────────────────────────────────────────────────────

  health(r: Resource): Health {
    return r.state === "Running" ? "success" : r.state === "Failed" ? "danger" : r.state === "Stopped" ? "muted" : "warning";
  }

  last(r: Resource, key: MetricKey): number { return r.metrics[key].at(-1) ?? 0; }

  alerts(): Alert[] {
    const out: Alert[] = [];
    for (const r of this.resources) {
      const since = this.#since.get(r.id) ?? this.time();
      if (r.state === "Failed") out.push({ id: `${r.id}-failed`, resource: r.id, severity: "danger", title: "Executions fail", since });
      if (r.state === "Degraded") out.push({ id: `${r.id}-slow`, resource: r.id, severity: "warning", title: r.id === "sql" ? "DTU over 90 %" : "Slow responses", since });
    }
    return out;
  }

  /** Requests a second at the door, now. */
  traffic(): number { return this.last(this.resource("fd")!, "load"); }
}

// ── cost ──────────────────────────────────────────────────────────────────────

export interface CostQuery { scope: string; reserved: number; budget: number }
export interface Cost {
  day: number; monthToDate: number; forecast: number; saving: number; budget: number; used: number;
  byGroup: Array<{ id: string; title: string; day: number }>;
  top: Array<{ id: string; name: string; day: number }>;
}

/**
 * The bill of a scope (`all` or a group id). `reserved` is the part of the reservable capacity
 * (App Service, SQL, Cosmos DB, Redis) that is bought for a year, in percent. A reservation costs
 * 35 % less, and it changes only the days that are left in the month.
 */
export function cost(estate: Estate, q: CostQuery): Cost {
  const list = estate.resources.filter((r) => q.scope === "all" || r.group === q.scope);
  const running = (r: Resource) => (r.state === "Stopped" ? r.costDay * 0.12 : r.costDay);
  const day = list.reduce((sum, r) => sum + running(r), 0);
  const savingDay = list.filter((r) => r.kind.reservable).reduce((sum, r) => sum + running(r), 0) * (q.reserved / 100) * 0.35;
  // The month so far was paid at list price. The simulated seconds add a little to it.
  const monthToDate = list.reduce((sum, r) => sum + r.costDay, 0) * (DAY_OF_MONTH - 1 + 0.4) + day * (estate.tickCount / 86400);
  const left = DAYS_IN_MONTH - DAY_OF_MONTH + 0.6;
  const forecast = monthToDate + (day - savingDay) * left;
  return {
    day, monthToDate, forecast, saving: savingDay * left, budget: q.budget, used: q.budget > 0 ? forecast / q.budget : 0,
    byGroup: GROUPS.map((g) => ({ id: g.id, title: g.purpose, day: estate.inGroup(g.id).reduce((sum, r) => sum + running(r), 0) })),
    top: [...list].sort((a, b) => running(b) - running(a)).slice(0, 4).map((r) => ({ id: r.id, name: r.name, day: running(r) })),
  };
}

// ── the request flow of the page ──────────────────────────────────────────────

export interface FlowPicture {
  columns: Array<Array<{ id: string; label: string; value: number; tone: string; resource?: string }>>;
  links: Array<{ from: string; to: string; value: number; tone: string }>;
}

const ORIGINS: Array<[id: string, label: string, share: number]> = [
  ["eu", "Europe", 0.56], ["am", "Americas", 0.29], ["as", "Asia Pacific", 0.15],
];

/** Where the requests come from and where they end: origin, door, backend. */
export function flowPicture(estate: Estate): FlowPicture {
  const total = estate.traffic();
  const tone = (id: string) => { const h = estate.health(estate.resource(id)!); return h === "success" ? "ok" : h; };
  const of = (id: string) => estate.flows.find((f) => f.id === id)?.rps ?? 0;
  const ends: Array<[string, number]> = [["web", of("agw-web")], ["api", of("agw-api")]];
  const cached = Math.max(0, total - ends.reduce((sum, e) => sum + e[1], 0));
  return {
    columns: [
      ORIGINS.map(([id, label, share]) => ({ id, label, value: total * share, tone: "origin" })),
      [{ id: "fd", label: "fd-contoso", value: total, tone: tone("fd"), resource: "fd" }],
      [
        ...ends.map(([id, value]) => ({ id, label: estate.resource(id)!.name, value, tone: tone(id), resource: id })),
        ...(cached > 1 ? [{ id: "edge", label: "blocked or cut", value: cached, tone: "muted" }] : []),
      ],
    ],
    links: [
      ...ORIGINS.map(([id, , share]) => ({ from: id, to: "fd", value: total * share, tone: "origin" })),
      ...ends.map(([id, value]) => ({ from: "fd", to: id, value, tone: tone(id) })),
      ...(cached > 1 ? [{ from: "fd", to: "edge", value: cached, tone: "muted" }] : []),
    ],
  };
}
