---
id: wip-agent-figures
title: Agent figures — working notes
kind: wip
status: draft
summary: The state of the agent figures work, the contract that its parts share, and the default choices made on the way.
read_when: you continue the agent figures or the companion canvas
updated: 2026-12-22
---

# Agent figures — working notes

The design is [the proposal](../inbox/agent-figures-proposal.md). These notes hold what it leaves open.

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
