# Agent Teams

A board of coding agents. `Simulated` is a team with a fixed seed. `Live` is the agents and the tasks of the
project that the window shows. It shows:

- Agent cards with harness, model, state, tokens and context use, inside task fences.
- A spawn edge from the lead to each agent, and delegates on a rail under their parent.
- An inspector: the conversation, the tools, the spend and a permission to answer.
- A filter by session and by state, `Hide done`, `Rearrange`, and a list of the tasks.
- A drag of a card into another fence gives the agent that task.
- The commands pause and step.
- Live: the real agents in fences of their tasks, a list of the tasks, a new task, and the status of a task.
  Without the permission, or outside Kubiq, the space says so and stays with the simulated team.

## Files

| File | What it holds |
|---|---|
| `src/scene.ts` | The sessions, tasks and agents |
| `src/sim.ts` | The seeded simulation. No `kubiq` import |
| `src/arrange.ts` | The tidy layout. No `kubiq` import |
| `src/draw.ts` | Cards, fences and edges |
| `src/inspector.tsx` | The right panel |
| `src/live.ts` | The live team, in the shape of the simulation |
| `src/live-panels.tsx` | The panels and the empty states of the live side |
| `src/main.tsx` | The toolbar, events and timers |

## Tests

- `tests/permission.json`: answer a permission of the simulated team.
- `tests/live.json`: the live side with fake data of Kubiq: agents, a new task, a switch of project and no project.
- `tests/live-refused.json`: without the permission, the space stays with the simulated team.

## Limits today

- The live side has no conversation, no tools and no tokens, and a request is answered in Kubiq.

- A card has one status dot and badges. It has no ring, no chip in a corner and no tooltip.
- The name is one line and is cut at the card width.
- A dropped card can cover another card. `Rearrange` puts it in order.
- A fence header has no controls of its own.
- An edge does not go round a card. A spawn edge can cross a fence title.
- The filters take one value each.
- The conversation in the inspector is text, not a chat control.
