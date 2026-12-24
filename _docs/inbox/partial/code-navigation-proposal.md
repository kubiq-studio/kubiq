---
id: inbox-code-navigation
title: Proposal — code navigation (go to definition, find references, file structure)
kind: proposal
status: proposal
summary: Ctrl+click goes to a symbol's definition, Ctrl+Shift+click lists its occurrences in a popover, a bottom-dock References panel holds the full result, and the existing Outline grows into a nested file-structure tree. Tree-sitter only — scope queries for locals, a host symbol table for the project. LSP is explicitly out of scope. Covers the shared leaf crate, the wire family, the gestures, the panels, the phases and the decisions it would add.
read_when: you are deciding how Kubiq resolves a symbol, what Ctrl+click does in the editor, how find-references is answered, or what the Outline and a References panel show
updated: 2026-12-24
depends_on: [feat-workbench-ide, feat-workbench, wip-indexing, tech-architecture, tech-transport, tech-decisions]
---

> **Implementation status, 2026-12-24: partially implemented.** The engine, host lookup, gestures, References panel, Outline and MCP server are built. Query history and tier label are not.
> This block was checked against the code. Where the text below states another status, this block is correct.
>
> **Done**
>
> - `crates/kubiq-code` provides `symbol_at`, `resolve_local`, `symbols`, `supertypes` and `classify`, with local queries per language.
> - `FindDefinition`, `FindReferences`, `ProjectSymbols` and their answers are in `crates/kubiq-proto/src/messages.rs`. `crates/kubiq-host/src/nav/` answers them.
> - `crates/kubiq/src/ui/code_nav.rs` binds modifier click, the popover, `F12`, `shift-F12`, `F4` and `alt-enter`.
> - The References panel in `crates/kubiq/src/ui/references.rs` has kind filters and a path filter.
> - The Outline in `crates/kubiq/src/ui/outline.rs` has a nested tree, filter, follow cursor, sort and fold.
> - The navigator `#` prefix lists project symbols, and the host serves the `kubiq-nav` MCP server.
>
> **Missing**
>
> - The References panel keeps one query. It has no history of earlier queries with back and forward.
> - The panel header does not show which tier answered.
>
> **Built in a different shape**
>
> - There is no `receivers.scm`. `crates/kubiq/src/app/code_nav.rs` computes receiver hints.
> - `DefinitionsFound` carries `partial` instead of `tier` and `indexed`.
> - `ProjectSymbols` has no `limit` field.
> - The interface asks the host only at a gesture (D258).

**A symbol in the code editor would become a link.** Ctrl+click (Cmd+click on macOS) goes to its
definition. Ctrl+Shift+click lists every occurrence in a popover, and one key moves that list into a
**References** panel in the bottom dock. The **Outline** panel on the left becomes a nested tree of
the current file's structure that follows the cursor. Resolution is tree-sitter based and works
with no language server installed. **LSP is out of scope** (§9).

## 1. What exists today

| Piece | State | Where |
|---|---|---|
| Code editor | gpui-component `Editor`/`EditorState`, tree-sitter highlighting, 23 grammars | `crates/kubiq/src/app/editor.rs`, `crates/kubiq/src/ui/viewer/mod.rs` |
| LSP hooks in the editor | `state.lsp_mut()` exposes `DefinitionProvider`, `HoverProvider`, `show_document`. Only `completion_provider` is wired (the `/` menu) | gpui-component `input/editor/lsp/` |
| Ctrl-hover underline and Ctrl+click jump | **Built into the component** when a `DefinitionProvider` is set: secondary-modifier hover underlines the word, click calls `show_document`, else jumps in the same buffer | gpui-component `lsp/definitions.rs` |
| Outline | Left panel, flat list of definitions from each grammar's `TAGS_QUERY`, one-based line only, no nesting, no end line | `crates/kubiq/src/ui/outline.rs`, `PanelKind::Outline` |
| Navigation | `AppState::navigate(Destination)` opens a file at a line | `crates/kubiq/src/app/nav.rs`, `crates/kubiq/src/state/nav.rs` |
| Content search | Host search worker, trigram index narrows candidates (`D75`, `D76`), bottom Search panel | `crates/kubiq-host/src/search/`, `crates/kubiq/src/ui/search.rs` |
| Symbol table | Built on the host at `full`, read by the nav worker; no interface surface sends a nav message | `crates/kubiq-host/src/index/symbols.rs`, `crates/kubiq-host/src/nav/` |
| LSP client | None | — |

