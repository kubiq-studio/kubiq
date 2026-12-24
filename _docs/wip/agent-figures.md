---
id: wip-agent-figures
title: Agent figures — working notes
kind: wip
status: draft
summary: The state of the agent figures work, the contract that its parts share, and the default choices made on the way.
read_when: you continue the agent figures or the companion canvas
updated: 2026-12-24
---

# Agent figures — working notes

> **Status, 2026-12-24.** The figures and the canvas are in the tree. The canvas is off by default (`D295`). The open
> items are backlog rows `G606` to `G625`. [`../features/chat.md`](../features/chat.md) and
> [`../tech/transport-contract.md`](../tech/transport-contract.md) own the facts.

The design is [the proposal](../inbox/completed/agent-figures-proposal.md). These notes hold what it leaves open.

## The contract

- `crates/kubiq-figure`: a pure leaf. `model.rs` is what the wire and the store hold. The feature `draw` holds
  the layout, the checks and the charts, and only the host turns it on.
- `crates/kubiq-proto/src/figure.rs`: the ids and the records. It re-exports the model.
- `ConvUpdate::Figure` is an upsert by figure id. A revision keeps the id of the figure that it revises.
- `FigureChanged` is a change outside the stream. `FigureShow` is for an agent in a terminal pane.
- `FigureRender` and `FigureRendered` ask one window to draw and to check. They wait in `browser::Commands`.

## Choices

- `replaces` keeps the id. The proposal says that a revision goes in the same card, so a second id adds nothing.
- The host checks the `path` of a node when it draws the figure. The window opens it as any project file.
- A held figure that nothing replaced shows at the end of the turn. A pane has no turn that the host sees, so a
  figure of a pane is never held back.
- The dialog must keep the number of a revision (`FigureRecord::number`), not its index.
- File work of the figures runs under a guard for each agent (`Figures::files`), and what the coordinator asks for
  runs on the thread `kubiq-figures`. The coordinator never waits for a file.
- `state/a2ui/svg/cost.rs` bounds what an `svg` figure costs to draw. A picture of many shapes, each as large as the
  picture, passes and is slow: 1200 of them took 22 seconds at 1200 pixels.

## Known limits

- A finished card does not show the model that drew the figure.
- An agent in a terminal pane cannot send a brief.
- The illustrator does not know the theme, because the host does not read the settings of the interface. Its prompt
  asks for a figure that is easy to read in both themes.
- On Windows, a link that is swapped in and out again while the host opens the `path` of a source is not seen.

## The other formats (phase 4)

- The host reads `blocks`, `excalidraw` and `drawio` with no window, so an error comes back at once. They travel
  as source, and the window reads them again with the same checks.
- `blocks` has seven components: Text, Icon, Row, Column, List, Card and Divider. Everything else is an error.
- Blocks have no picture outside the window. A `preview` answers with a note, and *Copy* gives the source.
- An XML entity or a nesting of more than 80 in a `.drawio` file is an error, in the editor too.
- `Format::needs_window` says which formats the host cannot check alone.

## HTML (phase 5)

- `kubiq_figure::html` is the check, with no new dependency. The host runs it for the agent, and the window runs it
  again. It is an allow-list of elements and at-rules, with limits on the numbers.
- An allocation that fails stops the process, and nothing can catch it. So the limits are on the source, before
  the engine: 2000 elements, 100 deep, 10 000 for a length, 200 tracks, 8 parts in a list, 8 million pixels of images.
- A CSS rule inside another rule is an error. Sixteen nested rules with a few selectors each used
  more than 6 GB in the engine.
- `takumi` gives each shadow a blur of the whole page. A page of 40 cards with a shadow took 58 seconds to
  rasterise. `html_engine/raster.rs` cuts each blur to its shape, and the same page takes 0.9 seconds.
