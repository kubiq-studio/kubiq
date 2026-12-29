// The cases of `api-check.mjs`: node --test _tools/api-check.test.mjs
import { test } from "node:test";
import assert from "node:assert/strict";
import { cpSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { check, compare, next, surface } from "./api-check.mjs";

const BASE = `
declare module "kubiq" {
  type Tone = "default" | "accent";
  type Off = () => void;
  interface Common { key?: string }
  /** The script gives it. */
  interface ButtonProps extends Common { label: string; tone?: Tone; onClick?: (event: Click) => void }
  /** The script gets it. */
  interface Click { name: string; at: number | string }
  interface Page { readonly id: string; emit(name: string): void }
  export function Button(props: ButtonProps): Page;
  export const ui: { toast(text: string, tone?: Tone): void; size(): { w: number } };
  export function batch(fn: () => void): void;
}
`;

const work = mkdtempSync(join(tmpdir(), "api-check-"));
process.on("exit", () => rmSync(work, { recursive: true, force: true }));
let n = 0;
/** An `sdk/` folder with one line. */
function sdk(version, text, changelog = `## ${version}\n\ntext\n`, line = "v0") {
  const root = join(work, String(n++));
  mkdirSync(join(root, line), { recursive: true });
  writeFileSync(join(root, line, "api.json"), JSON.stringify({ version }));
  writeFileSync(join(root, line, "kubiq.d.ts"), text);
  writeFileSync(join(root, "CHANGELOG.md"), changelog);
  return root;
}
const read = (text) => surface(join(sdk("0.1.0", text), "v0"));
/** What an edit of the base is: `level what path`. */
function edit(from, to) {
  assert.ok(BASE.includes(from), from);
  return compare(read(BASE), read(BASE.replace(from, to))).map((c) => `${c.level} ${c.what} ${c.path}`);
}

test("no change, another layout, another order and a comment", () => {
  assert.deepEqual(edit("batch", "batch"), []);
  assert.deepEqual(edit('type Tone = "default" | "accent"', '/** Text. */\n  type Tone =\n    | "accent"\n    | "default"'), []);
  assert.deepEqual(edit("batch(fn: () => void)", "batch(callback: () => void)"), []);
});

test("an added optional property is minor", () => {
  assert.deepEqual(edit("label: string;", "label: string; icon?: string;"), ["minor added kubiq: ButtonProps.icon"]);
  assert.deepEqual(edit("key?: string", "key?: string; id?: string"), ["minor added kubiq: Common.id"]);
});

test("an added required property is major where the script gives it, and minor where it gets it", () => {
  assert.deepEqual(edit("label: string;", "label: string; icon: string;"), ["major added kubiq: ButtonProps.icon"]);
  assert.deepEqual(edit("name: string;", "name: string; x: number;"), ["minor added kubiq: Click.x"]);
  assert.deepEqual(edit("readonly id: string;", "readonly id: string; close(): void;"), ["minor added kubiq: Page.close"]);
  assert.deepEqual(edit("{ w: number }", "{ w: number; h: number }"), ["minor changed kubiq: ui.size"]);
});

test("a member that moves to a base did not go away", () => {
  const to = BASE.replace("key?: string", "key?: string; label: string").replace("{ label: string;", "{");
  assert.deepEqual(compare(read(BASE), read(to)).map((c) => c.path), ["kubiq: Common.label"]);
});

test("a removed export and a removed property are major", () => {
  assert.deepEqual(edit("  export function batch(fn: () => void): void;\n", ""), ["major removed kubiq: batch"]);
  assert.deepEqual(edit("tone?: Tone; onClick", "onClick"), ["major removed kubiq: ButtonProps.tone"]);
});

test("a changed type is major", () => {
  assert.deepEqual(edit("label: string", "label: number"), ["major changed kubiq: ButtonProps.label"]);
  assert.deepEqual(edit("size(): { w: number }", "size(): { w: string }"), ["major changed kubiq: ui.size"]);
  assert.deepEqual(edit("batch(fn: () => void): void", "batch(fn: () => void): Off"), ["major changed kubiq: batch"]);
});

test("optional and required", () => {
  assert.deepEqual(edit("tone?: Tone; onClick", "tone: Tone; onClick"), ["major changed kubiq: ButtonProps.tone"]);
  assert.deepEqual(edit("label: string;", "label?: string;"), ["minor changed kubiq: ButtonProps.label"]);
  assert.deepEqual(edit("at: number", "at?: number"), ["major changed kubiq: Click.at"]);
});

test("a widened union is minor for values, and a narrowed one is major", () => {
  assert.deepEqual(edit('"default" | "accent"', '"default" | "accent" | "info"'), ["minor changed kubiq: Tone"]);
  assert.deepEqual(edit('"default" | "accent"', '"default"'), ["major changed kubiq: Tone"]);
  // Another type is safe where the script gives the value, and not where it gets it.
  assert.deepEqual(edit("label: string", "label: string | number"), ["minor changed kubiq: ButtonProps.label"]);
  assert.deepEqual(edit("toast(text: string,", "toast(text: string | number,"), ["minor changed kubiq: ui.toast"]);
  assert.deepEqual(edit("at: number | string", "at: number | string | null"), ["major changed kubiq: Click.at"]);
});

test("arguments", () => {
  assert.deepEqual(edit("tone?: Tone): void", "tone?: Tone, ms?: number): void"), ["minor changed kubiq: ui.toast"]);
  assert.deepEqual(edit("tone?: Tone): void", "tone: Tone): void"), ["major changed kubiq: ui.toast"]);
  assert.deepEqual(edit("batch(fn: () => void)", "batch(fn: () => void, ms: number)"), ["major changed kubiq: batch"]);
  // The host gives the script one more argument, and a function may ignore it.
  assert.deepEqual(edit("batch(fn: () => void)", "batch(fn: (n: number) => void)"), ["minor changed kubiq: batch"]);
});

test("a deprecated name is minor and keeps its text", () => {
  const to = "/** @deprecated since 1.3, use x */\n  export function batch";
  assert.deepEqual(edit("export function batch", to), ["minor deprecated kubiq: batch"]);
  assert.equal(read(BASE.replace("export function batch", to)).kubiq.batch.deprecated, "since 1.3, use x");
});

test("a member with the name of an object method", () => {
  const url = "declare class URL { constructor(url: string); toString(): string }\n";
  assert.deepEqual(compare(read(url), read(url)), []);
  assert.deepEqual(compare(read(url), read(url.replace(" toString(): string", ""))).map((c) => c.path), ["globals: URL.toString"]);
});

test("the next version", () => {
  assert.deepEqual(["patch", "minor", "major"].map((l) => next("0.1.3", l)), ["0.1.4", "0.1.4", "0.2.0"]);
  assert.deepEqual(["patch", "minor", "major"].map((l) => next("1.2.3", l)), ["1.2.4", "1.3.0", "2.0.0"]);
});

const TOOL = fileURLToPath(new URL("api-check.mjs", import.meta.url));
const run = (root, ...args) => {
  const r = spawnSync(process.execPath, [TOOL, "--sdk", root, ...args], { encoding: "utf8" });
  return { status: r.status, text: r.stdout + r.stderr };
};
/** A release, and the same folder with another declaration, version and changelog. */
function after(version, text, to, body, log) {
  const root = sdk(version, text);
  assert.equal(run(root, "--release").status, 0);
  writeFileSync(join(root, "v0/kubiq.d.ts"), body);
  writeFileSync(join(root, "v0/api.json"), JSON.stringify({ version: to }));
  writeFileSync(join(root, "CHANGELOG.md"), log ?? `## ${to}\n\n\`batch\` is gone.\n\n## ${version}\n\ntext\n`);
  return root;
}
const GONE = BASE.replace("  export function batch(fn: () => void): void;\n", "");
const MORE = BASE.replace("label: string;", "label: string;\n    /** @since 0.2 */ icon?: string;");

test("a version that is too low, and one that is right", () => {
  const low = run(after("0.1.0", BASE, "0.1.1", GONE));
  assert.equal(low.status, 1);
  assert.match(low.text, /a major change needs 0\.2\.0 or later/);
  assert.equal(run(after("0.1.0", BASE, "0.2.0", GONE)).status, 0);
  assert.match(run(after("0.1.0", BASE, "0.1.0", MORE)).text, /a minor change needs 0\.1\.1 or later/);
  assert.match(run(after("0.2.0", BASE, "0.1.0", BASE)).text, /0\.2\.0 is released/);
});

test("the changelog names the version and what broke", () => {
  assert.match(run(after("0.1.0", BASE, "0.2.0", GONE, "## 0.1.0\n\ntext\n")).text, /no text under "## 0\.2\.0"/);
  assert.match(run(after("0.1.0", BASE, "0.2.0", GONE, "## 0.2.0\n\nFixes.\n")).text, /does not name kubiq: batch/);
});

test("a new name says since when", () => {
  assert.equal(run(after("0.1.0", BASE, "0.2.0", MORE)).status, 0);
  assert.match(run(after("0.1.0", BASE, "0.2.0", MORE.replace("@since 0.2", "New."))).text, /ButtonProps\.icon is new and has no "@since 0\.2"/);
});

test("a release is written only when the check passes", () => {
  const root = after("0.1.0", BASE, "0.1.0", GONE);
  assert.equal(run(root, "--release").status, 1);
  assert.equal(check(root, "v0").released, "0.1.0");
  assert.equal(run(sdk("0.1.0", BASE)).status, 1, "a line with no release");
});

test("a new line is a copy, and the old one gets patches only", () => {
  const root = sdk("0.4.0", BASE);
  run(root, "--release");
  cpSync(join(root, "v0"), join(root, "v1"), { recursive: true });
  assert.match(run(root, "v1").text, /the folder v1 cannot hold 0\.4\.0/);
  writeFileSync(join(root, "v1/api.json"), '{"version":"1.0.0"}');
  writeFileSync(join(root, "v1/kubiq.d.ts"), GONE);
  writeFileSync(join(root, "CHANGELOG.md"), "## 1.0.0\n\n`batch` is gone.\n\n## 0.4.1\n\nfix\n\n## 0.4.0\n\ntext\n");
  assert.equal(run(root, "--release").status, 0);
  writeFileSync(join(root, "v0/api.json"), '{"version":"0.4.1"}');
  assert.equal(run(root).status, 0);
  writeFileSync(join(root, "v0/kubiq.d.ts"), MORE);
  assert.match(run(root).text, /v0 has a successor, so it may have patches only/);
});

test("the real line can be read", () => {
  const real = surface(join(dirname(TOOL), "../sdk/v0"));
  assert.deepEqual(Object.keys(real), ["globals", "kubiq", "kubiq/a2ui", "kubiq/jsx-runtime", "kubiq/nsh", "kubiq/nsh/kit", "page", "page.css"]);
  assert.equal(real.kubiq.space.members.api.type, "string");
});
