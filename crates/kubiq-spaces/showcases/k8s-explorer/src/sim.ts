// A small seeded cluster. Pure: no `kubiq` import, no clock, no Math.random.
// `tick()` moves it on by one second. Scenarios: a crash loop, a rollout with surge and a node
// under memory pressure.

export type Phase = "Pending" | "ContainerCreating" | "Running" | "CrashLoopBackOff" | "Error" | "Terminating" | "Evicted";

export interface Pod {
  name: string; ns: string; app: string; node: string; rs: string; image: string;
  phase: Phase; ready: boolean; restarts: number; born: number; since: number; ip: string;
  cpu: number; cpuBase: number; mem: number; memBase: number; cpuLimit: number; memLimit: number;
  cpuHist: number[]; memHist: number[];
}
export interface Deployment {
  name: string; ns: string; desired: number; image: string; revision: number; rs: string;
  born: number; cpuLimit: number; memLimit: number; cpuBase: number; memBase: number; port: number;
}
export interface Node {
  name: string; role: string; version: string; cpuCap: number; memCap: number; born: number;
  cpu: number; mem: number; memPressure: boolean; cordoned: boolean;
}
export interface Service { name: string; ns: string; type: string; clusterIp: string; port: number; target: number; born: number; app: string }
export interface ConfigMap { name: string; ns: string; born: number; data: Record<string, string> }
export interface Event { id: number; at: number; type: "Normal" | "Warning"; reason: string; ns: string; object: string; message: string; count: number }
export interface LogLine { time: string; level: "debug" | "info" | "warn" | "error"; source: string; text: string }

export const NAMESPACES = ["shop", "payments", "platform", "observability"];
const HISTORY = 24;
const DAY = 86400;

export function rng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

export class Cluster {
  readonly name = "prod-eu-1";
  now = 0;
  nodes: Node[] = [];
  deployments: Deployment[] = [];
  pods: Pod[] = [];
  services: Service[] = [];
  configMaps: ConfigMap[] = [];
  events: Event[] = [];
  private rnd: () => number;
  private eventId = 0;
  private logs = new Map<string, LogLine[]>();
  /** Clock of the log and the event times, in seconds after midnight. */
  private clock0 = 10 * 3600 + 14 * 60;

  constructor(seed = 7) {
    this.rnd = rng(seed);
    this.build();
    for (let i = 0; i < HISTORY; i++) this.tick();
  }

  // ── building ──────────────────────────────────────────────────────────────

  private hex(n: number): string {
    let s = "";
    for (let i = 0; i < n; i++) s += "bcdfghjklmnpqrstvwxz2456789"[Math.floor(this.rnd() * 27)];
    return s;
  }
  private between(a: number, b: number): number { return a + this.rnd() * (b - a); }

