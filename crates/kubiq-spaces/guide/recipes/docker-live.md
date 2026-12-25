# Docker live: a front end for a command-line tool

A small Docker Desktop: containers, images, load, logs, and start, stop and restart. It runs the `docker`
program that the user already has, and offers sample data when there is none. Start from it for any tool
that answers on the command line.

Complete source: the example `docker-live`, pages `examples/docker-live/<file>` of `space_docs`

## Screen

```
+------------------- centre, one a2ui surface ----------------+-- right 288 --+
| [Containers|Images] filter........ [All v]  (Sample data)   | Details       |
| Running 8 of 11 | Images 12 | CPU 99 % | Memory 1.4 GB      | name, status  |
| table of containers, fill                      (62 %)       | Stop, Restart |
+--------------------------- Split ---------------------------+ Overview |    |
| Logs of the selected container, follow         (38 %)       | Usage         |
+-------------------------------------------------------------+---- a2ui -----+
| status: version or "Sample data", 8 of 11 running, live or paused           |
```

With no Docker there is only an `Empty` with the reason, "Try again" and "Show sample data".

## Decisions

* **The interface knows a `Source`, not Docker.** The real source and the sample have the same methods.
  No view asks which one is active, except for the badge that says "Sample data".
* **The user chooses the sample.** The space never falls back by itself. People must not take invented
  containers for theirs. The badge, the status line and the confirm text all say that it is a sample.
* **One permission row for each verb.** The row for `stop` allows `stop` and one full id, and nothing else.
  A row such as `args = [".*", ".*"]` would allow `docker run`.
* **Left out: `docker inspect`.** It shows environment variables, and those often hold passwords.
* **The log is a stream, the list is polled.** `logs --follow` gives each line when it comes. The list is one
  short answer, so a loop asks for it again and waits for the answer. `setInterval` would ask again while a
  slow program still works.
* **Two loops.** `stats` takes about two seconds, and in one loop it would delay the list.
* **One reason for each empty state.** "Not installed", "not running", "no right", "you denied it", "too old"
  and "other error" need different actions from the user.
* **Dropped: network load as a rate.** Docker rounds the totals, so a difference is zero or a jump.

## Files

Write them in this order.

| File | Holds |
|---|---|
| `space.toml` | The permission rows. Write them first: they are the list of what the space can do |
| `src/model.ts`, `src/parse.ts` | The types and `Source`. From program text to the model. No `kubiq` import |
| `src/sample.ts` | The sample source, with a seed and `advance(seconds)`. No `kubiq` import |
| `src/docker.ts` | The real source: the only file that calls `proc` |
| `src/app.ts` | State, loops, actions |
| `src/view/list.tsx`, `src/view/detail.tsx`, `src/main.tsx` | The panels, the layout, the commands |
| `tests/` | The state without the permission, and the sample |

## Build it

**1. The permissions.** Run each command by hand first, and ask for JSON. Then write its row. Each expression
covers one whole argument.

```toml
[[permissions.proc]]
name = "docker-ps"
program = "docker"
args = ["ps", "--all", "--no-trunc", "--format", "json"]
timeout_ms = 8000

[[permissions.proc]]
name = "docker-stop"
program = "docker"
env = ["DOCKER_HOST"]       # a Docker that is not at its usual place. Write it in every row
args = ["stop", "[0-9a-f]{64}"]
timeout_ms = 60000          # Docker waits ten seconds before it kills

[[permissions.proc]]
name = "docker-logs"
program = "docker"
env = ["DOCKER_HOST"]
args = ["logs", "--timestamps", "--follow", "--tail", "[1-9][0-9]{0,2}", "[0-9a-f]{64}"]
stream = true               # no time limit. Only this row needs it
```

An expression for a name must not match a text that starts with `-`, because that is an option to the
program. `[a-z0-9][a-z0-9.-]{0,252}` is safe, `.+` is not. The user can deny one row and allow the others.

**2. One function runs the program.** It turns every bad end into a `Problem`. An error of `proc` has a `code`.
Docker itself gives only words, so there the words decide. The source is an object of small methods on top of
it: `open` (gives the version), `list`, `follow(id, lines, more)`, `act(verb, id)`.

```ts check
import { proc, type PowerError } from "kubiq";

type Why = "missing" | "stopped" | "refused" | "denied" | "failed";
class Problem extends Error { constructor(readonly why: Why, message: string) { super(message); } }

function problem(text: string): Problem {
  const why: Why = /permission denied/i.test(text) ? "refused"
    : /cannot connect to the docker daemon|failed to connect to the docker api/i.test(text) ? "stopped"
    : "failed";
  return new Problem(why, text.trim().split("\n")[0] || "Docker gave no reason.");
}

function refused(e: PowerError): Problem {
  console.warn(e.code, e.message);
  return new Problem(e.code === "denied" ? "denied" : e.code === "not-found" ? "missing" : "failed", e.message);
}

export async function run(name: string, args: string[]): Promise<{ stdout: string; stderr: string }> {
  const out = await proc.exec(name, args).catch((e) => { throw refused(e); });
  if (out.code !== 0) throw problem(out.stderr || out.stdout);
  return out;
}

export function follow(id: string, lines: number, more: (texts: string[]) => void) {
  const program = proc.spawn("docker-logs", ["logs", "--timestamps", "--follow", "--tail", String(lines), id]);
  let last = "";
  program.onLines((got) => { last = got[got.length - 1]!.text; more(got.map((l) => l.text)); });
  const done = program.done.then(({ code, killed }) => { if (code !== 0 && !killed) throw problem(last); }, (e) => { throw refused(e); });
  return { stop: program.kill, done };
}
```

