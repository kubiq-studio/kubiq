---
id: inbox-agent-figures
title: Proposal — agent figures and the companion canvas
kind: proposal
status: proposal
summary: One MCP tool, `draw_figure`, that puts a diagram, a chart, an SVG picture or a rendered HTML page into the agent chat as a card with a zoom dialog. The agent states meaning and Kubiq computes the layout. The first version uses only the engines already in the tree, and a host registry lets a later build add ELK for layout or an HTML renderer. An optional brief hands the drawing to a background agent. It also lists the tested fixes for the Mermaid render, and it adds a companion web canvas, a live page that a dedicated agent keeps drawing beside the chat.
read_when: you are deciding how an agent shows a picture in a transcript, adding a figure format, choosing a graph layout engine, choosing how HTML becomes an image, improving the Mermaid render, or designing a live web canvas for an agent
updated: 2026-12-22
depends_on: [feat-chat, tech-ui, tech-transport, tech-architecture, tech-decisions, inbox-a2ui]
---

# Proposal — agent figures

An agent explains a system with prose, and the reader builds the picture in their head. This proposal
lets the agent show the picture. A **figure** is one static picture that an agent draws into its
conversation. The chat shows it as a card, and a click opens it in a large dialog with pan and zoom.

Figures are not interactive in this proposal. §9 says what the design keeps open for that. A second,
parallel part adds a **canvas**: a live web page that a dedicated agent keeps drawing (§11).

## 1. Recommendation

1. Draw ```` ```mermaid ```` fences in the transcript first. This needs no tool and no new message.
2. Add one MCP server, `kubiq-figure`, with one tool, `draw_figure`.
3. Let the agent send **meaning, not coordinates**. Kubiq computes the layout.
4. Build the first version from **the engines already in the tree** (§3). Put layout and HTML behind an
   engine registry, so that a stronger library is an addition and not a rewrite (§4, §5).
5. Let the agent send a `brief` instead of a source. A background agent then draws the figure,
   and the main turn does not wait (§6).
6. **Correct the Mermaid render before the chat shows it** (§10). Today a class diagram can state the wrong
   relation. The pinned version can draw all of it well with other settings.
7. Build the companion canvas as a separate track (§11). It shares the illustrator and nothing else.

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
| Headless Chrome, Edge or Servo | Too large for a still picture ([`servo-engine.md`](../references/servo-engine.md)) |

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
- A harness subagent can also call `draw_figure` itself. That needs no extra work.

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

## 10. Mermaid: make the current render good

A comparison drew six diagrams (flowchart, state, ER, class, sequence, Gantt) in light and dark. One side
was `crates/kubiq/src/state/diagrams.rs` as it is. The other was mermaid.js 11.17.2 in Chromium.

**The renderer is not the problem. The way that Kubiq calls it is.** The pinned `merman` 0.8.0 comes close to
mermaid.js after the changes below. Each change ran in a test program, not yet in Kubiq.

| Defect today | Cause | Fix | Result |
|---|---|---|---|
| Text overflows its box, and class and ER rows do not align | Widths are estimates. The painted font is another one | Measure with the font that GPUI paints: `DeterministicTextMeasurer::with_width_callback`, and the same `fontFamily` in the config | Fixed |
| **Class diagrams state the wrong relation.** Aggregation shows as composition, and the inheritance triangle is filled | The CSS parser of `resvg` does not support `[id$=…]`, so it drops the rule that empties the marker | A postprocessor removes those selectors and keeps the class selector beside them. Do not strip `!important` | Fixed |
| Dark borders fade to nothing, and class divider lines are missing | The dark theme strokes boxes with a gradient | Theme `base`, `look: classic`, and `themeVariables` from Kubiq tokens | Fixed |
| State boxes are almost twice too wide, and flowchart labels wrap early | The defaults of `merman` 0.8.0: `minNodeWidth` and `wrappingWidth` are 120 | `minNodeWidth: 0` for both, and `wrappingWidth: 200` for flowcharts | Fixed |
| Gantt dates overlap | The width is fixed at 800 px | `gantt.useWidth`, from the length of the time axis | Fixed at 1200 px |
| A label on a return edge sits near the end of the edge | The layout in `merman` | None in Kubiq. Report it to the project | Open |

Two more rules apply:

- **The colours come from tokens**, so a diagram matches the window and not the purple default theme.
- `RENDERER` in `diagrams.rs` is part of the cache key. Each step that changes the output changes that string.
  The token values enter the key too.

**A corpus stops regressions.** Keep the six sources and more families under the test assets. A test checks
facts in the SVG: no text is wider than its box, aggregation markers are hollow, and no stroke is a gradient.
A `just` recipe draws the side-by-side sheet for a person to review.

**The upgrade is a separate step.** `merman` 0.13.1 has native themes, a line-width callback and its own `layout-shoal`.
It was not compared: with default features it refused five of the six diagrams, and it needs `parity-svg` or
another configuration. Upgrade only if the corpus is better than the tuned 0.8.0.

The test used `resvg` and the fonts of a Linux container. GPUI uses its own copy of the renderer, so the first
step in Kubiq is to repeat the sheet there.

## 11. The companion canvas

A figure is one finished picture in the transcript. A **canvas** is a live page beside the chat that changes
while the work continues: an animated flow, a chart that grows, a diagram that gains a part in each turn.

**The two run in parallel.** They have separate servers and separate stores, and neither one needs the other.
They meet in one place: *Pin to chat* turns the current view of a canvas into a figure.

| | Figure | Canvas |
|---|---|---|
| Where | A card in the transcript | A tab, or a window of its own |
| Life | One picture, with revisions | Open until the user closes it |
| Drawn by | Kubiq's native engines | JavaScript libraries in a web page |
| Author | The main agent or an illustrator | A canvas agent that stays available |

### The open channel

```text
main agent -- canvas(open | send | status | close) --> host -- message --> canvas agent
                                               ^                      |
                                               |          canvas_write, canvas_patch,
                                               |          canvas_data, canvas_look
                                               |                      v
