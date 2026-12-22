---
id: inbox-agent-figures
title: Proposal — agent figures, a picture an agent draws in the chat
kind: proposal
status: proposal
summary: One MCP tool, `draw_figure`, that puts a diagram, a chart, an SVG picture or a rendered HTML page into the agent chat as a card with a zoom dialog. The agent states meaning and Kubiq computes the layout with a native ELK port. Three rendering routes cover SVG, HTML and native drawing, and an optional brief hands the drawing to a cheaper background agent.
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
3. Let the agent send **meaning, not coordinates**. Kubiq computes the layout with ELK.
4. Support the three flavours as three rendering routes behind that one tool (§3).
5. Let the agent send a `brief` instead of a source. A cheaper background agent then draws the figure,
   and the main turn does not wait (§6).

Most of the parts exist. The new work is the layout pass, the figure block, the store and the HTML route.

## 2. What the tree has today

| Part | Where | State |
|---|---|---|
| Zoom dialog with pan, zoom, fit and *Copy image* | `crates/kubiq/src/ui/viewer/zoom_modal.rs` | Built. Takes a GPUI `Image`, not a native painter |
| Mermaid to SVG, cached, off the frame thread | `crates/kubiq/src/state/diagrams.rs` (`merman`) | Built for documents. The transcript shows the fence as code |
| Checked agent SVG | `crates/kubiq/src/state/a2ui/svg.rs` (`sanitize`) | Built. An allow-list, 64 KB and 2000 elements |
| Themed native diagram painter | `crates/kubiq/src/ui/archify/paint.rs` over `kubiq_archify::scene::Scene` | Built. Colours are tokens |
| Diagram server | `crates/kubiq-host/src/mcp/archify.rs` | Built. Works on `.archify` files, opens an editor tab |
| Native blocks from agent JSON | `crates/kubiq/src/ui/a2ui.rs` | Built. Only the sink page uses it |
| PNG returned to a model | `image_result` in `crates/kubiq-host/src/mcp/server.rs` | Built for `kubiq-browser` |

Three gaps matter:

- **No engine lays out a free graph.** An Archify architecture component needs `pos`, or `row` and `col`.
  The agent therefore spends tokens on coordinates, and models place boxes badly.
- **SVG zoom is not sharp.** GPUI rasterises an SVG `Image` once, at twice its natural size
  (`SMOOTH_SVG_SCALE_FACTOR` in `vendor/gpui-pre/`). The zoom dialog then scales those pixels.
- **A tool call has no picture content.** `ToolContent` in `crates/kubiq-proto/src/conversation.rs` holds
  `Text` and `Diff` only.

## 3. Three flavours, one tool

| Flavour | `format` | Route | Best for |
|---|---|---|---|
| **Native canvas** | `graph`, `chart`, `archify` | Source, then layout, then `Scene`, then the Archify painter | Architecture, dependencies, flows, numbers |
| **Native blocks** | `blocks` | A2UI tree, then the existing renderer, display components only | Comparison cards, option lists, summaries |
| **SVG** | `mermaid`, `svg` | SVG, then `Image` | Sequence, state, ER and Gantt diagrams, free drawing |
| **HTML** | `html` | HTML and CSS, then an image | UI mock-ups, rich tables, one-page layouts |

**Native canvas is the default.** It follows the theme, stays sharp at every zoom and costs the fewest
tokens. The tool description states this order: `graph` or `chart`, then `mermaid`, then `blocks`, then
`svg`, then `html`.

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

## 4. Layout: ELK without JavaScript

elk.js is the Java ELK compiled to JavaScript. Kubiq does not need that step, because native Rust ports
exist.

| Option | For | Against |
|---|---|---|
| **`elkrs` 0.1.1** | All ELK algorithms. JSON in, JSON out, the same shape as elk.js. Three dependencies. Its README reports exact parity with ELK 0.11.0 | One author, young, about 74,000 lines. Some bad inputs panic by design |
| `merman` feature `layout-elk` | In the `merman` version that the tree pins. Gives Mermaid the ELK layout too | Its layout is reached through Mermaid source |
| `dugong` (Dagre port) | In `Cargo.lock` already, through `merman` | Weaker nested groups and edge routes |
| elk.js in `rquickjs` | The reference code | A JavaScript engine and a large script for a pure function |

**Take `elkrs`, behind one function.** `layout(graph) -> positions` is the whole interface, so `dugong` can
replace it. ELK `layered` with orthogonal edges and `INCLUDE_CHILDREN` covers nested groups with edges
between them. `mrtree` covers trees, and `radial` covers mind maps.

Three rules apply:

- Check every id and every edge before the call, and run the call under `catch_unwind`.
- Limit a graph to 200 nodes and 400 edges. Above that, answer with an error that asks for a smaller graph.
- Measure label text before the layout, so that ELK gets the true box sizes.
  `crates/kubiq-archify/src/text.rs` measures text for Archify.

