# graph

Boxes and arrows. You write the meaning. Kubiq computes the positions, the sizes and the colours.

- `nodes` (required): an object from id to label, or to `{label, kind, sublabel, path, note, mark}`.
  - `kind`: frontend, backend, database, cloud, security, messagebus, external. It sets the colour and the icon.
  - `path`: a file or a folder of the project. A click opens it.
  - `note`: more text, which the reader sees on request.
  - `mark`: new, changed or problem.
- `edges`: a list of `"a -> b"`, `"a -> b: label"`, `"a <-> b"` or `"a -- b"`, or of `{from, to, label, mark, arrow}`. `arrow` is end, both or none. An end can be a group.
- `groups`: an object from a name to a list of node ids. A list can also name another group.
- `direction`: right, down, left or up. Without it, Kubiq selects right, or down for a wide graph.
- `shape`: {shapes}.
- `steps`: a list to play in order. A step is an id, an edge, a list of them, or `{show, caption}`.

Limits: 200 nodes and 400 edges.

## Example

```json
{"nodes": {"ui": {"label": "Interface", "kind": "frontend", "path": "crates/kubiq"},
           "bus": {"label": "Bus", "kind": "messagebus"},
           "host": {"label": "Coordinator", "kind": "backend"},
           "cli": {"label": "Harness", "kind": "external"}},
 "groups": {"Kubiq": ["ui", "bus", "host"]},
 "edges": ["ui -> bus: PromptAgent", "bus -> host", "host -> cli: stdin"]}
```

## Rules

- Draw one idea. Use 14 nodes or fewer.
- Keep a label to a few words. Put the detail in `sublabel` or `note`.
- Label an edge only if the label adds a fact.
- Draw only what you know from the code or from the user.
- Do not write a colour, a size or a position.
