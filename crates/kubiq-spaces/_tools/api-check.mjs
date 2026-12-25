// Compares the API of each line in `sdk/` with its last release, and says which number must go up.
//
//   node _tools/api-check.mjs [v0 ...] [--release] [--sdk <folder>]
//
// It reads the declarations of a line (`*.d.ts`) and the custom properties and classes of `page.css`,
// makes a stable JSON of the public surface, and compares it with `released.json`. It fails when
// `api.json` or `CHANGELOG.md` does not agree. `--release` writes `released.json` when they do.
//
// It reads names and types. It CANNOT see, and a person must judge:
//   - a change of meaning: the same type, but another unit, order, moment or default,
//   - the keys and the limits of the manifest, the caps of the safe mode, what a power permits,
//   - the look of a component or of a page, except the names in `page.css`,
//   - whether the text in the changelog is right.
// Where a type can be read in two ways it takes the strict one. A named type that a script both gives
// and gets is held to both rules.
//
// The rules (`docs/api-versioning.md`): a new name, a new optional property and a new literal in a
// union are minor. What goes away, changes its type or becomes required is major. In 0.x the minor
// number takes the place of the major one, and a minor change needs a new patch number at least.
import { existsSync, readFileSync, readdirSync, realpathSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { delimiter, dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const RANK = { patch: 0, minor: 1, major: 2 };

/** The TypeScript library behind the `tsc` of the PATH. */
function typescript() {
  for (const dir of (process.env.PATH ?? "").split(delimiter)) {
    const tsc = join(dir, "tsc");
    if (existsSync(tsc)) return createRequire(realpathSync(tsc))("typescript");
  }
  throw new Error("no tsc on the PATH. Run `npm i -g typescript`.");
}
const ts = typescript();
const { SyntaxKind: K } = ts;

/** An object with no prototype, because `toString` and `constructor` are names of the API too. */
const bag = (from = {}) => Object.assign(Object.create(null), from);

// ── the surface ───────────────────────────────────────────────────────────────

const printer = ts.createPrinter({ removeComments: true });
/** A type as one line of text, so a line break or a comment is no change. */
const print = (node, file) => printer.printNode(ts.EmitHint.Unspecified, node, file).replace(/\s+/g, " ").replace(/;? }/g, " }").trim();

/** The tags of a declaration that count. `tags.since` and `tags.deprecated`. */
function tags(node) {
  const out = {};
  for (const tag of ts.getJSDocTags(node)) {
    const name = tag.tagName.text;
    if (name === "since" || name === "deprecated") out[name] = (ts.getTextOfJSDocComment(tag.comment) ?? "").trim();
  }
  return out;
}

const nameOf = (n, file) => (n.name ? (n.name.text ?? print(n.name, file)) : "");
const readonly = (n) => !!n.modifiers?.some((m) => m.kind === K.ReadonlyKeyword);
const generics = (n, file) => (n.typeParameters?.length ? `<${n.typeParameters.map((p) => print(p, file)).join(", ")}>` : "");

/** `(a: string, b?: number) => void`, for a function or a method. */
function signature(n, file, returns = n.type ? print(n.type, file) : "any") {
  return `${generics(n, file)}(${n.parameters.map((p) => print(p, file)).join(", ")}) => ${returns}`;
}

/** The members of an interface, a class or an object type, by name. Overloads are one entry. */
function members(nodes, file) {
  const out = bag();
  for (const n of nodes) {
    let key = nameOf(n, file);
    let type;
    if (n.kind === K.PropertySignature || n.kind === K.PropertyDeclaration) type = n.type ? print(n.type, file) : "any";
    else if (n.kind === K.MethodSignature || n.kind === K.MethodDeclaration) type = signature(n, file);
    else if (n.kind === K.CallSignature) { key = "()"; type = signature(n, file); }
    else if (n.kind === K.Constructor || n.kind === K.ConstructSignature) { key = "new()"; type = signature(n, file, "this"); }
    else if (n.kind === K.IndexSignature) { key = `[${print(n.parameters[0].type, file)}]`; type = print(n.type, file); }
    else throw new Error(`a member of the kind ${K[n.kind]} is not known to this tool: ${print(n, file)}`);
    if (n.modifiers?.some((m) => m.kind === K.StaticKeyword)) key = `static ${key}`;
    if (out[key]) { out[key].type = `${wrap(out[key].type)} & ${wrap(type)}`; continue; }
    out[key] = { type, ...(n.questionToken ? { optional: true } : {}), ...(readonly(n) ? { readonly: true } : {}), ...tags(n) };
  }
  return out;
}
const wrap = (type) => `(${type})`;

/** Every declaration of a list of statements. In a `declare module` each one is an export. */
function declarations(statements, file, out = bag()) {
  const put = (name, entry) => {
    if (out[name] && out[name].kind !== entry.kind) name = `${name} (${entry.kind})`;
    if (out[name]?.kind === "function") { out[name].type = `${wrap(out[name].type)} & ${wrap(entry.type)}`; return; }
    out[name] = entry;
  };
  for (const n of statements) {
    const name = nameOf(n, file);
    if (n.kind === K.FunctionDeclaration) put(name, { kind: "function", type: signature(n, file), ...tags(n) });
    else if (n.kind === K.VariableStatement) {
      for (const d of n.declarationList.declarations) {
        const body = d.type?.kind === K.TypeLiteral ? { members: members(d.type.members, file) } : { type: d.type ? print(d.type, file) : "any" };
        put(nameOf(d, file), { kind: "const", ...body, ...tags(n) });
      }
    } else if (n.kind === K.InterfaceDeclaration || n.kind === K.ClassDeclaration) {
      const bases = (n.heritageClauses ?? []).flatMap((h) => h.types.map((t) => print(t, file)));
      put(name, {
        kind: n.kind === K.ClassDeclaration ? "class" : "interface",
        ...(n.typeParameters ? { generics: generics(n, file) } : {}), ...(bases.length ? { extends: bases } : {}),
        members: members(n.members, file), ...tags(n),
      });
    } else if (n.kind === K.TypeAliasDeclaration) {
      put(name, { kind: "type", ...(n.typeParameters ? { generics: generics(n, file) } : {}), type: print(n.type, file), ...tags(n) });
    } else if (n.kind === K.ModuleDeclaration) {
      for (const [inner, entry] of Object.entries(declarations(n.body.statements, file))) out[`${name}.${inner}`] = entry;
    } else if (n.kind !== K.ImportDeclaration && n.kind !== K.EmptyStatement) {
      throw new Error(`a statement of the kind ${K[n.kind]} is not known to this tool: ${print(n, file).slice(0, 80)}`);
    }
  }
  return out;
}

const sorted = (o) => bag(Object.fromEntries(Object.entries(o).sort(([a], [b]) => (a < b ? -1 : 1))));

/** The public surface of a line: module, name, what it is. */
export function surface(folder) {
  const modules = bag();
  const add = (module, entries) => { modules[module] = { ...modules[module], ...entries }; };
  for (const name of readdirSync(folder).filter((f) => f.endsWith(".d.ts")).sort()) {
    const file = ts.createSourceFile(name, readFileSync(join(folder, name), "utf8"), ts.ScriptTarget.Latest, true);
    if (file.parseDiagnostics.length) throw new Error(`${name}: ${ts.flattenDiagnosticMessageText(file.parseDiagnostics[0].messageText, " ")}`);
    const ambient = file.statements.filter((n) => n.kind === K.ModuleDeclaration && ts.isStringLiteral(n.name));
    for (const m of ambient) add(m.name.text, declarations(m.body.statements, file));
    const rest = file.statements.filter((n) => !ambient.includes(n));
    // `page.d.ts` declares what a page sees. The rest is global in the script.
    if (rest.length) add(name === "page.d.ts" ? "page" : "globals", declarations(rest, file));
  }
  const css = join(folder, "page.css");
  if (existsSync(css)) {
    const text = readFileSync(css, "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    const names = [...text.matchAll(/(--[\w-]+)\s*:/g), ...text.matchAll(/(\.[a-z][\w-]*)(?=[^{}]*\{)/gi)].map((m) => m[1]);
    add("page.css", Object.fromEntries(names.map((n) => [n, { kind: "style" }])));
  }
  for (const [name, entries] of Object.entries(modules)) {
    for (const e of Object.values(entries)) if (e.members) e.members = sorted(e.members);
    modules[name] = sorted(entries);
  }
  return sorted(modules);
}

// ── the comparison ────────────────────────────────────────────────────────────

/** The type in a text of the surface, as a tree again. */
function parse(type) {
  const file = ts.createSourceFile("t.d.ts", `type T = ${type};`, ts.ScriptTarget.Latest, true);
  return { node: strip(file.statements[0].type), file };
}
const strip = (n) => (n.kind === K.ParenthesizedType ? strip(n.type) : n);
const isFunction = (n) => n.kind === K.FunctionType;
const isLiteral = (n) => n.kind === K.LiteralType && n.literal.kind !== K.NullKeyword;

const GIVE = 1; // The script makes the value: a property of a component, an argument.
const GET = 2; // The script receives it: a result, an event, a constant.
const flip = (dir) => ((dir & GIVE) << 1) | ((dir & GET) >> 1);

/** Who makes the values of each named type. It follows the references from everything that is not a type. */
function directions(all) {
  const names = new Map();
  for (const entries of Object.values(all)) for (const [name, e] of Object.entries(entries)) names.set(name, [...(names.get(name) ?? []), e]);
  const dirs = new Map();
  const text = (type, dir) => { if (type) { const { node, file } = parse(type); walk(node, file, dir); } };
  const body = (e, dir) => {
    text(e.type, dir);
    for (const m of Object.values(e.members ?? {})) text(m.type, dir);
    for (const base of e.extends ?? []) text(base, dir);
  };
  const walk = (n, file, dir) => {
    if (isFunction(n)) {
      for (const p of n.parameters) if (p.type) walk(p.type, file, flip(dir));
      return walk(n.type, file, dir);
    }
    if (n.kind === K.MethodSignature) {
      for (const p of n.parameters) if (p.type) walk(p.type, file, flip(dir));
      if (n.type) walk(n.type, file, dir);
      return;
    }
    if (n.kind === K.TypeReference) {
      // `import type { Surface as SurfaceObject }`: the last part of the name decides, or nothing.
      const name = print(n.typeName, file);
      const have = dirs.get(name) ?? 0;
      if (names.has(name) && (have | dir) !== have) {
        dirs.set(name, have | dir);
        for (const e of names.get(name)) if (!["const", "function"].includes(e.kind)) body(e, dir);
      }
    }
    ts.forEachChild(n, (c) => walk(c, file, dir));
  };
  for (const list of names.values()) for (const e of list) if (["const", "function", "class"].includes(e.kind)) body(e, GET);
  return dirs;
}

/** The names of the bases of a type, and theirs. A base outside of the surface is not there. */
function bases(entry, entries, out = new Set()) {
  for (const base of entry.extends ?? []) {
    const name = base.replace(/<.*$/, "");
    if (entries[name] && !out.has(name)) bases(entries[name], entries, out.add(name));
  }
  return out;
}

/** The members of a type with those of its bases, without the bases that `shared` names. */
function flat(entry, entries, shared = new Set()) {
  const out = bag();
  for (const name of bases(entry, entries)) if (!shared.has(name)) Object.assign(out, entries[name].members);
  return Object.assign(out, entry.members);
}

export function compare(before, after) {
  const changes = [];
  const say = (level, what, path, detail = "") => changes.push({ level, what, path, detail });
  const dirs = directions(after);
  for (const [name, dir] of directions(before)) dirs.set(name, (dirs.get(name) ?? 0) | dir);

  const parts = (n, kind) => (n.kind === kind ? n.types.flatMap((t) => parts(strip(t), kind)) : [n]);

  /** The strictest level of the change from one type to another, or null for none. */
  function types(a, b, dir) {
    if (a.kind === "text") return a.text === b.text ? null : "major";
    const text = (t) => print(t.node, t.file);
    if (text(a) === text(b)) return null;
    const at = (t, node) => ({ node: strip(node), file: t.file });
    const [x, y] = [a.node, b.node];
    if (x.kind === K.UnionType || y.kind === K.UnionType) {
      const [old, now] = [a, b].map((t) => new Map(parts(t.node, K.UnionType).map((n) => [text(at(t, n)), n])));
      const gone = [...old].filter(([k]) => !now.has(k)).map(([, n]) => n);
      const more = [...now].filter(([k]) => !old.has(k)).map(([, n]) => n);
      // One part that is neither gone nor new, but another form of itself.
      if (gone.length === 1 && more.length === 1 && !isLiteral(gone[0])) return types(at(a, gone[0]), at(b, more[0]), dir);
      if (gone.length) return "major";
      if (!more.length) return null; // Another order.
      const values = more.every(isLiteral) && [...old.values()].some(isLiteral);
      return values || !(dir & GET) ? "minor" : "major";
    }
    if (x.kind !== y.kind) return "major";
    const all = (levels) => levels.reduce((m, l) => (l && (!m || RANK[l] > RANK[m]) ? l : m), null);
    if (isFunction(x)) {
      if (generics(x, a.file) !== generics(y, b.file)) return "major";
      const levels = [types(at(a, x.type), at(b, y.type), dir)];
      for (let i = 0; i < Math.max(x.parameters.length, y.parameters.length); i++) {
        const [p, q] = [x.parameters[i], y.parameters[i]];
        const loose = (r) => !!r.questionToken || !!r.dotDotDotToken;
        // A script that calls must give a new argument. A script that is called may ignore it.
        if (!p) levels.push(loose(q) || !(dir & GET) ? "minor" : "major");
        else if (!q) levels.push("major");
        else {
          if (!!p.dotDotDotToken !== !!q.dotDotDotToken) levels.push("major");
          else if (loose(p) !== loose(q)) levels.push(loose(q) && !(dir & GIVE) ? "minor" : "major");
          if (p.type && q.type) levels.push(types(at(a, p.type), at(b, q.type), flip(dir)));
          else if (p.type || q.type) levels.push("major");
        }
      }
      return all(levels);
    }
    if (x.kind === K.TypeLiteral) {
      const levels = [];
      object(members(x.members, a.file), members(y.members, b.file), dir, (level) => levels.push(level));
      return all(levels);
    }
    const inner = { [K.ArrayType]: (n) => [n.elementType], [K.TypeOperator]: (n) => [n.type], [K.IntersectionType]: (n) => n.types, [K.TypeReference]: (n) => n.typeArguments ?? [] }[x.kind];
    if (!inner) return "major";
    if (x.kind === K.TypeReference && print(x.typeName, a.file) !== print(y.typeName, b.file)) return "major";
    if (x.kind === K.TypeOperator && x.operator !== y.operator) return "major";
    const [i, j] = [inner(x), inner(y)];
    return i.length === j.length ? all(i.map((n, k) => types(at(a, n), at(b, j[k]), dir))) : "major";
  }
  const change = (a, b, dir) => (a === b ? null : types(parse(a), parse(b), dir));

  /**
   * `tell(level, what, name, detail)` for each difference of two lists of members. `allOld` and
   * `allNow` have the members of the shared bases too, so a member may move to a base or from one.
   */
  function object(old, now, dir, tell, allOld = old, allNow = now) {
    for (const [name, m] of Object.entries(old)) {
      const n = allNow[name];
      if (!n) { tell("major", "removed", name, m.type); continue; }
      const level = change(m.type, n.type, dir);
      if (level) tell(level, "changed", name, `${m.type}  ->  ${n.type}`);
      if (!!m.optional !== !!n.optional) {
        if (m.optional) tell("major", "changed", name, "it was optional and is required");
        else tell(dir & GET ? "major" : "minor", "changed", name, "it was required and is optional");
      }
      if (!!m.readonly !== !!n.readonly) tell(n.readonly ? "major" : "minor", "changed", name, n.readonly ? "it is read-only now" : "it can be written now");
      if (m.deprecated === undefined && n.deprecated !== undefined) tell("minor", "deprecated", name, n.deprecated);
    }
    for (const [name, n] of Object.entries(now)) {
      if (allOld[name]) continue;
      if (n.optional || !(dir & GIVE)) tell("minor", "added", name, n.type);
      else tell("major", "added", name, `${n.type}, and it is required in a value that the script gives`);
    }
  }

  for (const module of new Set([...Object.keys(before), ...Object.keys(after)])) {
    const [old, now] = [before[module] ?? bag(), after[module] ?? bag()];
    for (const [name, a] of Object.entries(old)) {
      const path = `${module}: ${name}`;
      const b = now[name];
      if (!b) { say("major", "removed", path); continue; }
      if (a.kind !== b.kind) { say("major", "changed", path, `it was a ${a.kind} and is a ${b.kind}`); continue; }
      const value = ["const", "function", "class"].includes(a.kind);
      const dir = value ? GET : (dirs.get(name) || GIVE | GET);
      if (a.generics !== b.generics) say("major", "changed", path, `${a.generics ?? "no type parameter"}  ->  ${b.generics ?? "no type parameter"}`);
      for (const base of a.extends ?? []) {
        const known = old[base.replace(/<.*$/, "")];
        if (!known && !b.extends?.includes(base)) say("major", "changed", path, `it does not extend ${base} now`);
      }
      if (a.members && b.members) {
        // A change in a base that both have is said once, at the base.
        const shared = new Set([...bases(a, old)].filter((n) => bases(b, now).has(n)));
        const tell = (level, what, member, detail) => say(level, what, `${path}.${member}`, detail);
        object(flat(a, old, shared), flat(b, now, shared), dir, tell, flat(a, old), flat(b, now));
      } else if (a.type !== b.type) {
        const level = a.type === undefined || b.type === undefined ? "major" : change(a.type, b.type, dir);
        if (level) say(level, "changed", path, `${a.type ?? "an object"}  ->  ${b.type ?? "an object"}`);
      }
      if (a.deprecated === undefined && b.deprecated !== undefined) say("minor", "deprecated", path, b.deprecated);
    }
    for (const name of Object.keys(now)) if (!old[name]) say("minor", "added", `${module}: ${name}`);
  }
  return changes;
}

// ── the versions ──────────────────────────────────────────────────────────────

const numbers = (v) => { const m = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.exec(v ?? ""); return m && m.slice(1).map(Number); };

/** The first version after `released` that may hold a change of this level. */
export function next(released, level) {
  const [major, minor, patch] = numbers(released);
  const place = major === 0 ? Math.max(0, RANK[level] - 1) : RANK[level];
  return [`${major}.${minor}.${patch + 1}`, `${major}.${minor + 1}.0`, `${major + 1}.0.0`][place];
}
const less = (a, b) => { const [x, y] = [numbers(a), numbers(b)]; const i = x.findIndex((n, k) => n !== y[k]); return i >= 0 && x[i] < y[i]; };

/** The text under `## <version>`, or null. */
function section(changelog, version) {
  const parts = changelog.split(/^## +/m).slice(1);
  const hit = parts.find((p) => p.split(/[\s(]/, 1)[0] === version);
  return hit === undefined ? null : hit.split("\n").slice(1).join("\n").trim();
}

/** Check one line. The answer has the changes and what is wrong. */
export function check(sdk, line) {
  const folder = join(sdk, line);
  const problems = [];
  const read = (name) => JSON.parse(readFileSync(join(folder, name), "utf8"), (_, v) => (v && typeof v === "object" && !Array.isArray(v) ? bag(v) : v));
  const version = read("api.json").version;
  if (!numbers(version)) return { line, version, changes: [], problems: [`api.json: "${version}" is not MAJOR.MINOR.PATCH`] };
  const now = surface(folder);
  const released = existsSync(join(folder, "released.json")) ? read("released.json") : null;
  if (`v${numbers(version)[0]}` !== line) problems.push(`the folder ${line} cannot hold ${version}. A new major version is a copy of the folder`);
  const log = existsSync(join(sdk, "CHANGELOG.md")) ? readFileSync(join(sdk, "CHANGELOG.md"), "utf8") : "";
  const entry = section(log, version);
  if (!entry) problems.push(`CHANGELOG.md has no text under "## ${version}"`);
  if (!released) return { line, version, now, changes: [], problems, first: true };

  const changes = compare(released.surface, now);
  const level = changes.reduce((m, c) => (RANK[c.level] > RANK[m] ? c.level : m), "patch");
  const least = changes.length ? next(released.version, level) : released.version;
  if (less(version, least)) {
    problems.push(changes.length
      ? `api.json says ${version}. The last release is ${released.version}, and a ${level} change needs ${least} or later`
      : `api.json says ${version}, and ${released.version} is released`);
  }
  if (existsSync(join(sdk, `v${Number(line.slice(1)) + 1}`))) {
    const [a, b] = [numbers(released.version), numbers(version)];
    if (changes.length || a[0] !== b[0] || a[1] !== b[1]) problems.push(`${line} has a successor, so it may have patches only`);
  }
  for (const c of changes) {
    const name = c.path.split(/: |\./).pop();
    if (c.level === "major" && entry && !entry.includes(name)) problems.push(`CHANGELOG.md does not name ${c.path} under ${version}. Write what was before and what is now`);
  }
  // From 0.2 on, a new name says when it came. A new member of a new name does not repeat it.
  const [major, minor] = numbers(version);
  if (major > 0 || minor > 1) {
    for (const c of changes.filter((c) => c.what === "added" && !c.path.startsWith("page.css: "))) {
      const [module, rest] = c.path.split(": ");
      const own = now[module][rest];
      const [name, member] = own ? [rest] : [rest.slice(0, rest.lastIndexOf(".")), rest.slice(rest.lastIndexOf(".") + 1)];
      const e = own ?? flat(now[module][name], now[module])[member];
      if (![version, `${major}.${minor}`].includes(e?.since)) problems.push(`${c.path} is new and has no "@since ${major}.${minor}"`);
    }
  }
  return { line, version, released: released.version, now, changes, level, least, problems };
}

function main() {
  const args = process.argv.slice(2);
  const at = args.indexOf("--sdk");
  const sdk = at < 0 ? resolve(dirname(fileURLToPath(import.meta.url)), "../sdk") : resolve(args.splice(at, 2)[1]);
  const release = args.includes("--release");
  const lines = args.filter((a) => a !== "--release");
  const unknown = lines.find((l) => !/^v\d+$/.test(l) || !existsSync(join(sdk, l, "api.json")));
  if (unknown) { console.error(`${unknown} is not a line of ${sdk}`); process.exit(2); }
  if (!lines.length) lines.push(...readdirSync(sdk).filter((f) => /^v\d+$/.test(f)).sort((a, b) => a.slice(1) - b.slice(1)));
  let bad = 0;
  for (const line of lines) {
    const r = check(sdk, line);
    if (r.first && !release) r.problems.push("released.json is missing. `--release` writes it");
    console.log(`${line} ${r.version}, ${r.released ? `last release ${r.released}` : "never released"}`);
    for (const c of r.changes) console.log(`  ${c.level.padEnd(5)} ${c.what.padEnd(10)} ${c.path}${c.detail ? `  ${c.detail}` : ""}`);
    if (r.changes.length) console.log(`  The changes are ${r.level}, so the version is ${r.least} or later.`);
    else if (r.released) console.log("  The names and types are the ones of the last release.");
    for (const p of r.problems) console.error(`  FAIL ${p}`);
    bad += r.problems.length;
    if (release && !r.problems.length) {
      writeFileSync(join(sdk, line, "released.json"), JSON.stringify({ version: r.version, surface: r.now }, null, 1) + "\n");
      console.log(`  released.json holds ${r.version} now.`);
    }
  }
  process.exit(bad ? 1 : 0);
}
if (process.argv[1] && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href) main();