- `resvg` cannot be stopped, so `raster.rs` also limits the area under filters, the open layers, the dots, the tiles
  of a background that repeats, the painted area times the stops of its gradients, the pixels of an image at each
  use, and the depth. It also counts what is in a tile, a mask and a clip. One tile of 9000 px took 21 seconds and
  1.3 GB. Fifty masks inside each other are drawn, and 75 overflow the stack of a debug build.
- **A check and a parser must read the same text.** The SVG check reads the tree of the real parser. The HTML check
  has no parser, so it refuses what a browser and `takumi` read in two ways: `--!>` in a comment, and an end tag of
  `<style>` or `<title>` with more than its name. It refuses `media` on a `<style>`, which `takumi` copies into the
  style sheet. A test puts such pieces in random order and compares the check with `takumi`.
- The host cannot see the interface. `kubiq-app` passes it one flag, and a headless build passes `false`. A
  `--serve` run of a build with an interface offers `html` for the windows that connect to it.

## The illustrator (phase 3, host)

`crates/kubiq-host/src/figures/illustrator.rs` has the queue, the attempts and the thread that drives one run.
The coordinator chooses the account and the model (`illustrator_picks`) and starts the agent.

- The proposal says that every harness can illustrate. Only the native Claude Code can today, because the others
  have no checked way to run without a shell. Another harness fails the figure and says what to do.
- A drawing with findings after the last attempt still shows. A wrong check must not block a figure.
- An illustrator runs in an empty folder of the config root, so it reads no project instructions.
- It stops after 10 minutes, and what it drew so far shows.
- The token meter counts its use in the project and the account of the conversation, under the subagent
  `illustrator`. The meter has no column for the conversation, and the usage line of the chat does not include it.
- The agent that asked does not hear that a figure failed. Only the card says so.
- No test ran a real model. The tests use a harness that is no process.

## Spike: ELK (`elkrs` 0.1.1)

Good. The release build added about 4 MB and built in 90 seconds on two jobs. It has three dependencies.

| Graph | Release | Debug |
|---|---|---|
| 30 nodes, 4 groups | 12 ms | 44 ms |
| 100 nodes, 8 groups | 89 ms | 202 ms |
| 200 nodes, 12 groups, 400 edges | 242 ms | 1.2 s |

`mrtree` and `radial` take 2 ms for 100 nodes. `stress` takes 315 ms. No bad input caused a panic: an unknown
target, an unknown algorithm and text that is not JSON are errors. ELK also places the large grouped graphs that
`dugong` 0.8.0 loses a node on. It is a Cargo feature that `kubiq-app` turns on by default, because the
user chose it (`D294`). The `elk` engine does only `tree` and `radial`. It does not take over a `layered` graph. The
release cost of the default build is not measured again.

## Spike: HTML (`takumi` 2.23.2, `from-html` and `svg-backend`)

Good. A page with a grid, a table, a gradient and shadows took 44 ms in a debug build, and looks like Chromium's
picture of it. It has 96 packages in its lock file. It loads no image, no file and no script.

- The source must be parsed as a document, or the styles of `body` have no effect.
- It loads no system font. Register the fonts, a monospace one included.
- A page can ask for a height of 33 million pixels. The engine must limit the height of the answer.
- A nesting depth of more than 512 is an error, not a panic.

## Spike: the walls of the canvas (C1)

`node _tools/canvas-walls.mjs` serves a hostile stage and counts every contact with local HTTP, UDP and TCP
listeners. A control run without the prelude must leak. If it does not, the probe says that it proves nothing.

| Engine | Result |
|---|---|
| Chromium 159 | Held. The control run leaked through WebRTC, and 16 frames ran their own code. |
| WebKitGTK 2.52 | No frame ran its own code. WebRTC is not proven, because this build has none. |
| WKWebView on macOS, WebView2 on Windows | Not run. This work had no such computer. |

The sandbox and the content policy are not enough. They stop each request and each navigation, but not WebRTC:

