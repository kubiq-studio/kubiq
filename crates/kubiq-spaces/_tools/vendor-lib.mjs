#!/usr/bin/env node
// Vendor one npm package into a space as a single ES module.
//
//   node _tools/vendor-lib.mjs <space folder> <npm package[@version]> [--name alias] [--external lib]...
//
// `--external d3` leaves `import … from "d3"` as it is, so the module uses the `d3` that `[libs]`
// already has. Without it the bundle gets a second copy.
//
// This is an author-time tool. The runtime never touches npm: it loads `vendor/<name>.mjs` from
// the bundle and checks it against the sha256 this tool writes into `[libs]` of space.toml.
//
// The install runs with `--ignore-scripts` in a temporary folder, so a package cannot run code on
// this machine. esbuild bundles the package and its dependencies into one minified ESM file with
// the neutral platform, because the space runtime has no Node and no DOM. The licence texts of all
// packages in the bundle go beside it.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, mkdirSync, readFileSync, readdirSync, writeFileSync, rmSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const ESBUILD = "esbuild@0.25";

function fail(message) {
  console.error(`vendor-lib: ${message}`);
  process.exit(1);
}

const args = process.argv.slice(2);
let alias = null;
const at = args.indexOf("--name");
if (at >= 0) {
  alias = args[at + 1];
  args.splice(at, 2);
}
const external = [];
for (let i; (i = args.indexOf("--external")) >= 0; ) external.push(args.splice(i, 2)[1]);
if (args.length !== 2) fail("usage: vendor-lib.mjs <space folder> <npm package[@version]> [--name alias] [--external lib]...");
const space = resolve(args[0]);
const spec = args[1];
const manifestPath = join(space, "space.toml");
if (!existsSync(manifestPath)) fail(`${space} has no space.toml`);