The proposal is mostly wiring: the gesture, the underline and the jump already exist in the
component, and the symbol table is already planned in `tech/indexing.md`.

## 2. Resolution — two tiers, one answer shape

| Tier | Answers | How | Precision |
|---|---|---|---|
| **T1 Local** | parameters, local variables, closures, in-file items | tree-sitter `locals.scm` (`@local.scope`, `@local.definition`, `@local.reference`) over the open buffer | exact for scoping rules the query models |
| **T2 Project** | classes, functions, methods, types, constants across files | host symbol table from `TAGS_QUERY` (`@definition.*`, `@reference.*`), name lookup, ranked | heuristic: by name, ranked by proximity |

A request walks the tiers in order and stops at the first that answers. T1 runs in the interface,
on the buffer the user sees, including unsaved edits. T2 runs in the host, because the UI
never assumes files are local.

**T2 ranking**, highest first: same file; a file whose module path appears in the requesting
file's import lines; same directory; same language family (`ts`/`tsx`/`js` are one family); the
rest. Kind filter: a call site (`@reference.call`) prefers functions and methods, a type position
prefers classes and types.

**T2 receiver narrowing.** Before ranking, T2 narrows the candidates by the receiver, with a light
type inference taken from the syntax only:

- **Declared types.** The UI sends the receiver's type with the request when the buffer declares
  it: `Foo obj = …` (Java, C#), `let x: Foo` and `Foo::new()` (Rust), `x := Foo{}` and `var x Foo`
  (Go), `const x: Foo` and `new Foo()` (TypeScript), `$x = new Foo()` (PHP), `x = Foo()` (Python).
  A parameter's annotated type counts too.
- **`self` / `this` / `$this`.** The receiver is the enclosing class, struct or `impl` target.
- **Qualified names.** `Foo.bar`, `Foo::bar` and `Foo->bar` restrict the candidates to members of
  `Foo`.
- **Hierarchy.** The symbol table records each type's `extends`, `implements` and `impl Trait for`
  targets by name. When `Foo` has no member `bar`, the lookup walks to `Foo`'s parents.
- **Fallback.** When no receiver type is known, T2 falls back to the name match and the ranking
  below.

The rules live in one small file per language in `kubiq-code`
(`queries/<lang>/receivers.scm`, plus a `supertypes` capture added to the tags extraction). The
type is a name, not a resolved type: two classes with the same name in different modules both
match, and the import ranking orders them. The narrowing works best for Java, C#, TypeScript, Go and
Rust, where types are often written, and least for Python, JavaScript, PHP and Bash.

**T2 at every index level.** At `full` the table answers directly. Below `full`, the host runs a
whole-word search for the name (narrowed by the trigram index at `light`), then parses only the
candidate files with `TAGS_QUERY`. Slower, same answer. This keeps the `tech/indexing.md` rule that
the walk is always the answer when the index cannot be one.

**Find references** is a whole-word, case-sensitive content search (as `tech/indexing.md` already
says), then a classification pass: each hit is parsed and kept as `Definition`, `Reference` or
`Text` (inside a comment or string, or not an identifier node). For a T1 symbol the search is the
buffer only and needs no host.

### Locals queries

The grammar crates ship `TAGS_QUERY` for nine languages but `LOCALS_QUERY` for few (JavaScript,
TypeScript among them; not Rust, Python or Go). The proposal vendors one `locals.scm` per language
under the new crate, starting from nvim-treesitter's (Apache-2.0 — verify before copying), and
falls back to a same-file name match where a language has none. Each query is checked against the
pinned grammar revision before it is vendored.

**Phase 2 languages:** Java, C#, JavaScript, TypeScript (and TSX), Go, Rust, Python, PHP, Bash. PHP
is not highlighted today: phase 2 enables gpui-component's `tree-sitter-php` feature (grammar
0.24.2), which also gives PHP highlighting.