**Licence check, before any merge.** ELK is EPL-2.0. `elkrs` declares Apache-2.0 but describes itself as a
port of the ELK source. The `merman` README says that its ELK code carries EPL-2.0 notices. Treat both as
EPL-2.0 until someone confirms otherwise. This matters most for the closed Studio edition.

### Charts

`chart` takes `type` (`bar`, `line`, `area`, `scatter`, `donut`), `x`, and named `series` of numbers. A small
module computes ticks and marks and writes the same `Scene`. It needs no layout library. The series
colours come from theme tokens.

## 5. HTML without a browser

| Option | macOS | Windows | Linux | Judgement |
|---|---|---|---|---|
| Snapshot of the embedded webview | Built | Not wired (`G483`) | No embedded webview | Rejected. Not portable, and the page runs scripts |
| Headless Chrome or Edge | If installed | Edge | If installed | Rejected as the base. A large process and an unknown version |
| Servo | Yes | Yes | Yes | Rejected. Too large for a still picture ([`servo-engine.md`](../references/servo-engine.md)) |
| `blitz` 0.3 beta | Yes | Yes | Yes | Second choice. Beta, with a large dependency tree |
| **`takumi` 2.23** | Yes | Yes | Yes | **Chosen, after a spike** |

`takumi` is a Rust library, MIT or Apache-2.0. It turns HTML and CSS into a raster image or an SVG, with
block, flex, grid and table layout. It has no browser. **Ask it for SVG**, so that HTML and SVG figures share
one route and one zoom.

The library runs no script. An agent that needs a script-driven chart library must use `chart`. Kubiq
gives the renderer the palette as CSS variables (`--bg`, `--text`, `--accent`), so a page can follow the
theme.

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

- An agent definition named `illustrator` states the harness, the account and the model. The user can edit
  it. A small model is the default.
- The illustrator cannot send a `brief`, so it cannot start another one.
- Two illustrators run at the same time in one project. Others wait.
- Its token use counts on the conversation that asked, as a delegate's use does.
- The main agent receives no picture. It knows the id and the brief, and can send `replaces` later.

A harness subagent can also call `draw_figure` itself. That needs no extra work.

## 7. How a figure travels

```text
agent -- tools/call --> kubiq-figure (host) -- check, layout --> figure store
                              |                                      |
                              +-- "figure fig_..." --> harness       |
                                          |                          |
             tool result in the transcript stream                    |
                                          v                          |
                      conversation pump finds the id <---------------+
                                          |
                                          +-- ConvUpdate::Figure --> window draws the card
```

**A new pure crate, `crates/kubiq-figure`.** It holds the formats, the checks, the layout and the charts, and
it writes a `kubiq_archify::scene::Scene`. It has no GPUI. The host uses it to check a source. The interface
uses it to draw one. Each side computes the same layout from the same source, so the bus carries the source
and not the picture. A theme change needs no message.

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
the source, the revisions and the state. A resumed conversation replays its tool results, so the same rule
finds the same figures. When the conversation is deleted, its figures go with it. *Save to project* is how
a user keeps one.

**A preview needs a window.** `preview: true` uses the round trip that `browser_screenshot` uses, because
rendering belongs in the interface (`D44`). With no window, the tool answers without a picture and says so.

**A terminal pane has no transcript.** An agent in a pane gets the same tool. Its figure opens as an editor
tab, as `archify_render` does today.

## 8. The card and the zoom

- The card shows the title, the figure and a small toolbar on hover: *Zoom*, *Copy image*, *Copy source*,
  *Save to project*.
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

| Phase | Content | Result |
|---|---|---|
| **0. Spikes** | `elkrs`: build time, layout time for 30, 100 and 200 nodes, panics on bad input, licence. `takumi`: ten agent-written pages, binary size, fonts | A decision on both libraries |
| **1. Fences** | Closed Mermaid fences draw in the transcript, with the zoom button. Sharp SVG zoom | Pictures in the chat, at no tool cost |
| **2. Native figures** | `kubiq-figure`, the server, `graph`, `chart`, `mermaid`, `svg`, the store, the card, the dialog | The feature, for all harnesses |
| **3. Illustrator** | `brief`, the placeholder, `preview`, the definition and its settings | Large figures leave the main context |
| **4. HTML and blocks** | `html` through `takumi`, `blocks` through A2UI, `archify` by path | All three flavours |

Phase 1 is useful alone. Phase 2 does not depend on phase 3 or on phase 4.

## 11. Decisions for the user

1. **Who gets the tool?** The proposal puts `kubiq-figure` in `ALWAYS_MCPS`, with one switch in the settings.
   The other choice is an explicit entry in each agent definition, as for `kubiq-archify`.
2. **Which account pays for the illustrator?** The proposal uses the account of the agent that asked, with
   the smallest model of that harness.
3. **Is an EPL-2.0 library acceptable in the Studio edition?** If it is not, `dugong` is the layout engine,
   and nested groups look worse.
4. **Do figures belong in the project?** The proposal keeps them with the conversation, and *Save to
   project* writes a file. The other choice writes each one under `.kubiq/figures/`.
