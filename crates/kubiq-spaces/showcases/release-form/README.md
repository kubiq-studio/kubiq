# Release Form

A guided form for a release, in four steps, and the run after it. The run is simulated. It shows:

- Checks with a sentence that says what to change. They appear after the first "Next".
- Fields that depend on others: canary settings, a freeze, an approver for production.
- A summary of what will run, which changes with each answer.
- A review, and a typed name to confirm a release to production.
- The run with its steps and output, and a way to stop and roll back.

## Files

| File | What it holds |
|---|---|
| `src/release.ts` | The services, the rules, the checks and the tasks. No `kubiq` import |
| `src/main.tsx` | The form, the panels and the simulated run |

"Pause the run" and "One step of the run" are commands, for tests.

## Tests

- `tests/checks.json`: the form says what to change before the next step.
- `tests/production.json`: production asks for more than staging.
- `tests/staging-run.json`: a release to staging runs to its end.

## Limits today

- A field has no error state. The error is a line of text under it.
- Only the box of a `CheckBox` reacts to a click. Its label does not.
- `Steps` always shows its progress bar, also for a list of what will run.
