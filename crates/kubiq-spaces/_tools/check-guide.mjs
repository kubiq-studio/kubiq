// Checks the code of `guide/`: types for each block, a real run for each complete space, and links.
//
//   node _tools/check-guide.mjs [--cli <spaces-cli>] [--shots <spaces-shots> --out <dir>]
//
// A fence says what its code is:
//   ```tsx check                 a module of its own. It must pass `tsc`.
//   ```tsx run=<space>/<path>    a file of a complete space. All files of one space are put together,
//                                then checked by `tsc` and run by `spaces-cli`.
//   any other fence              shown only
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const option = (name) => { const i = process.argv.indexOf(name); return i < 0 ? undefined : process.argv[i + 1]; };
const cli = option("--cli") ?? resolve(root, "../../target/debug/spaces-cli");
const shots = option("--shots");
const guide = join(root, "guide");
const work = mkdtempSync(join(tmpdir(), "guide-"));
const files = readdirSync(guide, { recursive: true }).map(String).filter((f) => f.endsWith(".md")).sort();
const spaces = new Set();
let bad = 0, blocks = 0;
const fail = (text) => { bad++; console.error(`FAIL ${text}`); };

for (const file of files) {
  const text = readFileSync(join(guide, file), "utf8");
  for (const m of text.matchAll(/^```(\w+) (check|run=\S+)\n([\s\S]*?)^```$/gm)) {
    blocks++;
    const line = text.slice(0, m.index).split("\n").length;
    let path;
    if (m[2] === "check") path = `check/${file.replace(/[^a-z0-9]+/gi, "-")}-${line}.${m[1]}`;
    else { path = `run/${m[2].slice(4)}`; spaces.add(m[2].slice(4).split("/")[0]); }
    mkdirSync(dirname(join(work, path)), { recursive: true });
    writeFileSync(join(work, path), m[3]);
  }
  for (const m of text.replace(/^```[\s\S]*?^```$/gm, "").matchAll(/\]\((?!https?:|#)([^)#\s]+)[^)]*\)/g)) {
    if (!existsSync(join(guide, dirname(file), m[1]))) fail(`${file}: no file ${m[1]}`);
  }
}

const base = JSON.parse(readFileSync(join(root, "showcases/tsconfig.json"), "utf8"));
base.compilerOptions.moduleDetection = "force";
base.include = [join(root, "sdk/v0/kubiq.d.ts"), join(root, "sdk/v0/a2ui.d.ts"), "check/*", "run/*/src/**/*"];
writeFileSync(join(work, "tsconfig.json"), JSON.stringify(base));
const tsc = spawnSync("tsc", ["-p", work], { encoding: "utf8" });
if (tsc.status !== 0) fail(`tsc\n${tsc.stdout}${tsc.stderr ?? ""}`);

for (const name of spaces) {
  const folder = join(work, "run", name);
  const run = spawnSync(cli, ["run", folder, "--data", join(work, "data")], { encoding: "utf8" });
  if (run.status !== 0) fail(`${name} does not run\n${run.stdout}${run.stderr}`);
  if (shots) execFileSync(shots, [folder, "--out", option("--out") ?? "target/shots/guide", "--name", name, "--theme", "both"], { stdio: "inherit" });
}
rmSync(work, { recursive: true, force: true });
console.log(`${files.length} pages, ${blocks} blocks, ${spaces.size} spaces run, ${bad} failures`);
process.exit(bad ? 1 : 0);