  private build(): void {
    this.nodes = [
      { name: "node-a", role: "control-plane", cpuCap: 4000, memCap: 16384 },
      { name: "node-b", role: "worker", cpuCap: 8000, memCap: 32768 },
      { name: "node-c", role: "worker", cpuCap: 8000, memCap: 32768 },
      { name: "node-d", role: "worker", cpuCap: 8000, memCap: 32768 },
    ].map((n) => ({ ...n, version: "v1.31.4", born: -(64 * DAY), cpu: 0, mem: 0, memPressure: false, cordoned: false }));

    const d = (ns: string, name: string, desired: number, tag: string, cpuBase: number, memBase: number, memLimit: number, days: number, port = 8080): Deployment => ({
      name, ns, desired, image: `registry.acme.io/${ns}/${name}:${tag}`, revision: 1, rs: this.hex(5),
      born: -(days * DAY + Math.floor(this.rnd() * 20000)), cpuLimit: 500, memLimit, cpuBase, memBase, port,
    });
    this.deployments = [
      d("shop", "api-gateway", 3, "2.14.0", 180, 210, 512, 41),
      d("shop", "catalog", 3, "1.9.3", 120, 260, 512, 23),
      d("shop", "cart", 2, "3.2.1", 90, 140, 512, 12),
      d("shop", "checkout", 4, "5.8.0", 210, 300, 512, 6),
      d("shop", "search", 2, "0.42.7", 260, 620, 1024, 31),
      d("payments", "payments-api", 3, "4.1.2", 150, 240, 512, 18),
      d("payments", "payments-worker", 2, "4.1.2", 80, 190, 512, 18, 9090),
      d("platform", "ingress-nginx", 2, "1.11.2", 130, 180, 512, 58, 443),
      d("platform", "coredns", 2, "1.12.0", 30, 70, 256, 64, 53),
      d("observability", "prometheus", 1, "3.1.0", 340, 1500, 2048, 47, 9090),
      d("observability", "grafana", 1, "11.4.0", 80, 220, 512, 47, 3000),
      d("observability", "loki", 2, "3.3.2", 190, 540, 1024, 47, 3100),
    ];
    for (const dep of this.deployments) {
      for (let i = 0; i < dep.desired; i++) {
        const age = [0.2, 1, 3, 9][Math.floor(this.rnd() * 4)] * DAY * this.between(0.3, 1);
        const pod = this.makePod(dep, -Math.floor(age));
        pod.phase = "Running";
        pod.ready = true;
        pod.restarts = this.rnd() < 0.18 ? 1 : 0;
      }
    }
    const crash = this.pods.find((p) => p.app === "payments-worker")!;
    crash.restarts = 17;
    crash.phase = "CrashLoopBackOff";
    crash.ready = false;
    const boot: Array<[number, LogLine["level"], string]> = [
      [48, "info", "worker starting, version 4.1.2"],
      [47, "info", "reading config from /etc/payments"],
      [46, "warn", "secret payments-provider is empty"],
      [45, "error", "panic: provider client: missing credential STRIPE_KEY"],
      [45, "error", "  at provider.New (provider/client.go:41)"],
      [44, "error", "exit status 2"],
      [44, "warn", "back-off 40s before the next start"],
    ];
    this.logs.set(crash.name, boot.map(([ago, level, text]) => ({ time: this.time(-ago), level, source: crash.app, text })));

    for (const dep of this.deployments) {
      this.services.push({
        name: dep.name, ns: dep.ns, app: dep.name, born: dep.born,
        type: dep.name === "ingress-nginx" ? "LoadBalancer" : dep.name === "grafana" ? "NodePort" : "ClusterIP",
        clusterIp: `10.96.${Math.floor(this.rnd() * 200) + 10}.${Math.floor(this.rnd() * 240) + 5}`,
        port: dep.port === 8080 ? 80 : dep.port, target: dep.port,
      });
    }
    const cm = (ns: string, name: string, data: Record<string, string>) => this.configMaps.push({ ns, name, data, born: -Math.floor(this.between(3, 50) * DAY) });
    cm("shop", "checkout-config", { LOG_LEVEL: "info", PAYMENT_TIMEOUT_MS: "2000", CART_URL: "http://cart.shop.svc", RETRIES: "3" });
    cm("shop", "catalog-config", { CACHE_TTL_S: "300", PAGE_SIZE: "48" });
    cm("shop", "feature-flags", { new_checkout: "true", recommendations: "false", gift_cards: "true" });
    cm("payments", "payments-config", { PROVIDER: "stripe", WEBHOOK_PATH: "/hooks/provider", QUEUE: "payments.jobs" });
    cm("platform", "ingress-nginx-controller", { "proxy-body-size": "8m", "use-gzip": "true", "ssl-protocols": "TLSv1.2 TLSv1.3" });
    cm("platform", "coredns", { Corefile: ".:53 {\n  errors\n  health\n  kubernetes cluster.local\n  cache 30\n}" });
    cm("observability", "prometheus-rules", { "latency.yaml": "alert: HighLatency\nexpr: p95 > 0.4\nfor: 5m" });
    this.event("Warning", "BackOff", "payments", `pod/${crash.name}`, "Back-off restarting failed container", 96);
    this.event("Normal", "ScalingReplicaSet", "shop", "deployment/catalog", "Scaled up replica set to 3", 1);
    this.event("Normal", "Pulled", "shop", `pod/${this.pods.find((p) => p.app === "cart")!.name}`, "Container image already present on machine", 1);
  }

