# Mixed Desk

One desk where each panel uses the surface that fits it. It shows:

- **Canvas:** the map of ten services.
- **Live HTML:** the traffic as particles, in WebGL, or in 2D when WebGL is absent.
- **A2UI:** the tree of teams in the left dock, the table and the log.
- **HTML as pictures:** the report in the right dock.
- One selection for all panels. Choose a service in any of them.
- Commands that add a canvas, a page or a form beside the panels, and one that resets the layout.

## Files

| File | What it holds |
|---|---|
| `src/platform.ts` | The services, their links and the simulation. No `kubiq` import |
| `src/main.tsx` | The surfaces, the layout and the commands |
| `web/flow.*` | The particles |
| `web/report.*` | The report |

The permission `web:live` is for the particles.

## Tests

- `tests/selection.json`: one selection goes over all panels.
- `tests/panels.json`: add a form that changes the simulation.

## Limits today

- `fit()` keeps 40 px free on each side. In a low panel the script computes the view itself.
- A panel cannot say its least size, so many added panels become too small.
