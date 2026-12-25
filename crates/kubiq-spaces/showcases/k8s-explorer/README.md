# K8s Explorer

A Lens-like explorer on a simulated cluster. Nothing leaves the process.

## What it shows

- Left: a tree of clusters, namespaces and kinds, with counts and health tones.
- Centre: a table of pods, deployments, services, nodes, config maps or events. You can sort it, filter it and show only problems.
- Under the pod table: the log of the chosen pod. It follows new lines.
- Right: the details of the chosen object, with Overview, YAML and Events.
- Actions: restart or delete a pod (with a confirm), scale or restart a deployment, cordon a node.
- Title row: Pause or Resume, and Refresh (one tick).
- The simulation runs a crash loop, a rolling update with a surge and a node under memory pressure.

## Files

| File | Holds |
|---|---|
| `src/main.tsx` | Surfaces, layout, commands, the tick |
| `src/sim.ts` | The seeded cluster. No `kubiq` import |
| `src/view/` | The tree, the table and log, the details, the YAML text |

## Tests

- `tests/scale.json`: scale a deployment and cordon a node.
- `tests/filter.json`: filter the pods by name, and show a cluster that is offline.

Settings: `seed` (default 7), `tickMs` (default 1000). The tests use names that depend on the seed.

## Cost

A tick sends about 4 kB of rows, 1.4 kB of log and 1.5 kB of detail components. The longest tick step in 32 s was 13 ms in a debug build. The first step is about 55 ms. The heap stays near 1.4 MB.

## Limits

A script does not know the width of a panel. Columns cannot hide at 1100 px, and long pod names lose their middle there.