  private makePod(dep: Deployment, born: number): Pod {
    const nodes = this.nodes.filter((n) => !n.cordoned && !n.memPressure);
    const load = (n: Node) => this.pods.filter((p) => p.node === n.name).length;
    const node = [...nodes].sort((a, b) => load(a) - load(b) || a.name.localeCompare(b.name))[0] ?? this.nodes[1];
    const pod: Pod = {
      name: `${dep.name}-${dep.rs}-${this.hex(5)}`, ns: dep.ns, app: dep.name, rs: dep.rs, image: dep.image, node: node.name,
      phase: "Pending", ready: false, restarts: 0, born, since: this.now,
      ip: `10.244.${this.nodes.indexOf(node)}.${Math.floor(this.rnd() * 250) + 2}`,
      cpu: 0, cpuBase: dep.cpuBase * this.between(0.75, 1.25), mem: 0, memBase: dep.memBase * this.between(0.85, 1.15),
      cpuLimit: dep.cpuLimit, memLimit: dep.memLimit, cpuHist: [], memHist: [],
    };
    this.pods.push(pod);
    return pod;
  }

  // ── time ──────────────────────────────────────────────────────────────────

  time(at = this.now): string {
    const s = ((this.clock0 + at) % DAY + DAY) % DAY;
    const two = (n: number) => String(n).padStart(2, "0");
    return `${two(Math.floor(s / 3600))}:${two(Math.floor((s % 3600) / 60))}:${two(s % 60)}`;
  }

  private event(type: Event["type"], reason: string, ns: string, object: string, message: string, count = 1): void {
    const old = this.events.find((e) => e.reason === reason && e.object === object);
    if (old) {
      old.count += count;
      old.at = this.now;
      old.message = message;
      return;
    }
    this.events.push({ id: ++this.eventId, at: this.now, type, reason, ns, object, message, count });
    if (this.events.length > 60) this.events.sort((a, b) => a.at - b.at).shift();
  }

  private to(pod: Pod, phase: Phase): void {
    pod.phase = phase;
    pod.since = this.now;
    pod.ready = phase === "Running";
  }

  tick(): void {
    this.now++;
    this.scenarios();
    for (const pod of [...this.pods]) this.step(pod);
    this.reconcile();
    this.measure();
    this.writeLogs();
  }

  /** One pod moves through its life. */
  private step(pod: Pod): void {
    const held = this.now - pod.since;
    const path = `pod/${pod.name}`;
    const crashing = pod.app === "payments-worker" && pod.restarts >= 10;
    if (pod.phase === "Pending" && held >= 2) {
      this.to(pod, "ContainerCreating");
      this.event("Normal", "Scheduled", pod.ns, path, `Successfully assigned ${pod.ns}/${pod.name} to ${pod.node}`);
    } else if (pod.phase === "ContainerCreating" && held >= 3) {
      this.to(pod, "Running");
      this.event("Normal", "Started", pod.ns, path, `Started container ${pod.app}`);
    } else if (pod.phase === "Terminating" && held >= 4) {
      this.pods.splice(this.pods.indexOf(pod), 1);
      this.logs.delete(pod.name);
    } else if (pod.phase === "Evicted" && held >= 20) {
      this.pods.splice(this.pods.indexOf(pod), 1);
    } else if (crashing && pod.phase === "Running" && held >= 4) {
      this.to(pod, "Error");
      this.line(pod, "error", "panic: provider client: missing credential STRIPE_KEY");
    } else if (crashing && pod.phase === "Error" && held >= 2) {
      this.to(pod, "CrashLoopBackOff");
      this.event("Warning", "BackOff", pod.ns, path, "Back-off restarting failed container", 1);
    } else if (crashing && pod.phase === "CrashLoopBackOff" && held >= 18) {
      pod.restarts++;
      this.to(pod, "Running");
      pod.ready = false;
      this.line(pod, "info", "worker starting, version 4.1.2");
    }
  }

