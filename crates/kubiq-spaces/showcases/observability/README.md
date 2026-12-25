# Observability

A Grafana-like dashboard of a simulated shop platform. Nothing leaves the process.

## What it shows

- A toolbar: environment, service, time range, refresh rate and a live mark.
- Four stats with a spark, a change against the window before and a health tone.
- Requests by status, error budget, latency with a threshold, traffic by service or route.
- CPU by host as a heatmap, alerts, services and slow endpoints.
- A drag on a time chart zooms every panel to that window. "Reset zoom" goes back.
- A press on a bar or a row filters by that service. A second press on the chosen service removes the filter.
- Title row: Pause or Resume, Refresh (one second of simulated time) and Reset zoom.

The data has an incident: the payment provider is slow from nine to six minutes before the start.

## Files

| File | Holds |
|---|---|
| `src/main.tsx` | The surface, the clock, the commands |
| `src/sim.ts` | The simulation. Each value is a function of time. No `kubiq` import |
| `src/view/` | The toolbar, the panels and the data model |

## Tests

- `tests/filter.json`: a press on a service filters every panel.
- `tests/zoom.json`: a drag on a chart zooms, and "Reset zoom" goes back.

Setting: `tickMs` (default 1000).

## Cost

Every number crosses through the data model, and only when it changes. A tick takes about 13 ms in a debug build, 24 ms at most. The first draw takes about 100 ms. The heap is near 2.4 MB.

The simulation keeps the points that it computed. Without that, a tick took many times longer. Bucket edges are multiples of the bucket width, so an old bucket does not change.

## Limits

A script does not know the width of the window. The spans of the grid are fixed.