**Later languages.** Each is a gpui-component grammar feature at the pinned revision, so the
grammar version matches by construction. Adding one is: enable the feature, add the grammar to
`kubiq-code`, and vendor any query the crate does not ship. Query availability below is from each
grammar's upstream repository and is checked against the pinned version before use.

| Language | Highlighted today | Tags query | Locals query | Work |
|---|---|---|---|---|
| C | yes (0.24.1) | ships | vendor | locals only |
| Lua | yes (0.4.1) | ships | vendor | locals only |
| Swift | yes (0.7.0) | ships | vendor | locals only |
| Kotlin | yes (`kotlin-sg` 0.4.0) | vendor | vendor | both queries |
| C++ | no (0.23.4) | ships | vendor | feature + locals |
| Ruby | no (0.23.1) | ships | ships | feature only |
| Elixir | no (0.3) | ships | ships | feature only |
| Zig | no (1.1.2) | ships | ships | feature only |
| Scala | no (0.23.4) | in the repository, not exported by the crate | ships | feature + vendor tags |

Until a language's locals query lands, it gets the same-file name fallback for locals. With a tags
query it gets full T2 project navigation and the Outline.

**Not planned:** Svelte, Astro, ERB and EJS. Their code sits inside another language, so navigation
needs injection-aware parsing (the script block parsed as JavaScript or TypeScript). That is a later
step, not a grammar switch. Data and markup grammars (TOML, YAML, JSON, CSS, HTML, SQL, GraphQL,
Protobuf, Make, CMake) keep the Outline where a tags query exists and get no symbol navigation.

## 3. One leaf crate: `crates/kubiq-code`

A pure library, text in and symbols out, like `kubiq-md` and `kubiq-db`. No GPUI, no host.

```rust
pub struct Symbol { name, kind: SymbolKind, range: Range<Point>, name_range: Range<Point>, parent: Option<u32> }
pub struct Occurrence { range: Range<Point>, role: Role }      // Definition | Reference | Text
pub fn outline(text: &str, lang: Lang) -> Vec<Symbol>          // TAGS_QUERY + nesting
pub fn symbol_at(text: &str, lang: Lang, offset: usize) -> Option<Token>  // identifier under the pointer
pub fn resolve_local(text: &str, lang: Lang, offset: usize) -> Option<Local> // T1
pub fn classify(text: &str, lang: Lang, hits: &[Range<Point>]) -> Vec<Role> // references pass
```

- `crates/kubiq/src/ui/outline.rs::extract` moves here and grows `range` and `parent`. The panel
  keeps its rendering.
- The host's `index/symbols` module (step 1 of `tech/indexing.md`) calls `outline` per file.
- Grammar versions stay pinned to the ones in `Cargo.lock`. A skew compiles every grammar twice and
  fails at runtime with `LanguageError`. The check is that `Cargo.lock`'s tree-sitter entries do not
  grow.
- The second parse of the buffer (`G153`) stays until gpui-component exposes its tree. `kubiq-code`
  caches one tree per buffer revision, so outline, T1 and the hover share it.

## 4. Wire — a `Nav` family

New messages in `crates/kubiq-proto/src/messages.rs`, types in a new `crates/kubiq-proto/src/nav.rs`.
Not the search family: its one-live-search-per-project supersede would let a Ctrl+click cancel the
search the user is reading. Every message carries the originating file panel's pane id, so the reply
routes to the window that asked.

| Direction | Message | Fields |
|---|---|---|
| UI → host | `FindDefinition` | `pane_id`, `project_id`, `nav_id`, `name`, `from: FilePos`, `context: RefKind` |
| host → UI | `DefinitionsFound` | `pane_id`, `nav_id`, `candidates: Vec<SymbolLoc>`, `tier`, `indexed: bool` |
| UI → host | `FindReferences` | `pane_id`, `project_id`, `nav_id`, `name`, `from: FilePos`, `scope` |
| host → UI | `ReferencesBatch` | `pane_id`, `nav_id`, `batch: Vec<FileOccurrences>` |
| host → UI | `ReferencesFinished` | `pane_id`, `nav_id`, `searched`, `truncated` |
| UI → host | `CancelNav` | `pane_id`, `nav_id` |
| UI → host | `ProjectSymbols` | `pane_id`, `project_id`, `nav_id`, `query`, `limit` (the symbol picker, `tech/indexing.md` step 2) |
| host → UI | `SymbolsListed` | `pane_id`, `nav_id`, `symbols`, `indexed` |