// `@scope/name@1.2.3` and `name@1.2.3`: the version starts at the last `@` that is not the first.
const cut = spec.lastIndexOf("@");
const pkg = cut > 0 ? spec.slice(0, cut) : spec;
if (!/^(@[a-z0-9][a-z0-9._-]*\/)?[a-z0-9][a-z0-9._-]*$/.test(pkg)) fail(`\`${pkg}\` is not an npm package name`);
const name = alias ?? pkg;
if (!/^(@[a-z0-9][a-z0-9._-]*\/)?[a-z0-9][a-z0-9._-]*$/.test(name)) fail(`\`${name}\` is not a name an import can use`);
if (name === "kubiq" || name.startsWith("kubiq/") || name.startsWith("kubiq:")) fail("the name `kubiq` belongs to the runtime");
const libs = readFileSync(manifestPath, "utf8").split(/^\s*\[libs\]\s*$/m)[1]?.split(/^\s*\[/m)[0] ?? "";
const known = new Set([...libs.matchAll(/^\s*(?:"([^"]+)"|([A-Za-z0-9_-]+))\s*=/gm)].map((m) => m[1] ?? m[2]));
for (const lib of external) if (!known.has(lib)) fail(`--external ${lib}: [libs] of space.toml has no \`${lib}\`. Vendor it first`);
const file = `vendor/${name.replace(/^@/, "").replace(/\//g, "-")}.mjs`;

const work = mkdtempSync(join(tmpdir(), "kubiq-vendor-"));
try {
  const npm = (list) => execFileSync("npm", list, { cwd: work, stdio: ["ignore", "pipe", "inherit"] });
  writeFileSync(join(work, "package.json"), JSON.stringify({ name: "vendor", private: true }));
  npm(["install", "--ignore-scripts", "--no-audit", "--no-fund", "--loglevel=error", spec]);
  // esbuild ships its binary as an optional dependency, so it needs no install script.
  npm(["install", "--ignore-scripts", "--no-audit", "--no-fund", "--loglevel=error", "--no-save", ESBUILD]);

  const meta = JSON.parse(readFileSync(join(work, "node_modules", ...pkg.split("/"), "package.json"), "utf8"));
  const license = typeof meta.license === "string" ? meta.license : (meta.license?.type ?? null);

  writeFileSync(join(work, "entry.mjs"), `export * from ${JSON.stringify(pkg)};\nimport * as all from ${JSON.stringify(pkg)};\nexport default all.default ?? all;\n`);
  const out = join(work, "out.mjs");
  execFileSync(
    join(work, "node_modules", ".bin", "esbuild"),
    ["entry.mjs", "--bundle", "--format=esm", "--platform=neutral", "--main-fields=module,main", "--conditions=import,module,default", "--target=es2022", "--minify", "--legal-comments=none", "--log-level=warning", "--metafile=meta.json", `--outfile=${out}`, ...external.map((lib) => `--external:${lib}`)],
    { cwd: work, stdio: ["ignore", "inherit", "inherit"] },
  );
  const code = readFileSync(out);
  const built = JSON.parse(readFileSync(join(work, "meta.json"), "utf8"));
  // An external import must be a name that the space can resolve, so not `d3/src/index.js`.
  for (const { path, external: left } of Object.values(built.outputs).flatMap((o) => o.imports)) {
    if (left && !external.includes(path)) fail(`the bundle imports \`${path}\`, which [libs] does not have`);
  }

  // The licence of each package that is in the bundle.
  const inside = new Set();
  for (const input of Object.keys(built.inputs)) {
    const m = /^(?:.*\/)?node_modules\/((?:@[^/]+\/)?[^/]+)\//.exec(input);
    if (m) inside.add(m[0]);
  }
  const texts = [];
  for (const folder of [...inside].sort()) {
    const own = JSON.parse(readFileSync(join(work, folder, "package.json"), "utf8"));
    const found = readdirSync(join(work, folder)).filter((f) => /^(licen[cs]e|copying|notice)([.-]|$)/i.test(f)).sort();
    if (!found.length) console.warn(`vendor-lib: ${own.name} ${own.version} ships no licence text. Add it to the licence file by hand.`);
    const stated = typeof own.license === "string" ? own.license : (own.license?.type ?? "no licence stated");
    const text = found.map((f) => readFileSync(join(work, folder, f), "utf8").trim()).join("\n\n");
    texts.push(`${own.name} ${own.version} (${stated})\n\n${text || "The package ships no licence text."}\n`);
  }
  const licenseFile = file.replace(/\.mjs$/, ".LICENSE.txt");
  const sha256 = createHash("sha256").update(code).digest("hex");
  mkdirSync(join(space, "vendor"), { recursive: true });
  writeFileSync(join(space, file), code);
  writeFileSync(join(space, licenseFile), texts.join(`\n${"-".repeat(72)}\n\n`));

  // One line for each library under `[libs]`. An older line of the same name is replaced.
  const key = /^[A-Za-z0-9_-]+$/.test(name) ? name : JSON.stringify(name);
  const fields = [`path = ${JSON.stringify(file)}`, `version = ${JSON.stringify(meta.version)}`];
  if (license) fields.push(`license = ${JSON.stringify(license)}`);
  fields.push(`sha256 = "${sha256}"`);
  const line = `${key} = { ${fields.join(", ")} }`;
  const lines = readFileSync(manifestPath, "utf8").split("\n");
  const isKey = (l) => l.startsWith(`${key} =`) || l.startsWith(`${key}=`);
  let head = lines.findIndex((l) => l.trim() === "[libs]");
  if (head < 0) {
    while (lines.length && lines[lines.length - 1].trim() === "") lines.pop();
    lines.push("", "[libs]", line, "");
  } else {
    let end = head + 1;
    while (end < lines.length && !lines[end].trimStart().startsWith("[")) end++;
    const old = lines.slice(head + 1, end).findIndex(isKey);
    if (old >= 0) {
      lines[head + 1 + old] = line;
    } else {
      let last = end;
      while (last > head + 1 && lines[last - 1].trim() === "") last--;
      lines.splice(last, 0, line);
    }
  }
  writeFileSync(manifestPath, lines.join("\n"));
  console.log(`${name} ${meta.version} (${license ?? "no license stated"}) -> ${file}, ${code.length} bytes`);
  console.log(`licences of ${texts.length} packages -> ${licenseFile}`);
  console.log(`sha256 ${sha256}`);
  console.log(`import it with: import x from ${JSON.stringify(name)};`);
} finally {
  rmSync(work, { recursive: true, force: true });
}