- Chromium does not know the `webrtc 'block'` directive.
- The prelude can remove `RTCPeerConnection`, but a `srcdoc` frame or a `javascript:` frame gives a new one.
- `frame-src 'none'` does not stop these two kinds of frame.

What closes it is Trusted Types, with a default policy that refuses markup that can hold a frame. The prelude must
keep its own references to the built-ins. The first version used `RegExp.prototype.test`, and the stage replaced it
and got out. An engine without Trusted Types must not start a stage. That excludes older macOS versions.

The probe reads the prelude, the helper, the page and the policy that ship. It also attacks with static markup, with
templates and shadow roots, and with a page that leaves for another address. With `--chromium` it counts name lookups.

Before the canvas is on by default, open the address that the tool prints in a web panel on macOS and on Windows (`G611`).

## The canvas (phases C2 and C3)

The canvas is built and off by default (`D295`). [Transport contract](../tech/transport-contract.md) has its messages,
its life and its limits, and [The chat panel](../features/chat.md) has its card and its tab.

| Part | Where |
|---|---|
| The store, the turns, the tools and *Save* | `crates/kubiq-host/src/canvas/`, `mcp/canvas.rs` |
| The files of one conversation, shared with the figures | `crates/kubiq-host/src/shelf.rs` |
| The place of a card, for figures and canvases | `crates/kubiq-host/src/figures/placing.rs` (`Feed`, `Cards`) |
| The walls, the helper and the chrome | `crates/kubiq/assets/web/canvas/` |
| The card, the tab and its requests | `crates/kubiq/src/{state,app}/canvas.rs`, `ui/conversation/canvas.rs` |
| The packs | `crates/kubiq-host/src/web_assets/manifest_canvas.rs` |

Choices that differ from the proposal:

- *Pin to chat* accepts an SVG only. The page has 10 seconds after the click to make the picture. A picture that nobody asked for
  goes nowhere.
- The session of an idle canvas agent is in memory only. After a restart, a new session gets the brief, the
  page and the comments.
- A canvas agent stops after 15 minutes in one turn. The page can start five turns in a row with events alone.
- A page has no `document.write`, and its own modules cannot import each other. A module imports the
  libraries of its packs by name.
- The bridge has a second pair of frames, `ToCanvas` and `FromCanvas`. `CommentMode` and `Awake` are not in the proposal.
- A browser can run the stage and the chrome on one thread. So a worker (`watch.js`) also reports a hang.
- The hashes of the packs come from the npm tarballs, so a pack holds no file that jsDelivr makes itself. The CDN check
  did not run (`G621`).

| Pack | Libraries | Licence |
|---|---|---|
| `core` | D3 7.9.2, anime.js 5.1.0, Rough.js 4.6.6 | ISC (BSD-3-Clause for d3-ease), MIT, MIT |
| `diagrams` | mermaid.js 13.0.0, Cytoscape.js 3.35.1, elkjs 0.12.2 | MIT, MIT, EPL-2.0 |
| `charts` | ECharts 6.1.0 | Apache-2.0 |
| `3d` | Three.js 0.188.0 | MIT |

elkjs is offered under EPL-2.0 or GPL-3.0-or-later. Kubiq takes it under EPL-2.0. Each bundle holds the licence texts, and a
saved page carries them too.

## Spike: MCP Apps (M)

Claude Code 2.1.354 offers `io.modelcontextprotocol/ui` with `text/html;profile=mcp-app` in its handshake only when
`CLAUDE_CODE_MCP_APPS_HOST` is set. The variable is not documented. Without it, the handshake names no view support.
The test read the handshake with a small MCP server. It did not run a tool call, so how a view reaches the
`stream-json` output is not known.

Decision: Kubiq does not build on it now. A private switch can change in any release. Look again when the variable is
documented, or when a second harness ships the feature. The stage would need its own origin, because the standard
requires `allow-same-origin`.
