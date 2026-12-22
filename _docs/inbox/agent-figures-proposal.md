---
id: inbox-agent-figures
title: Proposal — agent figures, a picture an agent draws in the chat
kind: proposal
status: proposal
summary: One MCP tool, `draw_figure`, that puts a diagram, a chart, an SVG picture or a rendered HTML page into the agent chat as a card with a zoom dialog. The agent states meaning and Kubiq computes the layout. The first version uses only the engines already in the tree, and a host registry lets a later build add ELK for layout or an HTML renderer. An optional brief hands the drawing to a background agent.
read_when: you are deciding how an agent shows a picture in a transcript, adding a figure format, choosing a graph layout engine, or choosing how HTML becomes an image
updated: 2026-12-22
depends_on: [feat-chat, tech-ui, tech-transport, tech-architecture, tech-decisions, inbox-a2ui]
---

# Proposal — agent figures

An agent explains a system with prose, and the reader builds the picture in their head. This proposal
lets the agent show the picture. A **figure** is one static picture that an agent draws into its
conversation. The chat shows it as a card, and a click opens it in a large dialog with pan and zoom.

Figures are not interactive in this proposal. §9 says what the design keeps open for that.

## 1. Recommendation

1. Draw ```` ```mermaid ```` fences in the transcript first. This needs no tool and no new message.
2. Add one MCP server, `kubiq-figure`, with one tool, `draw_figure`.
3. Let the agent send **meaning, not coordinates**. Kubiq computes the layout.
4. Build the first version from **the engines already in the tree** (§3). Put layout and HTML behind an
   engine registry, so that a stronger library is an addition and not a rewrite (§4, §5).
5. Let the agent send a `brief` instead of a source. A background agent then draws the figure,
   and the main turn does not wait (§6).

Most of the parts exist. The new work is the layout call, the charts, the figure block and the store.

## 2. What the tree has today

| Part | Where | State |
|---|---|---|
| Zoom dialog with pan, zoom, fit and *Copy image* | `crates/kubiq/src/ui/viewer/zoom_modal.rs` | Built. Takes a GPUI `Image`, not a native painter |
| Mermaid to SVG, cached, off the frame thread | `crates/kubiq/src/state/diagrams.rs` (`merman`) | Built for documents. The transcript shows the fence as code |
| Checked agent SVG | `crates/kubiq/src/state/a2ui/svg.rs` (`sanitize`) | Built. An allow-list, 64 KB and 2000 elements |
| Themed native diagram painter | `crates/kubiq/src/ui/archify/paint.rs` over `kubiq_archify::scene::Scene` | Built. Colours are tokens |
| Diagram server | `crates/kubiq-host/src/mcp/archify.rs` | Built. Works on `.archify` files, opens an editor tab |
| Graph layout with nested groups | `dugong`, a Dagre port, in `Cargo.lock` through `merman` | In the build. Only Mermaid uses it |
| Excalidraw and draw.io painter | `crates/kubiq/src/ui/viewer/scene.rs` over `crates/kubiq-draw` | Built for documents |
| SVG and PNG export of a `Scene` | `crates/kubiq-archify/src/svg.rs` | Built |
| Native blocks from agent JSON | `crates/kubiq/src/ui/a2ui.rs` | Built. Only the sink page uses it |
| PNG returned to a model | `image_result` in `crates/kubiq-host/src/mcp/server.rs` | Built for `kubiq-browser` |

Three gaps matter:

- **No agent format uses automatic layout, except Mermaid.** An Archify architecture component needs `pos`, or `row` and `col`.
  The agent therefore spends tokens on coordinates, and models place boxes badly.
- **SVG zoom is not sharp.** GPUI rasterises an SVG `Image` once, at twice its natural size
  (`SMOOTH_SVG_SCALE_FACTOR` in `vendor/gpui-pre/`). The zoom dialog then scales those pixels.
- **A tool call has no picture content.** `ToolContent` in `crates/kubiq-proto/src/conversation.rs` holds
  `Text` and `Diff` only.

## 3. Three flavours, one tool

| Flavour | `format` | Route | Engine today |
|---|---|---|---|
| **Native canvas** | `graph`, `chart`, `archify` | Source, then layout, then `Scene`, then the Archify painter | `dugong`, `kubiq-archify` |
| **Native drawing** | `excalidraw`, `drawio` | Source, then the existing scene painter | `kubiq-draw` |
| **Native blocks** | `blocks` | A2UI tree, then the existing renderer, display components only | `ui/a2ui.rs` |
| **SVG** | `mermaid`, `svg` | SVG, then `Image` | `merman`, `sanitize` |
| **HTML** | `html` | HTML and CSS, then an image | None. Needs an added engine (§5) |

`blocks` covers most uses of HTML in the first version: cards, tables, columns and lists.

**Native canvas is the default.** It follows the theme, stays sharp at every zoom and costs the fewest
tokens. The tool description states this order: `graph` or `chart`, then `mermaid`, then `blocks`, then
`svg`, then `html`. It lists only the formats that this build can draw.

### The tool

```json
{
  "title": "How a prompt reaches the harness",
  "format": "graph",
  "source": {
    "direction": "right",
    "nodes": {
      "ui":   {"label": "Interface", "kind": "frontend"},
      "bus":  {"label": "Bus", "kind": "messagebus"},
      "host": {"label": "Coordinator", "kind": "backend"},
      "cli":  {"label": "Harness", "kind": "external"}
    },
    "groups": {"Kubiq": ["ui", "bus", "host"]},
    "edges": ["ui -> bus: PromptAgent", "bus -> host", "host -> cli: stdin"]
  }
}
```

| Argument | Meaning |
|---|---|
| `title` | Required. The caption of the card, and its text alternative |
| `format` and `source` | The figure itself. `path` replaces `source` for a file in the project |
| `replaces` | A figure id. The new figure is a revision of that one, in the same card |
| `preview` | `true` returns a PNG, so that the model can check its work. The default is `false` |
| `brief` and `files` | Replace `format` and `source`. A background agent draws the figure (§6) |

The answer is one short line: `figure fig_01J… drawn, 4 nodes, 3 edges, 720x180`. A bad source gives an
in-band error that names the wrong field. The agent corrects it in the same turn.

`source` holds no colour, no font and no coordinate for the native formats. `kind` uses the Archify
component types, so a node gets its colour and its icon from the theme.

**One tool, not one tool per format.** Every tool schema is in the context of every turn. The schema of
`draw_figure` stays small, and `format: "help"` returns the grammar and one example of a named format.

## 4. Layout: Dagre now, ELK as an added engine

**The first version uses `dugong`.** It is MIT or Apache-2.0, it supports nested groups, and the build
compiles it already. Its README says that its API is not a supported product surface. So the version is
pinned together with `merman`, and one module holds every call to it.

**An engine is a host service with one function:**

```rust
pub trait LayoutEngine: Send + Sync {
    fn id(&self) -> &'static str;              // "dagre", "elk"
    fn supports(&self, wants: &Wants) -> bool; // layered, tree, radial, ports, size
    fn layout(&self, graph: &Measured) -> Result<Placed, String>;
}
```

`Measured` holds boxes with sizes, groups and edges. `Placed` holds box positions, group frames and edge
points. No type of an engine library appears in either one.

The engines live in a registry on `kubiq_app::Contributions`, beside `runner_sources` and
`execution_models`. The base seeds `dagre`. A Cargo feature or an edition registers another one. The first
engine that supports the request does the layout, and a setting can name a preferred engine.

**The agent never names an engine.** It states `direction` and `shape` (`layered`, `tree`, `radial`). The same
source draws better after an engine is added, and no prompt changes. A shape without an engine falls
back to `layered`, and the answer says so.

### ELK, when Dagre is not enough

ELK gives better orthogonal routes, ports, and edges between nested groups. elk.js is not needed, because
native Rust ports exist.

| Option | For | Against |
|---|---|---|
| **`elkrs` 0.1.1** | All ELK algorithms. JSON in, JSON out, as in elk.js. Three dependencies | One author, young, about 74,000 lines. Some bad inputs panic by design |
| `merman` feature `layout-elk` | One feature flag on the pinned version. Gives Mermaid the ELK layout | Reached through Mermaid source |
| elk.js in `rquickjs` | The original code | A large script. `rquickjs` is in the interface, not in the host |

These rules apply to every engine:

- Kubiq checks every id and every edge before the call. The call runs under `catch_unwind`.
- A graph has at most 200 nodes and 400 edges. Above that, the answer is an error that asks for less.
- Kubiq measures label text before the layout. `crates/kubiq-archify/src/text.rs` does this for Archify.

### Is EPL-2.0 compatible with the Kubiq licences?

**Yes, as an unmodified dependency, with four duties.** This is an engineering reading, not legal advice.

EPL-2.0 covers the ELK code and changes to it. Its definition of *Modified Works* excludes code that only
links to the library. So Kubiq's own code keeps its licence:

- **Base, Sustainable Use License.** Compatible. `LICENSE` already says that third-party components keep
  their own licences.
- **Studio, proprietary.** Compatible. Section 3.1 permits distribution of a binary under other terms.
- **`crates/agent-manager`, MIT.** Not affected, because it does not depend on the engine.

The duties are these:

1. Ship the EPL-2.0 text and the original notices, and say where the ELK source is available.
2. Publish any change to the ELK code under EPL-2.0. Keep Kubiq code out of those files.
3. State that the Kubiq terms do not limit the EPL rights in that component. The Sustainable Use License
   forbids commercial distribution, and that limit cannot apply to ELK.
4. Disclaim warranty and liability for the ELK contributors. Section 4 also makes a commercial
   distributor answer for its own promises about the product.

**`elkrs` declares Apache-2.0, but its README calls it a port of the ELK source.** A port is probably a
derivative work, so treat it as EPL-2.0. `assets/third-party.json` takes the declared licence, so it needs a
manual correction for this crate. Put ELK behind a Cargo feature, so that a build without it is possible.

### Charts

`chart` takes `type` (`bar`, `line`, `area`, `scatter`, `donut`), `x`, and named `series` of numbers. A small
module computes ticks and marks and writes the same `Scene`. It needs no layout library. The series
colours come from theme tokens.

## 5. HTML, as an added engine

**The tree has no portable way to turn HTML into a picture.** The one route it has is the webview snapshot,
which works on macOS only. The first version therefore does not offer `html`.

The interface defines the seam now, with the same registry shape as the layout engines:

```rust
pub trait HtmlEngine: Send + Sync {
    fn id(&self) -> &'static str;
    fn render(&self, html: &str, width: f32, palette: &Palette) -> Result<Picture, String>; // SVG or PNG
}
```

| Candidate | Judgement |
|---|---|
| **`takumi` 2.23** | First choice. A Rust library, MIT or Apache-2.0. HTML and CSS to SVG or raster, with flex, grid and tables. No browser |
| `blitz` 0.3 beta | Second choice. More complete CSS, but beta and a large dependency tree |
| Webview snapshot | macOS only today (`G483`). The page can run scripts |
| Headless Chrome or Edge | A large process with an unknown version |
| Servo | Too large for a still picture ([`servo-engine.md`](../references/servo-engine.md)) |

An engine that returns SVG shares the zoom route of §8. The palette reaches the page as CSS variables
(`--bg`, `--text`, `--accent`). When an engine is registered, the tool lists `html`.

## 6. Tokens, and who draws

Two costs exist: the source that the model writes, and the turn that waits for it. The estimates below
are orders of magnitude, not measurements.

| Figure | Source size | Who draws |
|---|---|---|
| `graph`, `chart`, `mermaid` | 100 to 500 tokens | The main agent, inline |
| `blocks`, small `svg` | 500 to 1500 tokens | The main agent, or a brief |
| `html`, large `svg`, anything that needs a visual check | 2000 tokens and more, for each attempt | A brief |

**A delegate is not free.** It starts with a system prompt and reads files again. For a small graph, the
delegate costs more than the source. So the compact formats are the first saving, and the delegate is the
second.

### The illustrator

`draw_figure` with a `brief` works as follows:

1. The host creates the figure with the state `Drawing` and answers at once with its id.
2. The chat shows a placeholder card. The main agent continues its turn.
3. The host starts a background agent, the **illustrator**, with the brief, the named files and the theme.
4. The illustrator calls `draw_figure` with `preview: true`, looks at the PNG and corrects the figure. It
   has at most three attempts.
5. The card changes to the figure, or to an error with a *Retry* button.

**Kubiq runs it, not the harness.** Harnesses define subagents in different ways, and some have none. The
host already starts an agent with an injected server for project discovery
(`crates/kubiq-host/src/discovery/`). The illustrator uses the same shape and works for every harness.

These limits apply:

- It runs on the account and the harness of the agent that asked.
- **Its model fits the figure.** A small model draws a complex figure badly, and repeated attempts cost more
  than one good one. The default is the model of the agent that asked. The brief carries `detail`: `simple`
  or `rich`. A `simple` brief uses the fast model, if the definition names one.
- An agent definition named `illustrator` can state another harness, a model and a fast model. Kubiq does
  not guess which model of a harness is good.
- The illustrator cannot send a `brief`, so it cannot start another one.
- Two illustrators run at the same time in one project. Others wait.
- Its token use counts on the conversation that asked, as a delegate's use does. The card shows the model.
- The main agent receives no picture. It knows the id and the brief, and can send `replaces` later.

A harness subagent can also call `draw_figure` itself. That needs no extra work.

## 7. How a figure travels

```text
agent -- tools/call --> kubiq-figure (host) -- check, engine --> figure store
                              |                                      |
                              +-- "figure fig_..." --> harness       |
                                          |                          |
             tool result in the transcript stream                    |
                                          v                          |
                      conversation pump finds the id <---------------+
                                          |
                                          +-- ConvUpdate::Figure --> window draws the card
