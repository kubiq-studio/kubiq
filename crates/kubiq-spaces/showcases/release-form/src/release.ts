// The rules of the form: what each step holds, when a field shows, what is wrong. No `kubiq` import.

export interface Draft {
  service: string; version: string; kind: string; notes: string;
  env: string; regions: string[]; strategy: string; canary: number; window: string;
  start: string; when: string; pauseAlerts: boolean;
  approver: string; reason: string; tests: boolean; rollback: boolean;
  confirm: string;
}
export type Field = keyof Draft;
export type Problems = Partial<Record<Field, string>>;

export interface Service { id: string; live: string; owner: string; replicas: number; database: boolean; people: string[] }
export const SERVICES: Service[] = [
  { id: "payments-api", live: "2.3.4", owner: "Payments", replicas: 12, database: true, people: ["Mara Lind", "Tomás Rey"] },
  { id: "catalog", live: "5.11.0", owner: "Shop", replicas: 8, database: false, people: ["Ines Koh", "Jon Aske"] },
  { id: "search", live: "1.42.7", owner: "Discovery", replicas: 20, database: false, people: ["Priya Nair"] },
  { id: "web", live: "2026.51.2", owner: "Shop", replicas: 6, database: false, people: ["Ines Koh", "Lars Holm"] },
];
export const REGIONS = [
  { value: "eu", label: "Europe (Frankfurt)" }, { value: "us", label: "United States (Ohio)" }, { value: "ap", label: "Asia (Tokyo)" },
];
/** The day of the simulation: the 25th of December 2026. */
export const NOW = "2026-12-25T10:00";
export const FREEZE = { from: "2026-12-24T18:00", to: "2027-01-04T08:00", text: "24 December 18:00 to 4 January 08:00" };

export const EMPTY: Draft = {
  service: "payments-api", version: "", kind: "minor", notes: "",
  env: "staging", regions: ["eu"], strategy: "rolling", canary: 10, window: "30",
  start: "now", when: "", pauseAlerts: true,
  approver: "", reason: "", tests: false, rollback: false,
  confirm: "",
};

export const STEPS = [
  { id: "what", title: "What", about: "The service and its new version." },
  { id: "where", title: "Where", about: "The environment and the way the new version takes over." },
  { id: "when", title: "When", about: "The start, and who may say yes." },
  { id: "review", title: "Review", about: "Read it once more. Nothing has started yet." },
] as const;
export const FIELDS: Field[][] = [["version", "notes"], ["regions"], ["when", "approver", "reason", "tests", "rollback"], ["confirm"]];

export const service = (d: Draft): Service => SERVICES.find((s) => s.id === d.service) ?? SERVICES[0]!;
export const production = (d: Draft): boolean => d.env === "production";
export const inFreeze = (d: Draft): boolean => {
  const at = d.start === "now" ? NOW : d.when;
  return production(d) && at !== "" && at >= FREEZE.from && at < FREEZE.to;
};

function parts(version: string): number[] | null {
  const m = /^(\d+)\.(\d+)\.(\d+)$/.exec(version);
  return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : null;
}

/** The next version of each kind, to fill the field with one press. */
export function suggest(d: Draft): string {
  const [a = 0, b = 0, c = 0] = parts(service(d).live) ?? [];
  return d.kind === "major" ? `${a + 1}.0.0` : d.kind === "minor" ? `${a}.${b + 1}.0` : `${a}.${b}.${c + 1}`;
}

