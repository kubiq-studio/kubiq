// Runs each showcase with its metrics on, prints a table, and compares it with `showcases/stats.json`.
//
//   node _tools/stats-check.mjs --cli <spaces-cli> [name ...] [--write] [--runs 3] [--for 5000]
//
// It fails when a showcase uses clearly more than its saved values. `--write` saves the new ones.
// Each value is the best of the runs, because a busy machine only adds. Processor time depends on the
// machine and on the build, so its margin is wide. The heap does not, so its margin is narrow.
import { spawn } from "node:child_process";
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { delimiter, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../showcases");
const file = join(root, "stats.json");

/** Fails over `saved * times + plus`. The second number keeps a small value from failing on noise. */
const LIMITS = {
  cpuMs: { times: 2, plus: 150, label: "processor", unit: "ms" },
  p95Ms: { times: 2.5, plus: 20, label: "step p95", unit: "ms" },
  heapMb: { times: 1.3, plus: 0.5, label: "heap", unit: "MB" },
  rssMb: { times: 1.4, plus: 8, label: "process", unit: "MB" },
  messages: { times: 1.5, plus: 10, label: "messages", unit: "" },
  pageHeapMb: { times: 1.5, plus: 2, label: "page heap", unit: "MB" },
  pageNodes: { times: 1.5, plus: 200, label: "page nodes", unit: "" },
};

const args = process.argv.slice(2);
const take = (name, other) => {
  const at = args.indexOf(name);
  return at < 0 ? other : args.splice(at, 2)[1];
};
const cli = take("--cli");
const runs = Number(take("--runs", 3));
const time = Number(take("--for", 5000));
const write = args.includes("--write");
const names = args.filter((a) => !a.startsWith("--"));
if (!cli || !(runs > 0) || !(time > 0)) {
  console.error("usage: stats-check.mjs --cli <spaces-cli> [name ...] [--write] [--runs N] [--for MS]");
  process.exit(2);
}

const round = (v) => Math.round(v * 10) / 10;
const mb = (v) => round(v / 1048576);

function once(name) {
  // A showcase that runs a program can bring a stand-in, so that the numbers need no real service.
  const bin = fileURLToPath(new URL(`fake-bin/${name}`, import.meta.url));
  const env = existsSync(bin) ? { ...process.env, PATH: bin + delimiter + process.env.PATH } : process.env;
  const argv = ["run", join(root, name), "--allow-all", "--for", String(time), "--html", "frames", "--stats"];
  return new Promise((done, fail) => {
    const child = spawn(resolve(cli), argv, { env, stdio: ["ignore", "pipe", "pipe"] });
    let out = "", err = "";
    child.stdout.on("data", (d) => (out += d));
    child.stderr.on("data", (d) => (err += d));
    child.on("error", fail);
    child.on("close", (code) => {
      const lines = out.split("\n").filter((l) => l.startsWith("{")).map((l) => JSON.parse(l));
      const sum = lines.find((l) => l.t === "summary");
      if (code !== 0 || !sum) return fail(new Error(`${name}: exit ${code}\n${err.slice(-800)}`));
      const pages = sum.html?.pages ?? [];
      const all = (key) => {
        const have = pages.map((p) => p[key]?.total).filter((v) => v != null);
        return have.length ? have.reduce((a, b) => a + b, 0) : undefined;
      };
      const heap = all("heapUsed");
      done({
        cpuMs: sum.cpuMs ?? undefined,
        p95Ms: round(sum.stepP95UsMost / 1000),
        heapMb: mb(sum.memoryMost),
        rssMb: sum.rssMost == null ? undefined : mb(sum.rssMost),
        messages: sum.messages,
        pageHeapMb: heap == null ? undefined : mb(heap),
        pageNodes: all("nodes"),
      });
    });
  });
}

const known = readdirSync(root).filter((n) => existsSync(join(root, n, "space.toml"))).sort();
const wrong = names.filter((n) => !known.includes(n));
if (wrong.length) {
  console.error(`no showcase ${wrong.join(", ")}. There are: ${known.join(", ")}`);
  process.exit(2);
}
const saved = existsSync(file) ? JSON.parse(readFileSync(file, "utf8")) : {};
const found = {};
const jobs = (names.length ? names : known).flatMap((n) => Array(runs).fill(n));
const keys = Object.keys(LIMITS);

// Two at a time: more would measure the wait for the processor.
const work = async () => {
  for (let name; (name = jobs.shift()); ) {
    const got = await once(name);
    const best = (found[name] ??= got);
    for (const k of keys) if (got[k] != null) best[k] = Math.min(best[k] ?? Infinity, got[k]);
  }
};
try {
  await Promise.all([work(), work()]);
} catch (e) {
  console.error(e.message);
  process.exit(1);
}

const order = Object.keys(found).sort();
const head = ["", ...keys.map((k) => LIMITS[k].label + (LIMITS[k].unit && ` ${LIMITS[k].unit}`))];
const rows = order.map((n) => [n, ...keys.map((k) => String(found[n][k] ?? "-"))]);
const wide = head.map((h, i) => Math.max(h.length, ...rows.map((r) => r[i].length)));
for (const r of [head, ...rows]) {
  console.log(r.map((c, i) => (i ? c.padStart(wide[i]) : c.padEnd(wide[i]))).join("  "));
}

if (write) {
  const next = { ...saved, ...found };
  const sorted = Object.fromEntries(Object.keys(next).filter((n) => known.includes(n)).sort().map((n) => [n, next[n]]));
  writeFileSync(file, JSON.stringify(sorted, null, 2) + "\n");
  console.log(`saved ${order.length} in showcases/stats.json`);
  process.exit(0);
}

const bad = [];
for (const n of order) {
  if (!saved[n]) bad.push(`${n}: no saved values. Run with --write.`);
  for (const k of saved[n] ? keys : []) {
    const { times, plus, label, unit } = LIMITS[k];
    const [was, now] = [saved[n][k], found[n][k]];
    // A number that this system does not give is no failure.
    if (was == null || now == null) continue;
    const most = round(was * times + plus);
    if (now > most) bad.push(`${n}: ${label} is ${now} ${unit}, saved ${was}, at most ${most}`);
  }
}
for (const line of bad) console.error(line);
console.log(bad.length ? `${bad.length} over the limit` : "all within their limits");
process.exit(bad.length ? 1 : 0);