`SymbolLoc` is a project-relative path, a range, a kind, a container name and a one-line preview.
`NavId` is a new ULID id type. Replies are bounded (definitions ≤ 50, references stream in batches,
cap 5 000 occurrences with `truncated`).

## 5. Gestures

`secondary` below means Cmd on macOS and Ctrl elsewhere, as GPUI's `Modifiers::secondary()` reads.
The mouse gestures read `secondary()` directly, so Ctrl+click works on Linux and Windows from the
first phase. It does not wait for `G438`, which is about key bindings, not mouse modifiers.

| Gesture | Result |
|---|---|
| `secondary` + hover | The identifier under the pointer is underlined when a definition exists (component behaviour, driven by Kubiq's `DefinitionProvider`) |
| `secondary` + click | **Go to definition.** One candidate: jump. Several: a popover lists them (kind sigil, name, container, path:line); Enter or click opens one. On the definition itself: same as `secondary`+`shift`+click |
| `secondary` + `shift` + click | **Find occurrences.** A popover lists up to 20 occurrences grouped by file, with a footer row "Show all in References" (`alt-enter`). Streams in as `ReferencesBatch` arrives |
| `F12` / `cmd-alt-b` | Go to definition at the cursor (the component's `GoToDefinition` action) |
| `shift-F12` | Find occurrences at the cursor, straight into the References panel |
| `ctrl--` / `ctrl-shift--` | Back and forward — the existing navigation history records every jump |
| `Esc` | Closes the popover |

**Wiring.** Kubiq sets `lsp.definition_provider` on each code buffer in
`crates/kubiq/src/app/editor.rs` (next to the completion provider), and `lsp.show_document` to route
a cross-file target through `AppState::navigate`. Two details the component imposes:

- Its click handler takes the **first** location only. Kubiq's provider returns one location when
  the answer is unique. When it is not, it returns one `kubiq:nav/<nav_id>` location, and
  `show_document` opens the candidates popover for that id instead of jumping.
- Its click handler does not exclude `shift`, so `secondary`+`shift`+click would also jump. Kubiq
  catches that chord first with a capture-phase `on_mouse_down` on the buffer's wrapper in
  `ui/viewer/mod.rs`, maps the position to an offset, and opens the occurrences popover.

The popover is `crates/kubiq/src/ui/kit/popover.rs`, anchored at the clicked word.

## 6. Panels

### References (bottom dock)

`PanelKind::References`, home region `Bottom`, id `kubiq.references`, opened by `shift-F12`, by the
popover footer, or from the command palette.

- **Header:** the symbol name, its kind sigil, the tier that answered (`local` or `project`),
  counts, a progress line while batches stream, `truncated` when capped.
- **Filters:** three toggles — `Definitions`, `References`, `Text matches` (off by default) — and a
  path filter field.
- **Body:** occurrences grouped by file, the file row collapsible, each line with the match
  highlighted. Rendering reuses the Search panel's file-group and line-hit rows (`ui/search.rs`),
  lifted into a kit component both panels call.
- **History:** the last 10 queries, back/forward in the header. A new query replaces the view; it
  does not open a second panel.
- Click or Enter on a row navigates. `F4` / `shift-F4` step to the next or previous occurrence
  without leaving the editor.

### Outline → file structure (left dock)

The existing `PanelKind::Outline` keeps its id, region and `cmd-shift-o`, and changes as follows:

| Today | Proposed |
|---|---|
| flat list, one-based line | nested tree from `Symbol.parent` (impl → methods, class → members, module → items), each node foldable |
| current item guessed as "last definition above the cursor" | exact, from `Symbol.range`; the row is highlighted and scrolled into view as the cursor moves (toggle: "Follow cursor") |
| no filter | a filter field; a match keeps its ancestors visible |
| — | sort toggle: source order / by name |
| — | right-click: "Find occurrences" opens the References panel for that symbol |

Markdown keeps its headings tree through the same path. Fields and enum variants appear as
children; parameters and locals do not (they are T1 navigation targets, not structure).

## 7. Phases

| Phase | Delivers | Main files |
|---|---|---|
| **1** | `kubiq-code` crate with `outline` (+ nesting) and `symbol_at`; the nested Outline with follow-cursor and filter | `crates/kubiq-code/`, `crates/kubiq/src/ui/outline.rs` |
| **2** | T1: vendored `locals.scm`, `resolve_local`; `DefinitionProvider` + `show_document` wired; Ctrl+click and the candidates popover within one file; in-buffer occurrences popover | `crates/kubiq/src/app/editor.rs`, `crates/kubiq/src/ui/viewer/mod.rs` |
| **3** | T2: host `index/symbols`, the `Nav` family, cross-file definitions, receiver narrowing and the supertype records, find references with classification, the References panel, `ProjectSymbols` picker | `crates/kubiq-host/src/index/symbols.rs`, `crates/kubiq-host/src/nav/`, `crates/kubiq-proto/src/nav.rs`, `crates/kubiq/src/ui/references.rs` |

Each phase is usable on its own. Phase 2 already covers parameters and variables, which is what a
reader of a single file wants most.

## 8. Decisions it would add

- **`D256` — Navigation is tree-sitter only.** Navigation answers from scope and tags queries, with
  no language server. Reason: zero install, every grammar Kubiq highlights, works on remote hosts
  with no toolchain, works on code that does not build.
- **`D257` — Navigation is its own wire family.** `FindDefinition` and `FindReferences` do not ride
  the search family, so an editor gesture never supersedes the user's content search.
- **`D258` — `secondary`+click is definition, `secondary`+`shift`+click is occurrences.** One
  candidate jumps, several open a popover; occurrences always open a popover with a path to the
  References panel.
- **`D259` — One leaf crate owns symbol extraction.** The interface (outline, T1) and the host
  (symbol table, classification) call the same `kubiq-code`, so the Outline and the project table
  never disagree about what a definition is.

## 9. Out of scope — LSP

This proposal adds no language server and no LSP client. The `lsp` in gpui-component's API names
the provider traits Kubiq implements with tree-sitter. It does not mean a server process.

Consequences, accepted:

- A method called on a receiver whose type the syntax does not show (`obj.save()` where `obj` comes
  from a call) matches every `save` by name. Ties open the candidates popover rather than jumping.
  Receiver narrowing (§2) removes this where the type is declared.
- Find references for a common name (`get`, `id`, `new`) includes same-named symbols that are not
  the clicked one.
- Overloads, interface and trait dispatch, macros, re-exports and dynamic calls resolve partially or
  not at all.
- Symbols outside the project (standard library, dependencies) are not found.
- No hover types, rename, diagnostics, call hierarchy or go to implementations.

A future LSP integration is a separate proposal. So is reading precomputed SCIP indexes, the middle
ground between this proposal and LSP (`G507`). The `Nav` messages do not reserve a field or a tier
for it.

## 10. Settled questions

| Question | Answer |
|---|---|
| Does Ctrl+click wait for `G438`? | No. The gestures read `secondary()` now (§5) |
| Which languages get locals queries in phase 2? | Java, C#, JavaScript, TypeScript, Go, Rust, Python, PHP, Bash (§2). Later: C, Lua, Swift, Kotlin, C++, Ruby, Elixir, Zig, Scala (§2 table) |
| Are text matches (comments, strings) shown by default? | No. The `Text matches` toggle is off by default (§6) |
| Do agents get navigation as MCP tools? | Yes, outside this proposal's phases: every hosted agent gets the `kubiq-nav` server, with `find_definition`, `find_references` and `project_symbols` over the same lookups ([`../tech/transport-contract.md`](../../tech/transport-contract.md)) |
| Does the proposal include LSP? | No. Excluded explicitly (§9) |

## Related docs

- [`../tech/indexing.md`](../../tech/indexing.md) — the symbol-table plan this proposal builds phase 3 on
- [`../features/workbench-ide.md`](../../features/workbench-ide.md) — the editor, the Outline, the
  navigation keys
- [`../features/workbench.md`](../../features/workbench.md) — the dock, its regions and panel kinds
- [`../tech/transport-contract.md`](../../tech/transport-contract.md) — where the `Nav` family would go
- [`./debugger-proposal.md`](../backlog/debugger-proposal.md) — the host-worker-plus-MCP pattern the `kubiq-nav`
  server follows
