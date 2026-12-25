# Permissions and the safe mode

A space starts with no power. It draws, computes, keeps `state`, and reads and writes its own files
under `$data`. Everything else is asked for in `space.toml`, shown to the user on a card, and checked
again on each call.

| Power | Manifest | Call |
|---|---|---|
| Own files, always granted | none | `fs.read("$bundle/assets/x.json")`, `fs.write("$data/x.json", text)` |
| Other files | `[[permissions.fs]]` with `root` and `write` | `fs.read("$project/docs/a.md")` |
| Network of the script | `[permissions.http]` with `hosts` | `http.fetch(url)` |
| Network of a page | `[web]` with `connect` and `resource` | `fetch(url)` in the page |
| A page in the browser of the system | `[web]` with `live = true`, from `api = "0.3"` | `ui.html(id, page, { render: "live" })`: [html.md](html.md) |
| A program that answers once | `[[permissions.proc]]`, one row for each use | `proc.exec("name", args)` |
| A program that runs on | The same row with `stream = true` | `proc.spawn("name", args)` |
| Projects, tasks and agents of Kubiq | `[permissions.kubiq]`, from `api = "0.2"` | `projects`, `tasks`, `agents`: [kubiq.md](kubiq.md) |
| The clipboard, write only | none, in a step of the user | `ui.clipboard.write(text)` |

## Ask for the least

The card shows what you ask in plain rows. A wide request is refused more often, and high-risk rows
start at Deny.

* Name one folder, not `$home`. Leave `write` out when you only read.
* Name exact hosts.
* Take `tasks = "read"` when you change nothing, and `projects = "current"` when one project is enough.
  With a network row beside it, the card says that titles can go to that host.
* Write one `proc` row for each verb, and one expression for each argument.

```toml
[[permissions.proc]]
name = "docker-ps"
program = "docker"
args = ["ps", "--all", "--format", "json"]

[[permissions.proc]]
name = "docker-stop"
program = "docker"
args = ["stop", "[0-9a-f]{12,64}"]
```

Each entry of `args` is a regular expression for one whole argument. There is no shell, so there is
nothing to quote and no pipe.

The program gets `PATH`, `HOME`, `TMPDIR`, the time zone and the language of the user, and no other
variable. Name up to eight more in the row: `env = ["DOCKER_HOST"]`. The card shows them, and a variable
that the user has not set does not arrive. A name is accepted when it leads to a place or a choice: two or
more upper-case words that end in `HOST`, `PORT`, `REGION`, `ZONE`, `CLUSTER`, `CONTEXT`, `PROFILE`,
`NAMESPACE`, `PROJECT`, `ACCOUNT`, `TENANT` or `SUBSCRIPTION`, and also `DOCKER_CERT_PATH`,
`DOCKER_TLS_VERIFY` and `SSH_AUTH_SOCK`. Names of keys, tokens and files, and names that change which code
runs, are refused.

## A program that runs on

`exec` waits for the end and gives the whole output. For `logs --follow` or a build with progress, write
`stream = true` in the row and use `spawn`:

```toml
[[permissions.proc]]
name = "docker-logs"
program = "docker"
args = ["logs", "--follow", "--tail", "200", "[0-9a-f]{64}"]
stream = true                 # the card says that it may run with no time limit
```

```ts check
import { proc } from "kubiq";

export function follow(id: string, show: (texts: string[]) => void): () => void {
  const program = proc.spawn("docker-logs", ["logs", "--follow", "--tail", "200", id]);
  program.onLines((lines, dropped) => {
    show([...(dropped ? [`(${dropped} lines left out)`] : []), ...lines.map((l) => l.text)]);
  });
  program.done.then(({ code, killed }) => { if (!killed) console.log("ended with", code); }, (e) => console.warn(e.code, e.message));
  return program.kill;
}
```

* Lines come in groups, some at a time. Draw once for each group. `l.stream` is `stdout` or `stderr`.
* `done` rejects when the program does not start, with the same codes as `exec`. Always handle it.
* `kill` asks the program to end, and forces it after two seconds. A reload, a close and a crash of the
  space end it at once. Kill the old program before you start one for another item.