/** What is wrong now. A sentence says what to do, not only what is false. */
export function problems(d: Draft): Problems {
  const out: Problems = {};
  const live = service(d).live;
  const version = d.version.trim();
  const now = parts(version);
  const old = parts(live)!;
  if (!version) out.version = `Write a version, for example ${suggest(d)}.`;
  else if (!now) out.version = "Use three numbers with dots, for example 2.4.0.";
  else {
    const i = now.findIndex((n, k) => n !== old[k]);
    if (i < 0) out.version = `${live} is live already. Choose a higher version.`;
    else if (now[i]! < old[i]!) out.version = `${version} is older than ${live}, which is live. Choose a higher version.`;
    else if (["major", "minor", "patch"][i] !== d.kind) out.version = `From ${live} to ${version} is a ${["major", "minor", "patch"][i]} change. Change the kind or the version.`;
  }
  if (d.notes.trim().length < 20) out.notes = `Say in one sentence what changes. ${20 - d.notes.trim().length} more characters.`;
  if (!d.regions.length) out.regions = "Choose at least one region.";
  if (d.start === "later") {
    if (!d.when) out.when = "Choose a day and a time.";
    else if (d.when <= NOW) out.when = "This time is over. Choose a later one.";
  }
  if (production(d)) {
    if (!d.approver) out.approver = `Choose who approves. Production needs a second person from ${service(d).owner}.`;
    if (inFreeze(d) && d.reason.trim().length < 15) out.reason = "Production is frozen at that time. Write why this cannot wait.";
    if (!d.tests) out.tests = "Confirm that the tests passed on staging.";
    if (service(d).database && !d.rollback) out.rollback = "This service has a database. Confirm that the migration can go back.";
    if (d.confirm.trim() !== d.service) out.confirm = `Write ${d.service} to confirm.`;
  }
  return out;
}

/** The first problem of a step, or none. */
export const stepProblems = (d: Draft, step: number): Problems => {
  const all = problems(d);
  return Object.fromEntries(FIELDS[step]!.filter((f) => all[f]).map((f) => [f, all[f]]));
};

export const strategyText = (d: Draft): string =>
  d.strategy === "canary" ? `Canary: ${d.canary} % for ${d.window} minutes, then all`
    : d.strategy === "blue-green" ? "Blue and green: all at one moment" : "Rolling: a quarter of the pods at a time";

const stamp = (iso: string) => iso.replace("T", " at ");
export const startText = (d: Draft): string => (d.start === "now" ? "As soon as you confirm" : d.when ? stamp(d.when) : "No time yet");

// ── the run ──────────────────────────────────────────────────────────────────

export interface Line { time: string; level: "info" | "warn" | "error"; source: string; text: string }
export interface Task { id: string; title: string; detail: string; lines: Array<[Line["level"], string]> }

/** What the release does, from the answers. */
export function tasks(d: Draft): Task[] {
  const s = service(d);
  const v = d.version;
  const out: Task[] = [
    { id: "check", title: "Check the image", detail: `${s.id}:${v}`, lines: [["info", `pull registry.local/${s.id}:${v}`], ["info", "signature is good, key 7F3A"], ["info", "0 critical findings"]] },
  ];
  if (s.database) out.push({ id: "migrate", title: "Migrate the database", detail: "2 migrations", lines: [["info", "0142_add_ledger_index.sql, 3.1 s"], ["info", "0143_settlement_state.sql, 0.4 s"]] });
  for (const id of d.regions) {
    const region = REGIONS.find((r) => r.value === id)!.label;
    const lines: Task["lines"] = d.strategy === "canary"
      ? [["info", `canary gets ${d.canary} % of the traffic`], ["warn", "p95 is 214 ms, was 190 ms. Limit 300 ms"], ["info", `${d.window} minutes with no alert`], ["info", "all traffic goes to the new version"]]
      : d.strategy === "blue-green"
        ? [["info", `${s.replicas} green pods are ready`], ["info", "traffic goes to green"], ["info", "blue stays for one hour"]]
        : [1, 2, 3, 4].map((q) => ["info", `${Math.ceil((s.replicas * q) / 4)} of ${s.replicas} pods run ${v}`] as [Line["level"], string]);
    out.push({ id: `roll-${id}`, title: `Release to ${region.split(" (")[0]}`, detail: region, lines });
  }
  out.push({ id: "verify", title: "Verify", detail: "Health and error rate", lines: [["info", "health 200 from all pods"], ["info", "error rate 0.11 %, was 0.12 %"]] });
  return out;
}
