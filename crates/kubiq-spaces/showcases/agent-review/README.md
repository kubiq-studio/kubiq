# Agent Review

A desk to review the work of five agents. Everything is simulated. It shows:

- The agents and their tasks, with a filter for those that wait for you.
- The changed files and the diff of the chosen work.
- Approve, ask for changes with a text, or answer a question of an agent.
- The plan, the timeline and the spend of the chosen work.

The simulation starts to move after four seconds. "Pause agents" stops it. "Next that waits" (`alt+n`) goes to the next one.

## Files

| File | What it holds |
|---|---|
| `src/work.ts` | The jobs: plans, events and diffs |
| `src/sim.ts` | The state of the agents. No `kubiq` import |
| `src/main.tsx` | The panels and commands |

## Tests

- `tests/approve.json`: approve the work of an agent.
- `tests/changes.json`: ask for changes, and the agent does them.
- `tests/question.json`: deny a question, and start the agent again.

## Limits today

- `AgentCard` has no activity for "waits for review". Such an agent shows `ended`.
- A selected card loses the edge colour that says it needs you.
- `Meter` has no money format, so the unit is `USD` after the number.
- `Diff` cuts a long line in a narrow panel and has no comments on a line.