user <---- tab or window <---- bridge <---- interface <-------- canvas store
  |                                                                   ^
  +-- types in the canvas, clicks an element ---> canvas agent -------+
```

The server `kubiq-canvas` gives each side only its own tools.

- **The main agent gets one tool, `canvas`.** `open` takes a title and a brief. `send` takes one short message,
  such as "the cache now sits before the store". Both answer at once with the canvas id. The main agent
  never sees page code.
- **The canvas agent gets four tools.** `canvas_write` creates files. `canvas_patch` replaces text in one file.
  `canvas_data` sends new values to the page without a change of code. `canvas_look` returns a picture and
  the console errors.
- **The user has a prompt line under the canvas.** It goes to the canvas agent, so the main conversation
  does not stop and does not grow.

The canvas agent is an illustrator (§6) that lives longer. The same rules give its account, its model and its token count.
The host queues messages and joins those that wait. After ten idle minutes it stops the process and keeps the
harness session. The next message resumes it. One conversation has at most three canvases, and one agent for each.

`send` is one-way. When the canvas agent finishes, the card in the chat shows one status line. The main agent
reads that line with `canvas(status)` when it needs it.

### The page and its libraries

The canvas is a new web panel tenant, `canvas`. It uses the loopback origin, the panel token, the typed frames and the
hash-verified bundles that Excalidraw and draw.io use (`D105`, `D106`). It is not a `kubiq-browser` page, because
that browser opens any site and has no document of its own.

The libraries come in **packs**. A pack downloads once, on its first use, and then works offline. The page
declares its packs, and an import map gives them short names. No page loads a library from the network.

| Pack | Libraries | Licence |
|---|---|---|
| `core`, always present | D3, anime.js, Rough.js | ISC, MIT, MIT |
| `diagrams` | mermaid.js, Cytoscape.js, elk.js | MIT, MIT, EPL-2.0 |
| `charts` | ECharts | Apache-2.0 |
| `3d` | Three.js | MIT |
| Later: `flow`, `math` | React Flow with React, KaTeX | MIT |

- elk.js is offered under EPL-2.0 or GPL-3.0. Kubiq chooses EPL-2.0, with the duties of §4.
- **GSAP is not in a pack.** It has its own free licence and not an open-source one, so somebody must read its terms
  first. anime.js covers the same need. p5.js is LGPL-2.1 and stays out for now.
- `core` includes a small Kubiq helper: theme variables, `kubiq.onData`, `kubiq.emit`, `kubiq.snapshot`, and
  steps with *Back* and *Next*. Four templates (animated flow, live chart, layered diagram, timeline) start a
  page from a few lines, which saves most of the tokens.

**The canvas also gives real mermaid.js.** A diagram that the native renderer draws badly can open there.

### Isolation

The agent writes the JavaScript, so the page is untrusted code. The existing tenants run code that Kubiq chose.
This difference needs three walls:

1. **The page runs in an inner frame, the stage**, with `sandbox="allow-scripts"` and no `allow-same-origin`. The
   outer chrome page holds the bridge token. The stage cannot read it.
2. **The stage has no network.** Its policy has `connect-src 'none'` and `form-action 'none'`, and it loads scripts only from
   the pack routes. The policy of the chrome limits `frame-src` to the stage route, so the stage cannot leave
   for another address. `unsafe-eval` is permitted in the stage only.
3. **The stage and the chrome exchange five messages**: `scene`, `data`, `event`, `snapshot`, `error`. The chrome
   checks the type and the size of each one, and limits the rate.

**This needs a decision that extends `D105`.** `D105` says that frames are documents, not commands. The canvas keeps that:
the agent changes files in the store, and the page receives the new document or the new values. The new part
is a document that contains code, and the walls above are the condition for it. The page gets no path, no file and
no tool.

An `event` from the page is data for the canvas agent and never an approval. The page cannot start a turn of the main
agent. A page that stops answering for five seconds gets a *Reload* button, and the last good revision stays available.

### Look, keep, share

- **`canvas_look` uses a picture that the page makes of itself**, from its SVG or its `<canvas>`. So it works without the
  webview snapshot, which only macOS has. A page built from plain HTML gives only the console errors elsewhere.
- The store is `<kubiq root>/sessions/<agent id>/canvas/<id>/`: the files, the data and the revisions. Each
  `canvas_write` and `canvas_patch` is a revision, and the user can go back.
- *Save to project* writes the folder and one HTML file with its libraries inside.
- **On Linux the canvas opens in the external browser**, as the other web panels do. The channel is the same.

## 12. Phases

| Phase | Content | New library |
|---|---|---|
| **1. Fences** | The Mermaid fixes and the corpus (§10). Then closed Mermaid fences draw in the transcript, with the zoom button. Sharp SVG zoom | None |
| **2. Figures** | `kubiq-figure`, the server, the store, the card, the dialog, *Copy* and *Save*. Formats `graph`, `chart`, `mermaid`, `svg`. The engine registry, with `dagre` | None. `dugong` becomes a direct dependency |
| **3. Illustrator** | `brief`, the placeholder, `preview`, the model choice | None |
| **4. More formats** | `blocks`, `archify`, `excalidraw`, `drawio` | None |
| **5. Added engines** | A spike and then an engine for each: `elk` and `html` | `elkrs`, `takumi` |
| **C1. Canvas spike** | The stage, its walls, and the `core` pack, on macOS, Windows and a Linux browser | D3, anime.js, Rough.js |
| **C2. Canvas** | `kubiq-canvas`, the canvas agent, the store, the tab, the prompt line, *Pin to chat* | None |
| **C3. Packs** | `diagrams`, `charts`, `3d`, the templates, the saved HTML file | The rest of §11 |

Phase 1 is useful alone. The C phases run in parallel with the others. C2 needs the illustrator of phase 3, or
builds that part first, and *Pin to chat* needs phase 2. The C1 spike must prove that the stage cannot reach the
bridge or the network, including through WebRTC and navigation. If it can, the canvas stops there.
Phases 3, 4 and 5 depend on phase 2 and not on each other. The phase 5 spikes measure build time, binary size, layout time at 30, 100 and 200 nodes, and panics on bad input.

## 13. Settled by the user

1. The first version uses what the tree has. Advanced libraries come later, through the engine registries.
2. Every agent gets the tool. `kubiq-figure` is in `ALWAYS_MCPS`, with one switch in the settings.
3. The illustrator uses the account of the agent that asked, with the model that fits the figure.
4. A figure stays with its conversation. The card offers *Save to project* and *Copy*.
5. The Mermaid render improves as part of this work.
6. The canvas is a companion to the embedded figures. It runs in parallel and does not replace them.