Follow the selected container only. Stop the old log when the selection changes and when the user pauses, and
keep the last few hundred lines. The program ends when the container stops. Open the log again when the list
says that the container runs again.

**3. The loop.** `epoch` changes when the source changes. An answer that comes for an old epoch is dropped.

```ts check
let epoch = 0, paused = false;        // to open a source: void loop(++epoch, ask, show, fail)
const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));

export async function loop<T>(mine: number, ask: () => Promise<T>, show: (answer: T) => void, fail: (e: unknown) => void) {
  while (mine === epoch) {
    try {
      const answer = paused ? undefined : await ask();
      if (mine !== epoch) return;
      if (answer !== undefined) show(answer);
    } catch (e) {
      if (mine === epoch) { epoch += 1; fail(e); }
      return;
    }
    await sleep(2000);
  }
}
```

A part that fails alone must not take the screen away. If the user denied only `stats`, keep the list and
write the reason in the usage tab. Only the loss of the list itself ends the loops.

**4. An action.** Ask with `ui.confirm`, and look at the state again after it: the list moved on. Put the id in
a `pending` map, call the program, show a toast with success or with the words of the program, remove the id
and refresh. `pending` is separate from the list, so that the next poll does not remove the word "Stopping".
The cell is `{ text: "Stopping", tone: "info", busy: true }`. Ignore a second press while the id is pending.

**5. The sample.** It keeps its own clock, and time moves only with `advance(seconds)`. Call it 40 times at
the start, so that the charts have a past. Let `act` wait a second and then change the sample, so that the
whole path of an action can be tried. Include trouble: one unhealthy item, one that ended with an error.

**6. The frame follows the phase.** Call `layout.set` with only the centre while there is no Docker, and with
the details when there is. Add the pinned "Pause" command only then too. Select something at once: an
unhealthy container, or else the first that runs.

## Traps

* **`denied` and `not-granted` are two things.** The user denied the row, or your arguments do not match it. The
  second is your bug, so do not blame the user on the screen. Write the message to the console every time.
* **A short id does not match a pattern for a long one.** `ps` cuts ids to 12 digits without `--no-trunc`.
  Use the long form in every command, because `stats` and `ps` are joined by id.
* **Do not trust exit code 0 alone.** Test for the part that you need, such as `Server` in `docker version`.
* **Logs come in `stdout` and `stderr`, and the order between them is not exact.** Ask for timestamps and sort.
  Remove the terminal colour codes.
* **Old numbers on a stopped item.** Draw load only while the state is `running`.
* **Each output of `exec` is cut at 4 MiB**, and cut JSON does not parse. Ask for one namespace or for fewer fields.
* **`exec` is not for a program that does not end.** `logs --follow` and `events` stop at the time limit and give
  nothing. Use `spawn` and a row with `stream = true`.
* **A tool that is set up with a variable uses its defaults until the row names it.** `DOCKER_HOST` and
  `AWS_PROFILE` can be named. `KUBECONFIG` cannot, because such a file can name a program to run. Say in the
  empty state what the space does not see. [permissions.md](../reference/permissions.md) has the rule.
* **Today every row has the same buttons.** One says "Start or stop". The exact verbs are in the details.
* **`Empty` sits at the top of its panel without `fill`.** Write `<Empty fill icon="unplug" title="..." />`. Put
  the words of the program under it as a cut `Text`. `Code` has no width there.

## Check it

Never test against the real tool of the user. Write a stand-in program with the same name that prints what
the real one prints, and put its folder first in `PATH` for the test run only. It keeps its state in a
folder under `TMPDIR`, so a `stop` shows in the next `ps`. It refuses every command that is not in
`space.toml`. Copy real output into it, with the odd values: no ports, two addresses for one port, a
health text, a label with a comma, `--` for a number.

Then run the space and check these ([verify.md](../reference/verify.md)):

1. `PATH` without the program: "not on this machine". All permissions denied: "you denied".
2. Sample: the badge is there, the charts have a past, both themes, 1440x900 and 1100x700.
3. Stop: the confirm names the container, the row says "Stopping", then the count in the first number, the
   table and the status line all change together.
4. Stand-in: a start that fails shows the words of the program, and the item keeps its old state.

## Change the subject

* **`kubectl`.** `get pods --output json` gives one object with `items`, not a line for each. Add a `Select` for
  the namespace, and pass `--namespace` with a name pattern. A wrong cluster is the costly mistake: read the
  context once, pass it as `--context` in every call, and name it in the status line and in each confirm. `top pods`
  fails without a metrics server, so treat it as the part that fails alone. "Restart" is
  `rollout restart deployment/<name>`. Do not ask for `get secrets`. For the structure of the screen see
  [k8s-explorer](k8s-explorer.md).
* **`systemctl`.** `list-units --type=service --all --output=json` gives one array. Logs come from another
  program, `journalctl --unit <name> --lines 200 --output json`, so it needs its own row. `status` ends with
  code 3 for a stopped unit: a code that is not 0 is an answer there, not an error. Unit names hold `@`, `:`
  and `\`, so write their expression in single quotes in TOML. A start of a system unit asks for a password, and there is no terminal, so add
  `--no-ask-password` and show the refusal as "no right". Today `systemctl --user` does not find its bus,
  because `XDG_RUNTIME_DIR` does not arrive.
* **`git`, `gh`, `terraform`.** A tool that answers once needs no loop. Drop the polling and the pause, and
  refresh after each action and on a button.
