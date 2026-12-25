// The data: one invented monorepo with 68 packages. No `kubiq` import. The seed is fixed.

export type Area = "apps" | "services" | "libs" | "tools";
export type Measure = "size" | "build" | "coverage" | "commits" | "dependants";

export interface Module { name: string; share: number }
export interface Package {
  id: string; area: Area; team: string;
  /** Source in kB, build in seconds, coverage in percent, commits in the last 90 days. */
  size: number; build: number; coverage: number; commits: number;
  /** How many packages use it directly. */
  dependants: number;
  deps: string[];
  modules: Module[];
}

export const AREAS: Array<{ id: Area; title: string }> = [
  { id: "apps", title: "Apps" }, { id: "services", title: "Services" },
  { id: "libs", title: "Libraries" }, { id: "tools", title: "Tooling" },
];

export const MEASURES: Array<{ id: Measure; title: string; unit: string }> = [
  { id: "size", title: "Source size", unit: "kB" },
  { id: "build", title: "Build time", unit: "s" },
  { id: "coverage", title: "Test coverage", unit: "%" },
  { id: "commits", title: "Commits in 90 days", unit: "" },
  { id: "dependants", title: "Dependants", unit: "" },
];

/** Name, a typical size in kB, and what it uses. */
const LIST: Record<Area, string> = {
  apps: `
    web-store 1900 ui-kit forms i18n http-client api-types feature-flags images money
    web-admin 1450 ui-kit forms charts http-client api-types feature-flags dates
    mobile-ios 1700 theme icons i18n api-types feature-flags images
    mobile-android 1620 theme icons i18n api-types feature-flags images
    partner-portal 760 ui-kit forms charts http-client api-types dates
    courier-app 690 ui-kit geo http-client api-types i18n
    kiosk 340 ui-kit http-client api-types money
    call-centre 520 ui-kit forms http-client api-types dates
    docs-site 280 ui-kit icons doc-gen
    status-page 120 ui-kit charts http-client`,
  services: `
    gateway 610 http-client logger metrics tracing config auth api-types cache
    auth 480 crypto db logger metrics config errors cache
    catalog 720 db cache search logger metrics config events api-types images
    search 560 cache queue logger metrics config events
    cart 310 db cache pricing logger metrics config money api-types
    checkout 640 cart payments inventory tax fraud logger tracing config money events
    payments 830 db crypto ledger logger metrics tracing config money errors queue
    pricing 420 db promo logger config money cache
    promo 260 db logger config money dates
    inventory 470 db queue logger metrics config events
    shipping 540 db geo queue logger metrics config events dates
    tracking 230 db geo logger config events dates
    returns 290 db shipping payments logger config events
    notifications 350 queue email logger metrics config events i18n
    email 180 queue logger config i18n
    media 390 images queue logger metrics config
    reviews 210 db auth logger config events
    recommend 580 catalog cache queue logger metrics config
    fraud 440 db cache queue logger metrics tracing config
    ledger 510 db logger config money errors events
    tax 270 db logger config money geo
    webhooks 190 queue crypto http-client logger config events`,
  libs: `
    ui-kit 980 theme icons
    icons 410
    theme 95
    forms 330 ui-kit validation i18n
    charts 450 theme dates
    i18n 170 dates
    http-client 140 errors logger api-types
    api-types 260
    logger 60 config
    metrics 75 config
    tracing 110 config logger
    config 50 validation
    errors 30
    money 55 errors
    dates 70
    validation 130 errors
    crypto 160 errors
    cache 120 metrics logger config
    queue 190 metrics logger tracing config
    db 370 metrics logger tracing config errors
    feature-flags 90 config http-client
    events 150 queue api-types
    geo 210 errors
    images 240 cache
    test-kit 180 logger config db
    result 20 errors`,
  tools: `
    build-cli 390 config logger ci-cache
    lint-rules 150
    codegen 310 api-types config
    release-bot 170 build-cli http-client logger
    ci-cache 130 logger config
    bundler-preset 110 config
    storybook 200 ui-kit bundler-preset
    load-test 160 http-client metrics test-kit
    seed-data 240 db money test-kit
    doc-gen 220 api-types codegen`,
};