* A space runs 8 programs at a time. A line is cut at 16 KiB. When your script does not keep up, the oldest
  lines are left out, and `dropped` counts them.

## Handle the three answers

A call can work, fail, or be refused. Draw all three.

The user can change an answer later with the Permissions button at the top right of the space. The space then
starts again. When a refusal stops your space, name that button.

```tsx check
import { ui, proc, PermissionError } from "kubiq";
import { Empty, Button, Text } from "kubiq/a2ui";

type View = { kind: "loading" } | { kind: "ready"; names: string[] } | { kind: "denied" } | { kind: "failed"; why: string };
let view: View = { kind: "loading" };
const panel = ui.a2ui("containers");

async function load(): Promise<void> {
  try {
    const out = await proc.exec("docker-ps", ["ps", "--all", "--format", "json"]);
    if (out.code !== 0) throw new Error(out.stderr.trim() || `docker ended with ${out.code}`);
    view = { kind: "ready", names: out.stdout.split("\n").filter(Boolean).map((l) => JSON.parse(l).Names) };
  } catch (e) {
    console.warn((e as Error).message);
    view = e instanceof PermissionError && e.code === "denied" ? { kind: "denied" } : { kind: "failed", why: (e as Error).message };
  }
  panel.refresh();
}

panel.render(() => {
  switch (view.kind) {
    case "loading": return <Text tone="muted" text="Reading the containers" />;
    case "denied": return <Empty icon="shield-off" title="Docker is not permitted" text="Allow it in the permissions of this space." />;
    case "failed": return <Empty icon="unplug" title="Docker did not answer" text={view.why}><Button label="Try again" onClick={load} /></Empty>;
    case "ready": return <Text text={view.names.join(", ")} />;
  }
});
void load();
```

Every error of `proc`, `http`, `fs` and the calls of [kubiq.md](kubiq.md) has a `code`. Act on it, and never on the words of the message:

| `code` | Means | Do |
|---|---|---|
| `denied` | The user said no | Say what is missing, and go on without it |
| `not-granted` | The manifest does not allow this call, for example an argument that its expression refuses | Correct your space. This is a bug |
| `not-found` | No such file, or the program is not on this machine | Say what to install or create |
| `timeout` | No end within the time limit | Offer "Try again" |
| `too-large` | A file, an answer or an input over its limit | Ask for less |
| `failed` | Everything else | Show the message |

`denied` and `not-granted` come as a `PermissionError`. A program that ran and ended with a code that is not
0, and an answer with status 404, are no errors: look at `out.code` and `res.status`.

## The clipboard

`ui.clipboard.write(text)` works only in the step that a user started: the handler of a button, of a command
or of a canvas event, before its first wait for a timer or a power. Elsewhere it throws. The limit is 1 MiB,
and the user sees "Copied". There is no way to read the clipboard.

When a space can be useful without the power, offer sample data with a clear label. The
[docker-live](../recipes/docker-live.md) recipe does this.

## What the safe mode stops

* No access from the script to the engine, other spaces or the interface of Kubiq.
* Each space runs in a process of its own. That process has no power: it cannot open a file or a
  socket and cannot start a program. Each call of `fs`, `http` and `proc` is checked outside it.
* Memory over `limits.memory_mb` and a step over `limits.step_ms` stop the program. A step that does
  not stop is ended from outside one second later, and the user sees why.
* A space that uses more than half of one processor for a long time is slowed down to that share.
* A path that leaves its root is refused, also through a link.
* An address on the local machine or network needs its own row with a port. A public name that leads
  there is refused.
* A page has its own origin. It cannot load `space.toml` or `src/`, run inline script or `eval`,
  open windows, or reach an address that `[web]` does not name.

The user can also turn off a whole part of the API in the settings: [scopes.md](scopes.md).

Do not try to work around a refusal. Change the manifest, and say in the `description` why the space
needs it.
