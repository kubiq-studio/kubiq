---
id: feat-workbench-api
title: API mode — requests, environments and responses
kind: feature
status: draft
summary: The rail's opt-in API mode — the project's API sources, each a folder of OpenCollection files, the explorer section and its environment picker, the request tab with its form and its YAML, examples, variables, sealed secrets bound to origins, protected environments, the send, the response view and the masked history, with the `kubiq-http` engine and the host service behind them.
read_when: you are changing the API lens, a request or environment form, how a request file is read or edited, variable resolution, an API secret, a send or its history
updated: 2026-12-22
verified: 2026-12-22
code_anchors: [crates/kubiq-http/src/lib.rs, crates/kubiq-http/src/edit.rs, crates/kubiq-http/src/resolve.rs, crates/kubiq-http/src/client.rs, crates/kubiq-proto/src/api.rs, crates/kubiq-host/src/api/mod.rs, crates/kubiq-host/src/api/send.rs, crates/kubiq-host/src/api/scope.rs, crates/kubiq/src/app/api/mod.rs, crates/kubiq/src/state/api/mod.rs, crates/kubiq/src/ui/api/mod.rs]
depends_on: [feat-workbench, tech-transport, tech-architecture]
review_cycle: monthly
---

# API mode — requests, environments and responses

## Purpose

A person sends HTTP requests from the workbench and reads the answers. A request is a file in the
project, so it goes through git with the code. The format is OpenCollection YAML, so a Bruno
collection opens with no import (`D297`).

## Behaviour

- **The mode is opt-in**, as DB and Storage are. It is a lens of the one Explorer, with the project
  files and an **APIs** section.
- **A source is a collection**: a folder of the project, an absolute folder, or an internal one that
  Kubiq keeps in the project's data directory. Kubiq lists the collections it finds in the project and
  adds none without a click. A removed source keeps its files.
- **A request tab shows one text in two ways**: Request, a form, and YAML. A form change rewrites only
  the block it changes. A change that cannot be made so is refused, and the text stays.
- **A save checks the revision.** If the file changed on disk, the person chooses Reload or Overwrite.
- **An example** holds the fields that differ from the request. The picker in
  the URL row chooses the example that the form shows and Send uses.
- **One environment name** is chosen for the project. Each source uses its environment of that name.
- **A variable** resolves from the request, this machine's value, the secret, the environment and
  what it extends, the folders, the collection, then the built-in values. The first match wins. A
  send with an unresolved variable is refused before the network.
- **A secret** is declared in the environment file and has no value there. The value is sealed on
  this machine and never comes back to the window. The first send to a new origin asks (`D298`). A
  new secret removes the plain value that this machine has for the same name. The text of a secret is
  sent as it is, and a `{{name}}` in it is not a variable.
- **A protected environment** asks before a method other than GET, HEAD and OPTIONS. The mark is
  this machine's. Certificate checks cannot be off there.
- **A send works on the text in the editor**, saved or not. Stop releases the tab at once.
- **The tab is flush rows.** Names and values are a table, with a hairline between cells. The kinds of
  the body and of the auth are pickers in the subtab row. The form takes the height its rows need, up
  to a half. Only a text body has a line to drag between the form and the answer.
- **Every control is a tab stop.** ⌘⏎ sends and `⌘.` stops, `Ctrl` off macOS. ⌘⏎ also sends from
  elsewhere in the window when the request tab is in front, except from the header's search field and
  except when a dialog or a menu is open. In a table, Up and Down change the row, and Enter goes to the next cell and makes a row after the last.
  In a menu, the arrows move, Enter picks and Escape closes.
- **Clone** makes a copy beside the request and opens it. An open tab is copied with the changes that
  are not saved.
- **Download** writes the body's bytes to a path the person picks. A body that Kubiq does not hold
  whole has no download.
- **The response** is a JSON tree, text, an image, or a size. The display stops at 5 MB. The host
  keeps at most 32 MiB of a body.
- **The history** holds the last 50 sends of each request, masked, each body cut at 256 KB.
  The mask covers each secret and each credential of the request, also one typed in the file. A
  linked workspace with its own copy of the collection does not move or remove the history.
- **Scripts do not run.** The request says so. Kubiq sends no auth, basic, bearer and API key. It
  refuses a request with another auth type.

## Contract

`Api` and `ApiEvent` ([transport contract](../tech/transport-contract.md)). The data directory holds
`apis.toml` and `apis/<source>/`. The machine's side, under `local/`, holds `api-values.toml`,
`api-secrets.toml` and `api/history/`.

## Implementation

- **Engine**, `crates/kubiq-http`, a leaf: `read`, `edit::apply`, `resolve::Scope` and
  `resolve::prepare`, `mask::Masker`, `curl`, and `client::Transport` behind the `client` feature.
- **Host**, `crates/kubiq-host/src/api/`: `Api::handle` queues each request on one admin thread, and
  each send gets a thread of its own. `send::send` resolves, checks the origins, checks the protected
  mark, then reads body files and uses the network. `scope::Mask` covers the sent view, the history
  and each message.
- **Interface**: `state/api/` holds the tree and the tabs, `app/api/` the actions and the answers,
  `ui/api/` the section, the tab, the environment form and the settings section. `ui/api/parts.rs`
  holds the flush rows that they are built of. The tab is
  `PanelKind::ApiRequest`, keyed by the source and the path.

## Failure

- A file that is no YAML shows its problem on its row and opens on its YAML.
- An `apis.toml` or `api-values.toml` that cannot be read is refused and stays in place. Reading it
  as empty would drop the protected marks.
- A name that does not resolve stops the send. The message gives each name.
- With no usable keychain, a secret is held for the run only.
- A project that a drone serves gets `Refused`.

## Related docs

- [The workbench](./workbench.md) — the rail, the lenses and the dock
- [Decisions](../tech/decisions.md) — `D297` to `D299`
- [The proposal](../inbox/partial/api-client-proposal.md) — captures, agents, imports and OpenAPI