const PARTS: Record<Area, string[]> = {
  apps: ["routes", "views", "state", "api", "hooks", "assets", "locale"],
  services: ["handlers", "model", "store", "jobs", "schema", "policy", "client"],
  libs: ["core", "types", "adapters", "util", "react", "internal"],
  tools: ["cli", "tasks", "templates", "config", "report"],
};

const TEAMS: Record<Area, string[]> = {
  apps: ["Storefront", "Mobile", "Partners"], services: ["Orders", "Payments", "Catalog", "Logistics"],
  libs: ["Platform", "Design"], tools: ["Platform", "Developer tools"],
};

/** A small generator with a seed (mulberry32), so that two runs draw the same picture. */
function random(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

export function makeRepo(seed: number): Package[] {
  const next = random(seed);
  /** Near a normal distribution, mean 0, about -1 to 1. */
  const noise = () => (next() + next() + next() - 1.5) / 1.5;
  const pick = <T>(list: T[]): T => list[Math.floor(next() * list.length)]!;
  const out: Package[] = [];
  for (const { id: area } of AREAS) {
    for (const line of LIST[area].trim().split("\n")) {
      const [id, typical, ...deps] = line.trim().split(/\s+/) as [string, string, ...string[]];
      const size = Math.round(Number(typical) * (1 + noise() * 0.12));
      // A build takes longer with more source and more dependencies. Apps also bundle and sign.
      const slow = area === "apps" ? 1.7 : area === "tools" ? 0.8 : 1;
      const build = Math.round((1.5 + size ** 0.72 * 0.22 * slow + deps.length * 0.9) * (1 + noise() * 0.45) * 10) / 10;
      const cover = { apps: 58, services: 74, libs: 87, tools: 52 }[area];
      const coverage = Math.round(Math.max(12, Math.min(99, cover + noise() * 22 - (size > 700 ? 7 : 0))));
      const commits = Math.max(1, Math.round((size ** 0.62 * 0.9 + 4) * (1 + noise() * 0.8)));
      const names = [...PARTS[area]];
      const count = Math.min(names.length, 3 + Math.floor(next() * 3));
      const weights = Array.from({ length: count }, () => 0.25 + next());
      const sum = weights.reduce((a, b) => a + b, 0);
      const modules = weights.map((w) => ({ name: names.splice(Math.floor(next() * names.length), 1)[0]!, share: w / sum }));
      out.push({ id, area, team: pick(TEAMS[area]), size, build, coverage, commits, dependants: 0, deps, modules });
    }
  }
  const byId = new Map(out.map((p) => [p.id, p]));
  for (const p of out) {
    for (const d of p.deps) {
      const target = byId.get(d);
      if (!target) throw new Error(`${p.id} uses ${d}, and there is no such package.`);
      target.dependants += 1;
    }
  }
  return out;
}

export interface Totals { packages: number; size: number; build: number; coverage: number }

/** Coverage is the mean, weighted by size. */
export function totals(list: Package[]): Totals {
  const size = list.reduce((a, p) => a + p.size, 0);
  return {
    packages: list.length,
    size,
    build: list.reduce((a, p) => a + p.build, 0),
    coverage: size ? list.reduce((a, p) => a + p.coverage * p.size, 0) / size : 0,
  };
}

/** `19.8 MB`, `420 kB`. */
export const bytes = (kb: number): string => (kb >= 1000 ? `${(kb / 1000).toFixed(1)} MB` : `${Math.round(kb)} kB`);

/** `6m 12s`, `9.4 s`. */
export const seconds = (s: number): string => {
  // Round first, so that no part of the text can be 60.
  if (s < 59.95) return `${s.toFixed(1)} s`;
  const whole = Math.round(s);
  return `${Math.floor(whole / 60)}m ${String(whole % 60).padStart(2, "0")}s`;
};