  private scenarios(): void {
    const t = this.now - HISTORY;
    if (t > 0 && (t === 6 || t % 90 === 0)) this.rollout("shop", "checkout", "5.9." + Math.floor(t / 90));
    const node = this.nodes[2];
    const phase = t > 0 ? t % 75 : -1;
    if (phase === 14 && !node.memPressure) {
      node.memPressure = true;
      this.event("Warning", "NodeHasMemoryPressure", "default", "node/node-c", "Node node-c has memory pressure");
    }
    if (phase === 22) {
      const victim = this.pods.filter((p) => p.node === node.name && p.phase === "Running").sort((a, b) => b.mem - a.mem)[0];
      if (victim) {
        this.to(victim, "Evicted");
        this.event("Warning", "Evicted", victim.ns, `pod/${victim.name}`, "The node was low on resource: memory");
      }
    }
    if (phase === 44 && node.memPressure) {
      node.memPressure = false;
      this.event("Normal", "NodeHasSufficientMemory", "default", "node/node-c", "Node node-c has sufficient memory again");
    }
  }

  private reconcile(): void {
    for (const dep of this.deployments) {
      const all = this.pods.filter((p) => p.app === dep.name && p.phase !== "Terminating" && p.phase !== "Evicted");
      const fresh = all.filter((p) => p.rs === dep.rs);
      const old = all.filter((p) => p.rs !== dep.rs);
      const surge = old.length ? 1 : 0;
      // New pods of the current revision, one above the wish while old ones remain.
      if (fresh.length < dep.desired && all.length < dep.desired + surge) {
        const n = old.length ? 1 : dep.desired - all.length;
        for (let i = 0; i < n; i++) this.makePod(dep, this.now);
      }
      // One old pod leaves for each new pod that is ready.
      const ready = all.filter((p) => p.ready).length;
      if (old.length && ready >= dep.desired) this.terminate(old[0]);
      // Too many: the newest leave first.
      if (!old.length && all.length > dep.desired) {
        for (const p of [...all].sort((a, b) => b.born - a.born).slice(0, all.length - dep.desired)) this.terminate(p);
      }
    }
  }

  private terminate(pod: Pod): void {
    if (pod.phase === "Terminating") return;
    this.to(pod, "Terminating");
    this.event("Normal", "Killing", pod.ns, `pod/${pod.name}`, `Stopping container ${pod.app}`);
    this.line(pod, "info", "received SIGTERM, draining connections");
  }

  private measure(): void {
    const wobble = (now: number, base: number, part: number) => {
      const next = now + (base - now) * 0.25 + (this.rnd() - 0.5) * base * part;
      return Math.max(base * 0.2, next);
    };
    for (const p of this.pods) {
      const live = p.phase === "Running" && p.ready;
      p.cpu = live ? Math.min(p.cpuLimit, wobble(p.cpu || p.cpuBase, p.cpuBase, 0.5)) : 0;
      p.mem = live ? Math.min(p.memLimit, wobble(p.mem || p.memBase, p.memBase, 0.08)) : 0;
      p.cpuHist.push(Math.round(p.cpu));
      p.memHist.push(Math.round(p.mem));
      if (p.cpuHist.length > HISTORY) p.cpuHist.shift();
      if (p.memHist.length > HISTORY) p.memHist.shift();
    }
    this.nodes.forEach((n, i) => {
      const mine = this.pods.filter((p) => p.node === n.name);
      const cpu = mine.reduce((a, p) => a + p.cpu, 0) + [520, 610, 700, 480][i];
      let mem = mine.reduce((a, p) => a + p.mem, 0) + [5200, 11800, 14200, 9100][i];
      if (n.memPressure) mem = n.memCap * (0.93 + this.rnd() * 0.02);
      n.cpu = wobble(n.cpu || cpu, cpu, 0.12);
      n.mem = Math.min(n.memCap * 0.97, n.mem ? n.mem + (mem - n.mem) * 0.4 : mem);
    });
  }

  // ── logs ──────────────────────────────────────────────────────────────────

  private line(pod: Pod, level: LogLine["level"], text: string): void {
    let list = this.logs.get(pod.name);
    if (!list) this.logs.set(pod.name, (list = []));
    list.push({ time: this.time(), level, source: pod.app, text });
    if (list.length > 120) list.shift();
  }

