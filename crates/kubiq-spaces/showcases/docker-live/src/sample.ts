// The sample source: two compose projects and a few loose containers. It has the shape of the real
// one, so the interface does not know which it draws. No `kubiq` import. The seed is fixed.

import type { Container, Image, LogLine, Source, Usage, Verb } from "./model";

interface Item {
  c: Container;
  /** The typical load: percent of a core, and MiB of memory. */
  cpu: number; memory: number; limit: number; traffic: number;
  /** Seconds in the present state at time 0. */
  age: number; since: number;
  log: Array<[LogLine["level"], string]>;
}

const DAY = 86400, HOUR = 3600;

function hash(text: string): number {
  let h = 2166136261;
  for (let i = 0; i < text.length; i += 1) h = Math.imul(h ^ text.charCodeAt(i), 16777619);
  return h >>> 0;
}
/** 0 to 1, always the same for one text. */
const chance = (text: string): number => {
  let h = hash(text);
  h = Math.imul(h ^ (h >>> 15), 2246822519);
  h = Math.imul(h ^ (h >>> 13), 3266489917);
  return ((h ^ (h >>> 16)) >>> 0) / 4294967296;
};
const hex = (text: string): string => Array.from({ length: 8 }, (_, i) => hash(`${text}/${i}`).toString(16).padStart(8, "0")).join("");

function ago(s: number): string {
  if (s < 2) return "1 second";
  if (s < 60) return `${Math.floor(s)} seconds`;
  if (s < HOUR) return s < 120 ? "About a minute" : `${Math.floor(s / 60)} minutes`;
  if (s < DAY) return s < 2 * HOUR ? "About an hour" : `${Math.floor(s / HOUR)} hours`;
  return s < 2 * DAY ? "24 hours" : `${Math.floor(s / DAY)} days`;
}

const http = (paths: string[]): Item["log"] => paths.map((p) => ["info", p]);

/** project, service, image, command, ports, mounts, state, age, cpu, memory, limit, traffic, log */
type Row = [string | null, string, string, string, string[], string[], string, number, number, number, number, number, Item["log"]];
const ROWS: Row[] = [
  ["shop", "web", "shop/web:4.2.1", "nginx -g 'daemon off;'", ["8080 → 80/tcp"], [], "healthy", 3 * HOUR, 2.4, 24, 128, 90, http(["GET / 200 4ms", "GET /assets/app.js 304 1ms", "GET /products/114 200 9ms", "GET /cart 200 6ms", "POST /api/cart 201 31ms"])],
  ["shop", "api", "shop/api:4.2.1", "node dist/server.js", ["3000 → 3000/tcp"], [], "healthy", 3 * HOUR, 31, 312, 512, 140, [["info", "request completed method=GET path=/v1/products status=200 ms=14"], ["info", "request completed method=POST path=/v1/cart status=201 ms=28"], ["debug", "cache hit key=product:114"], ["info", "request completed method=GET path=/v1/orders status=200 ms=41"], ["warn", "slow query table=orders ms=412"], ["info", "request completed method=GET path=/v1/search status=200 ms=66"]]],
  ["shop", "worker", "shop/api:4.2.1", "node dist/worker.js", [], [], "unhealthy", 3 * HOUR, 58, 451, 512, 35, [["info", "job started queue=mail id=88121"], ["info", "job done queue=mail id=88121 ms=204"], ["error", "job failed queue=invoices id=88122 reason=\"connect ETIMEDOUT smtp:587\""], ["warn", "retry in 30s queue=invoices id=88122 attempt=3"], ["info", "job started queue=images id=88123"]]],
  ["shop", "postgres", "postgres:16-alpine", "docker-entrypoint.sh postgres", ["5432 → 5432/tcp"], ["shop_pgdata"], "healthy", 6 * DAY, 12, 188, 1024, 60, [["info", "LOG: checkpoint starting: time"], ["info", "LOG: checkpoint complete: wrote 214 buffers (1.3%)"], ["info", "LOG: automatic vacuum of table \"shop.public.carts\""], ["error", "ERROR: duplicate key value violates unique constraint \"orders_ref_key\""]]],
  ["shop", "redis", "redis:7-alpine", "redis-server --appendonly yes", [], ["shop_redis"], "healthy", 6 * DAY, 3.1, 41, 256, 48, [["info", "* 100 changes in 300 seconds. Saving..."], ["info", "* Background saving started by pid 412"], ["info", "* Background saving terminated with success"]]],
  ["shop", "migrate", "shop/api:4.2.1", "node dist/migrate.js", [], [], "exit 0", 3 * HOUR, 0, 0, 512, 0, [["info", "applied 0052_order_refs.sql"], ["info", "applied 0053_cart_ttl.sql"], ["info", "database is up to date"]]],
  ["monitoring", "prometheus", "prom/prometheus:v3.1.0", "/bin/prometheus --config.file=/etc/prometheus/prometheus.yml", ["9090 → 9090/tcp"], ["monitoring_prom"], "up", 2 * DAY, 6.5, 268, 1024, 22, [["info", "level=info component=tsdb msg=\"Head GC completed\" duration=8.1ms"], ["info", "level=info component=tsdb msg=\"write block\" mint=1766534400000"], ["warn", "level=warn component=scrape msg=\"Error on ingesting samples\" target=worker"]]],
  ["monitoring", "grafana", "grafana/grafana:11.4.0", "/run.sh", ["3001 → 3000/tcp"], ["monitoring_grafana"], "up", 2 * DAY, 1.6, 96, 512, 9, [["info", "level=info logger=context msg=\"Request Completed\" path=/api/ds/query status=200"], ["info", "level=info logger=cleanup msg=\"Completed cleanup jobs\" duration=12ms"]]],
  ["monitoring", "loki", "grafana/loki:3.3.1", "/usr/bin/loki -config.file=/etc/loki/local-config.yaml", ["3100 → 3100/tcp"], [], "exit 1", 26 * 60, 0, 0, 512, 0, [["info", "level=info msg=\"Starting Loki\" version=3.3.1"], ["error", "level=error msg=\"error running loki\" err=\"mkdir /loki/rules: permission denied\""]]],
  [null, "registry", "registry:2", "/entrypoint.sh /etc/docker/registry/config.yml", ["5000 → 5000/tcp"], ["registry"], "up", 19 * DAY, 0.2, 18, 0, 2, [["info", "level=info msg=\"response completed\" http.request.method=GET http.response.status=200"]]],
  [null, "buildkit", "moby/buildkit:v0.18.2", "buildkitd --allow-insecure-entitlement=network.host", [], ["buildkit_state"], "exit 137", 4 * DAY, 0, 0, 0, 0, [["info", "level=info msg=\"found worker\""], ["warn", "level=warn msg=\"received terminated signal\""]]],
];

