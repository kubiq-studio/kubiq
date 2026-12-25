# Docker Live

A small Docker Desktop. It drives the `docker` program of this machine through `proc`. With no Docker it says why, and it offers sample data.

## What it shows

- Containers with state, health, CPU, memory and ports. A filter by text and by state.
- The log of the chosen container. It is a stream of `docker logs --follow`, so a line shows when it comes.
- The details of the container and its load over time. The images and which containers use them.
- Start, stop and restart, each with a confirm. The row says what happens until Docker answers.
- Six empty states: no program, no daemon, no right to the socket, denied by the user, too old, other error.
- A "Sample data" badge and an orange status while the data is not real. "Use Docker" goes back.

## Permissions

Eight entries of `[[permissions.proc]]`, one for each command. Every argument is fixed, except the full id of a container (64 hex digits) and the number of log lines (1 to 999). Each entry passes `DOCKER_HOST` when it is set. Only the log may run with no time limit. The space cannot create, remove, pull, run or enter a container. It does not ask for `inspect`, because that shows the environment variables, and those often hold passwords.

## Files

| File | Holds |
|---|---|
| `src/model.ts` | The types, the `Source` interface, the reasons of a problem. No `kubiq` import |
| `src/parse.ts` | From the text of Docker to the model. No `kubiq` import |
| `src/sample.ts` | The sample source with a fixed seed. No `kubiq` import |
| `src/docker.ts` | The real source |
| `src/app.ts` | The state, the loops, the actions |
| `src/view/` | The list and the details |

## Tests

- `tests/denied.json`: without the permission, the space says why it has no data.
- `tests/sample.json`: show the sample data.

Settings: `refreshMs` (default 2000), `logLines` (default 200).

## What the model lacked

- A row action cannot depend on the row, so one button says "Start or stop".