```

**A new pure crate, `crates/kubiq-figure`.** It holds the formats, the checks, the engine trait, the `dagre`
engine and the charts. It writes a `kubiq_archify::scene::Scene`. It has no GPUI.

**The host computes the layout once and sends the `Scene`.** A `Scene` can be serialised already, and its
colours are tokens. The interface needs no layout engine, so two machines with different engines draw the
same figure. A theme change needs no message. The other formats travel as source, and the interface
draws them with the engines it has.

**The tool result anchors the figure.** An MCP call names the agent but not the tool call. A guess from the
last block can be wrong. The answer text carries the figure id, and the pump in
`crates/kubiq-host/src/conversation.rs` sees that text in the tool result. It then knows the exact call and
the exact subagent. It accepts only an id that this agent's store holds. A figure that no result claims
before the turn ends goes to the end of the turn.

**The figure is a block of its own.** `ConvUpdate::Figure` becomes `ConvBlock::Figure`. A tool call can fold
into a run of similar calls, and a figure must stay visible.

**A subagent's figure also shows in the main transcript**, at the call that started the subagent. The reader
looks at one transcript at a time, and would miss it otherwise.

**The store is `<kubiq root>/sessions/<agent id>/figures/`**, beside `conversation.json`. One JSON file holds
the source, the `Scene`, the engine id, the revisions and the state. A new engine does not move an old
figure. A resumed conversation replays its tool results, so the same rule finds the same figures. When the conversation is deleted, its figures go with it. *Save to project* is how
a user keeps one.

**A preview needs a window.** `preview: true` uses the round trip that `browser_screenshot` uses, because
rendering belongs in the interface (`D44`). With no window, the tool answers without a picture and says so.

**A terminal pane has no transcript.** An agent in a pane gets the same tool. Its figure opens as an editor
tab, as `archify_render` does today.

## 8. The card and the zoom

- The card shows the title, the figure and a small toolbar on hover: *Zoom*, *Copy* and *Save to project*.
  The dialog has the same controls.
- *Copy* puts a PNG on the clipboard. Its menu also offers *Copy as SVG* and *Copy source*.
- *Save to project* writes the source, an SVG or a PNG, at a path that the user confirms.
- The figure fits the width of the chat. Its height has a limit of 420 px, and the card fades the rest.
- The figure's size is in the message, so the row has its final height before the picture is ready.
- A click opens the near-fullscreen dialog. A figure with revisions shows *Previous* and *Next* there.
- The transcript keeps the mouse wheel. Only the dialog zooms.

**The dialog needs two changes.** `ImageZoom` becomes a choice between an image and a `Scene`, because the
native painter already draws on the shared camera. For an SVG, the dialog renders the picture again at
the new scale when the zoom settles, up to 4096 px on the long side.

**A failure is visible.** A figure that cannot be drawn shows its reason, its source and a button, *Ask the
agent to correct it*.

### Safety

The source is untrusted, because a file or a web page can influence the model.

- `svg` passes through `sanitize`. That list lacks the arrowhead attributes, such as `marker-end` and
  `refX`. Add them, with local references only.
- `html` runs no script. The renderer gets no network access and no file access. Only `data:` images work.
- `blocks` admits display components only. A button or a field gives an error.
- The host limits a source to 64 KB, a conversation to 200 figures, and a layout to two seconds.

## 9. What stays open for interaction

This proposal builds none of these. It avoids choices that prevent them:

- A `Scene` keeps its groups and their hit areas. A later version can open a file from a node, or send
  "explain this node" as a prompt.
- `blocks` is A2UI, which has actions. [`a2ui-proposal.md`](./a2ui-proposal.md) covers the return path.
- A figure has an id and revisions. "Change the figure" is a new revision, not a new kind of object.

## 10. Phases

| Phase | Content | New library |
|---|---|---|
| **1. Fences** | Closed Mermaid fences draw in the transcript, with the zoom button. Sharp SVG zoom | None |
| **2. Figures** | `kubiq-figure`, the server, the store, the card, the dialog, *Copy* and *Save*. Formats `graph`, `chart`, `mermaid`, `svg`. The engine registry, with `dagre` | None. `dugong` becomes a direct dependency |
| **3. Illustrator** | `brief`, the placeholder, `preview`, the model choice | None |
| **4. More formats** | `blocks`, `archify`, `excalidraw`, `drawio` | None |
| **5. Added engines** | A spike and then an engine for each: `elk` and `html` | `elkrs`, `takumi` |

Phase 1 is useful alone. Phases 3, 4 and 5 depend on phase 2 and not on each other. The phase 5 spikes
measure build time, binary size, layout time at 30, 100 and 200 nodes, and panics on bad input.

## 11. Settled by the user

1. The first version uses what the tree has. Advanced libraries come later, through the engine registries.
2. Every agent gets the tool. `kubiq-figure` is in `ALWAYS_MCPS`, with one switch in the settings.
3. The illustrator uses the account of the agent that asked, with the model that fits the figure.
4. A figure stays with its conversation. The card offers *Save to project* and *Copy*.