const IMAGES: Array<[string, string, number, string]> = [
  ["shop/web", "4.2.1", 48.2, "3 hours ago"], ["shop/web", "4.2.0", 48.1, "2 days ago"],
  ["shop/api", "4.2.1", 214, "3 hours ago"], ["shop/api", "4.2.0", 213, "2 days ago"],
  ["postgres", "16-alpine", 275, "5 weeks ago"], ["redis", "7-alpine", 41.4, "6 weeks ago"],
  ["prom/prometheus", "v3.1.0", 296, "7 weeks ago"], ["grafana/grafana", "11.4.0", 484, "2 weeks ago"],
  ["grafana/loki", "3.3.1", 78.9, "4 weeks ago"], ["registry", "2", 25.4, "14 months ago"],
  ["moby/buildkit", "v0.18.2", 214, "3 weeks ago"], ["node", "22-alpine", 161, "3 weeks ago"],
];

const START = Date.UTC(2026, 11, 24, 10, 14, 0);
const MIB = 1048576;

export function sample(wait: (ms: number) => Promise<void>): Source & { advance(seconds: number): void } {
  /** Seconds of the sample. It moves only with `advance`. */
  let now = 0;
  const items: Item[] = ROWS.map(([project, service, image, command, ports, mounts, state, age, cpu, memory, limit, traffic, log]) => {
    const exit = /^exit (\d+)/.exec(state);
    const name = project ? `${project}-${service}-1` : service;
    return {
      cpu, memory, limit: limit * MIB, traffic, age, since: 0, log,
      c: {
        id: hex(name), name, image, command, ports, mounts, project, service: project ? service : null,
        state: exit ? "exited" : "running", health: state === "healthy" || state === "unhealthy" ? state : null,
        status: "", exitCode: exit ? Number(exit[1]) : null,
        networks: [project ? `${project}_default` : "bridge"],
        created: new Date(START - age * 1000).toISOString().slice(0, 16).replace("T", " "),
      },
    };
  });
  const find = (id: string) => {
    const item = items.find((i) => i.c.id === id);
    if (!item) throw new Error(`No such container: ${id.slice(0, 12)}`);
    return item;
  };
  /** How long it is in this state. */
  const held = (i: Item) => i.age + now - i.since;
  const wave = (i: Item, t: number, name: string) => 0.72 + 0.32 * Math.sin(t / 17 + chance(i.c.id + name) * 6.3) + 0.5 * chance(`${i.c.id}${name}${t}`) ** 2;

  /** The lines of one container after `from` and up to `to`, `most` of them at most. */
  function lines(i: Item, from: number, to: number, most: number): LogLine[] {
    const out: LogLine[] = [];
    for (let s = Math.floor(to); s > from && out.length < most; s -= 1) {
      if (chance(`${i.c.id}l${s}`) > 0.55) continue;
      const [level, text] = i.log[Math.floor(chance(`${i.c.id}w${s}`) * i.log.length)]!;
      out.push({ stamp: stamp(s), time: time(s), level, text });
    }
    return out.reverse();
  }
  /** The log that is open, up to where it was read. */
  let open: { i: Item; at: number; more(lines: LogLine[]): void } | null = null;

  function status(i: Item): string {
    const time = ago(held(i));
    if (i.c.state !== "running") return `Exited (${i.c.exitCode}) ${time} ago`;
    return `Up ${time}${i.c.health ? ` (${i.c.health === "starting" ? "health: starting" : i.c.health})` : ""}`;
  }

  return {
    kind: "sample",
    advance(seconds) {
      now += seconds;
      for (const i of items) if (i.c.health === "starting" && now - i.since > 6) i.c.health = "healthy";
      if (open?.i.c.state === "running") {
        const fresh = lines(open.i, Math.floor(open.at), now, 80);
        open.at = now;
        if (fresh.length) open.more(fresh);
      }
    },
    open: async () => "Sample data",
    containers: async () => items.map((i) => ({ ...i.c, status: status(i) })),
    images: async () => IMAGES.map(([repository, tag, mb, since]) => ({ id: hex(`${repository}:${tag}`).slice(0, 12), repository, tag, size: mb * 1e6, created: "", since })),
    usage: async () => items.filter((i) => i.c.state === "running").map((i): Usage => {
      const life = held(i), t = i.age + now;
      const moved = i.traffic * 1000 * (life + 8 * Math.sin(life / 11) + 3 * chance(`${i.c.id}n${t}`));
      return {
        id: i.c.id, cpu: Math.round(i.cpu * wave(i, t, "cpu") * 100) / 100,
        // Memory grows from nothing in the first half minute.
        memory: i.memory * MIB * (0.94 + 0.05 * wave(i, t, "mem")) * Math.min(1, 0.4 + life / 30),
        memoryLimit: i.limit || 7.66 * 1024 * MIB,
        netIn: moved, netOut: moved * (0.6 + chance(i.c.id) * 2), diskRead: i.memory * 2e5, diskWrite: i.traffic * 1100 * (life / 9),
        pids: 1 + Math.round(chance(i.c.id) * 28),
      };
    }),
    follow(id, most, more) {
      const i = find(id);
      const live = i.c.state === "running";
      const ends = live ? now : now - held(i);
      // A container that did one job has each of its lines once. A server writes for ever.
      const once = !live && i.traffic === 0;
      const past = once ? i.log.map(([level, text], n): LogLine => {
        const at = ends - (i.log.length - n);
        return { stamp: stamp(at), time: time(at), level, text };
      }) : lines(i, ends - (live ? held(i) : 60), ends, Math.min(most, 80));
      const mine = { i, at: now, more };
      if (live) open = mine;
      const first = Promise.resolve().then(() => more(past));
      return { stop() { if (open === mine) open = null; }, done: live ? new Promise(() => {}) : first };
    },
    async act(verb: Verb, id) {
      const i = find(id);
      await wait(verb === "restart" ? 1400 : 900);
      if (verb === "stop") { i.c.state = "exited"; i.c.exitCode = i.c.image.startsWith("shop/api") ? 143 : 0; }
      else { i.c.state = "running"; i.c.exitCode = null; if (i.c.health) i.c.health = "starting"; }
      if (verb !== "stop" && !i.cpu) { i.cpu = 4; i.memory = 60; i.traffic = 4; }
      i.age = 0;
      i.since = now;
    },
  };
}

const stamp = (s: number): string => new Date(START + s * 1000).toISOString();
const time = (s: number): string => stamp(s).slice(11, 19);