  private message(app: string): [LogLine["level"], string] {
    const id = 48000 + Math.floor(this.rnd() * 999);
    const ms = 4 + Math.floor(this.rnd() * 90);
    const r = this.rnd();
    const table: Record<string, string[]> = {
      "api-gateway": [`GET /api/products 200 ${ms}ms`, `POST /api/cart 201 ${ms}ms`, `GET /api/search?q=lamp 200 ${ms}ms`],
      catalog: [`cache hit for product ${id}`, `rendered 48 products in ${ms} ms`, `refreshed price list`],
      cart: [`cart ${id} updated`, `session restored for cart ${id}`],
      checkout: [`order ${id} accepted`, `reserved 3 lines in ${ms} ms`, `payment intent created for order ${id}`],
      search: [`query "lamp" took ${ms} ms, 212 hits`, `index segment merged`],
      "payments-api": [`charge ch_${id} captured`, `webhook verified in ${ms} ms`],
      "ingress-nginx": [`10.244.0.1 "GET / HTTP/2.0" 200 ${ms * 13}`, `certificate for shop.acme.io is valid`],
      coredns: [`[INFO] A? cart.shop.svc.cluster.local. NOERROR`, `reload complete`],
      prometheus: [`compaction finished in ${ms} ms`, `scraped 214 targets`],
      grafana: [`request completed path=/api/ds/query status=200 ${ms}ms`],
      loki: [`flushing stream, chunks=${ms}`, `query executed in ${ms} ms`],
    };
    const list = table[app] ?? ["heartbeat ok"];
    const text = list[Math.floor(this.rnd() * list.length)];
    if (r > 0.95) return ["warn", app === "payments-api" ? `provider answered in 2.4 s, over the 2 s limit` : `slow request: ${ms * 20} ms`];
    if (r > 0.9) return ["debug", `gc pause ${(ms / 20).toFixed(1)} ms`];
    return ["info", text];
  }

  private writeLogs(): void {
    for (const p of this.pods) {
      if (p.phase !== "Running" || !p.ready) continue;
      if (this.rnd() < 0.55) this.line(p, ...this.message(p.app));
    }
  }

  log(name: string): LogLine[] {
    const pod = this.pods.find((p) => p.name === name);
    if (!pod) return [];
    let list = this.logs.get(name);
    if (!list) this.logs.set(name, (list = []));
    return list;
  }

  // ── actions ───────────────────────────────────────────────────────────────

  deletePod(name: string): void {
    const pod = this.pods.find((p) => p.name === name);
    if (pod) this.terminate(pod);
  }

  restartPod(name: string): void {
    const pod = this.pods.find((p) => p.name === name);
    if (!pod) return;
    pod.restarts++;
    this.to(pod, "ContainerCreating");
    this.event("Normal", "Killing", pod.ns, `pod/${name}`, `Container ${pod.app} will be restarted`);
    this.line(pod, "info", "restart requested by operator");
  }

  scale(name: string, desired: number): void {
    const dep = this.deployments.find((d) => d.name === name);
    if (!dep) return;
    const next = Math.max(0, Math.min(12, Math.round(desired)));
    if (next === dep.desired) return;
    this.event("Normal", "ScalingReplicaSet", dep.ns, `deployment/${name}`, `Scaled ${next > dep.desired ? "up" : "down"} replica set to ${next}`);
    dep.desired = next;
    this.reconcile();
  }

  rollout(ns: string, name: string, tag?: string): void {
    const dep = this.deployments.find((d) => d.ns === ns && d.name === name);
    if (!dep) return;
    dep.revision++;
    dep.rs = this.hex(5);
    if (tag) dep.image = dep.image.replace(/:[^:]+$/, `:${tag}`);
    this.event("Normal", "ScalingReplicaSet", ns, `deployment/${name}`, `Rolling out revision ${dep.revision}: ${dep.image.split("/").pop()}`);
  }

  setCordon(name: string, on: boolean): void {
    const node = this.nodes.find((n) => n.name === name);
    if (!node) return;
    node.cordoned = on;
    this.event("Normal", on ? "NodeNotSchedulable" : "NodeSchedulable", "default", `node/${name}`, `Node ${name} is now ${on ? "not " : ""}schedulable`);
  }

  // ── questions ─────────────────────────────────────────────────────────────

  podsOf(dep: Deployment): Pod[] {
    return this.pods.filter((p) => p.app === dep.name && p.phase !== "Terminating" && p.phase !== "Evicted");
  }
  healthy(p: Pod): boolean {
    return (p.phase === "Running" && p.ready) || p.phase === "Terminating" || p.phase === "ContainerCreating" || p.phase === "Pending";
  }
}
