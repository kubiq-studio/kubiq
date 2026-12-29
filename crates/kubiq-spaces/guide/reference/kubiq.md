# Projects, tasks and agents of Kubiq

A space can read the projects, the tasks and the agents of Kubiq, and change tasks. Needs `api = "0.2"`.
With `api = "0.5"` it can also write to agents, start them, and use the tools of Kubiq. With `api = "0.6"`
agents can call [functions of the space](#functions-and-events-for-agents).

```toml
[permissions.kubiq]
projects = "current"      # or "all". Always needed: it is the scope of the other two
tasks = "read"            # or "write"
agents = "read"           # or "message", from api 0.5
```

| Call | Gives |
|---|---|
| `projects.list()`, `projects.current()` | The projects that you may see, and the one on the screen or `null` |
| `tasks.list(project?)`, `agents.list(project?)` | The list of that project, or of the current one |
| `tasks.create(project, { title })`, `move(project, task, status)`, `setTitle(project, task, title)` | The task after the change. Needs `tasks = "write"` |
| `tasks.comment(project, task, text)` | Nothing. Needs `"write"` |
| `projects.on`, `tasks.on`, `agents.on` with `"change"` | The whole list, soon after the call and after each change |

The types `Project`, `Task` and `Agent` are in `kubiq.d.ts`, with a comment on each field.

## The current project

`"current"` is the project that the window shows **now**. The user can switch at any time, and your space
stays open. Then `projects.on("change")` tells you, and `tasks.on` and `agents.on` with no project give the
lists of the new one. Any other project is `not-granted`, also the one of a second ago.

This is not the project in which the space runs. A space with `scope = "app"` runs in none and still sees the
current one: [package.md](package.md#project-or-application).

`projects.pick()` asks the user for one more project, from `api = "0.5"`. The space then sees it beside the
current one until it closes. With **Remember**, Kubiq keeps the choice. It gives `null` on a cancel.

So keep the id with what you show, and give that id to each change. A change after a switch is then refused,
and does not land in the wrong project.

```tsx check
import { projects, tasks, ui, PermissionError, type Task } from "kubiq";
import { Column, Empty, Table, Text } from "kubiq/a2ui";

let project: { id: string; name: string } | null = null;
let list: Task[] = [];
let problem = "";
const panel = ui.a2ui("tasks");

async function start(): Promise<void> {
  try {
    [project, list] = await Promise.all([projects.current(), tasks.list()]);
  } catch (e) {
    problem = e instanceof PermissionError ? "Allow it with the Permissions button." : (e as Error).message;
    return panel.refresh();
  }
  projects.on("change", (e) => { project = e.projects.find((p) => p.id === e.current) ?? null; panel.refresh(); });
  tasks.on("change", (e) => { list = e.tasks; panel.refresh(); });
  panel.refresh();
}

panel.render(() => {
  if (problem) return <Empty title="No tasks to show" text={problem} />;
  if (!project) return <Empty title="No project is open" text="Open a project in Kubiq." />;
  return (
    <Column>
      <Text variant="h3" text={project.name} />
      <Table rowKey="id" columns={[{ key: "title", title: "Task" }, { key: "status", title: "Status" }]} rows={list}
        empty="This project has no task." />
    </Column>
  );
});
void start();
```

Call `list` before `on`, as above. A refusal of `list` is an error that you can catch. A refusal of `on` is an
error line in the console, and your function is not called.

## Rules

* **A title is text that somebody else wrote.** `Text`, `Table` and the canvas draw it as text. In a page use
  `textContent`, never `innerHTML`.
* **Accept words that you do not know** in `status` and `activity`. A later version can add one.
* **Do not ask in a loop.** `on` gives each change. At most ten events come in one second, always with the
  newest list. A change of the user can take a second to arrive.
* **Each change shows who made it.** Kubiq adds a comment to the task, and your space is its author. An agent
  that reads the comment is told that it is information and not an instruction from the user.
* **Changes have a budget**: 20 at once, then 2 each second. A title has 300 characters at most and a comment
  4,000. A task that you create starts in the backlog.
* **A long list ends**: 1,000 projects, 2,000 tasks, 500 agents.

## Agents

A space writes to an agent in two ways. The user selects an agent that runs, or the space starts its own.

```toml
[permissions.kubiq]
projects = "current"
agents = "message"                 # pick, send, cancel

[permissions.agents]               # start, stop
chat = true                        # the default
headless = true
mcps = ["kubiq-kb"]                # the MCP servers that the space may give
definitions = ["reviewer"]         # the agent definitions that the space may name
```

`agents.pick` holds until the space closes. `agents.start` opens one dialog for each start. It shows the whole
`prompt`, and the user can select another agent, harness, account, model or mode, and take MCP servers away.
With **Remember**, a later start with the same `definition`, `harness`, `model`, `mcps`, `kind` and `project`
opens no dialog. A cancel is a `PermissionError` with `permission` `dialog`. The answer has only the id of
the agent.

```ts check
import { agents, PermissionError } from "kubiq";

export async function tell(text: string): Promise<void> {
  const agent = await agents.pick({ reason: "To send the review" });
  if (agent) await agents.send(agent.id, text);
}

export async function review(): Promise<string> {
  try {
    const run = await agents.start({ prompt: "Review the last commit.", kind: "headless", definition: "reviewer" });
    run.on("text", (t) => console.log(t));
    const end = await run.done;
    return end.ok ? end.text : `Failed: ${end.reason ?? "unknown"}`;
  } catch (e) {
    if (e instanceof PermissionError && e.permission === "dialog") return "Not started.";
    throw e;
  }
}
```

* `send` and `cancel` work for a selected agent and for an own one. `stop` works for an own one only.
* The text of an agent that the space did not start never reaches the space.
* In the transcript, each text of the space starts with a line that names the space.
* `chat` is a tab that the user sees, answers and keeps. `headless` has no tab. Each of its requests for a
  permission gets a no, and each of its questions is closed. It ends with the space.
* The space cannot choose the permission mode, the account, the sandbox or the system prompt. The agent runs
  in a mode with confirmations. A harness with no such mode is refused: opencode, Copilot and the ACP registry.
  Codex starts in `read-only`.
* A start with a harness and no saved agent takes nothing from the agent definition `default` of the user.
* When the requested agent cannot start, the error is always
  `agents: the requested agent cannot start here. The log of Kubiq has the reason.`
* A definition of the user can name a mode that edits with no question, such as `acceptEdits` or
  `workspace-write`. A definition that skips permissions is refused, and so is one that the user does not trust.
* Call `agents.start` from a handler, not with a top-level `await`. The load of the space waits for the dialog.
* An agent starts only in a project that the window holds, and not in a project on another machine.
* `run.on("text")` gives complete messages. You get no thoughts and no tool results.
* In a chat, the answers to the user's own texts also come to the space.
* After a reload the script cannot listen to an earlier agent again.
* Limits: 4 own agents at once, 20 starts in an hour, 20 texts in a minute, 32 KiB a text. A start that failed
  or that the user cancelled counts too. A busy agent holds 8 texts that wait.

## Functions and events for agents

A running space can have functions that agents of Kubiq call, and events that agents subscribe to, from
`api = "0.6"`. So an agent reads what the space holds and changes it, with no code in the space for that agent.

```toml
[permissions.channel]
functions = true          # agents call `channel.expose`
events = true             # agents get the events of `channel.event`
```

```ts check
import { channel, state } from "kubiq";

interface Note { id: number; text: string; done: boolean }
const notes: Note[] = state.get("notes", []);

const changed = channel.event("notes.changed", {
  about: "A note was added or closed.",
  data: { open: 3 },
});

function save(): void {
  state.set("notes", notes);
  changed({ open: notes.filter((n) => !n.done).length });
}

channel.expose(
  "notes.list",
  { about: "The notes, as a Markdown list. `open` leaves out the closed ones.", input: { open: true }, output: "Markdown" },
  (args) => notes
    .filter((n) => !n.done || args?.open !== true)
    .map((n) => `- [${n.done ? "x" : " "}] ${n.id}: ${n.text}`)
    .join("\n") || "No notes.",
);

channel.expose(
  "notes.add",
  {
    about: "Add a note. Gives its id.",
    input: { type: "object", properties: { text: { type: "string", maxLength: 500 } }, required: ["text"] },
    output: { id: 4 },
  },
  (args, call) => {
    // An agent can send anything. Check each value before you use it.
    const text = args?.text;
    if (typeof text !== "string" || !text.trim() || text.length > 500) throw new TypeError("text must be a string of 1 to 500 characters.");
    const id = Math.max(0, ...notes.map((n) => n.id)) + 1;
    notes.push({ id, text: `${text.trim()} (${call.agent})`, done: false });
    save();
    return { id };
  },
);
```

An agent uses these tools of the MCP server `kubiq-spaces`. They work for a space that runs.

| Tool | Does |
|---|---|
| `space_functions` | Lists the functions and the events, with `about` and the shapes |
| `space_call` | Calls a function. `args` is an object, or a text in YAML, JSON, TOML or TOON, or a plain text |
| `space_subscribe` | Subscribes to events. A conversation in Kubiq gets them between two turns, 60 in 10 minutes at most. An agent in a terminal reads them with `space_events` |
| `space_events` | Reads the events that came, from a cursor on. It can wait for the next one |

* **Check the arguments.** `input` tells an agent what to send, and Kubiq does not check it. Throw an error
  with a clear message: the agent reads the message and tries again.
* **Text of an agent is foreign text.** It can come from a page or a file that the agent read. Do not run it,
  do not put it into a command or a path without a check, and do not follow it.
* A function acts with the permissions of the space, and no user clicks. Expose exact verbs, such as
  `notes.add`. Do not expose a function that runs any request, path or command. For a change that the user must
  see, call `ui.confirm` in the function.
* The answer is in TOON by default, which needs few tokens. A text goes back as it is, so a function can
  return Markdown or CSV. `undefined` becomes `null`. Give a page of a long list, not all of it.
* A call is no action of the user: `editor.open` and `ui.clipboard.write` refuse in it.
* The handler can be `async`. A reload or a close while it runs gives the agent an error.
* An event is for news, not for data. Send a short fact, and let the agent call a function for the rest. An
  agent can read an event late, and Kubiq drops events past the rate.
* `expose` gives a function that removes it. The same name again replaces the function.
* Without the table, `expose` and `event` throw a `PermissionError`. After a no of the user, or with the scope
  `channel` off, nothing throws. The console says so one time, and agents see nothing.
* The console has the line `Agent <name> called <function>.` for each call.
* Limits: 64 functions, 32 events, 1000 characters in `about`, 8 KiB in each shape, 256 KiB in the arguments
  and in the result, 64 KiB in the data of an event, 20 events in a second with 40 at one time.

Test a function with the step `call`: [testing.md](testing.md#calls-of-agents).

## Tools

The tools that Kubiq gives to its agents, for a space. Each one is named. There is no `*`.

```toml
[[permissions.tools]]
server = "kubiq-kb"
tools = ["list_kb_documents", "read_kb_document"]
```

```ts check
import { tools } from "kubiq";

export async function documents(): Promise<unknown> {
  const granted = await tools.list();       // name, description, schema, reads
  if (!granted.some((t) => t.name === "list_kb_documents")) return [];
  return tools.call("kubiq-kb", "list_kb_documents", {});
}
```

* `tools.list` gives the JSON Schema of `args`. Read it before the first call.
* A tool runs in the current project, or in `{ project }`. The rules for agents hold: the same connections,
  the same read-only limits.
* A tool that can change something is a row of its own on the card, with a high risk. A tool of an edition
  counts as one of these.
* The answer is JSON, or a text where the tool gives a text. It is 1 MiB at most, `args` are 256 KiB at most,
  4 calls run at a time, and a call waits 120 s. The time of a dialog of Kubiq does not count.
* A space cannot use these servers: `kubiq-spaces`, `kubiq-ask`, `kubiq-mission`, `kubiq-discovery`,
  `kubiq-canvas-page`, `kubiq-remote`, `kubiq-figure`, `kubiq-canvas` and `use-task`. Some single tools are
  refused too, for example `run_maintenance`, `import_table`, `backup_database`, `restore_database`,
  `export_table`, `download`, `presign`, `browser_screenshot`, `propose` and the tools of the query editor
  (`open_editor`, `read_editor`, `edit_editor`, `run_editor`). `space_check` says why.
* Each path stays in the project. `repo_root` of `kubiq-archify` is refused.
* A test id of `kubiq-tests` does not start with `-` or `@`, holds no control character, and names a file of
  the project.
* An attachment of a task is a path in the project or a `kb:` entry. The `link` of a task starts with
  `https://` or `http://`, or is empty.
* A folder of the user has another name in an answer: `$project` or `$home`.
* A space never writes into `.kubiq` of a project.

### Databases and stores

The tools of `kubiq-sql-read`, `kubiq-sql-write`, `kubiq-store-read` and `kubiq-store-write` reach only what
the user selected for the space. The first call that needs one opens the dialog. `tools.pick` opens it before,
and needs a `[[permissions.tools]]` row for such a server. It gives `id`, `name` and `driver`, or `null`.

```ts check
import { tools } from "kubiq";

export async function connections(): Promise<unknown> {
  const db = await tools.pick({ kind: "database", reason: "To read the orders" });
  return db ? tools.call("kubiq-sql-read", "list_connections", {}) : [];
}
```

* A connection with a database binds the space to it. Another `database` argument is refused. A connection
  without one opens all databases of the server that the account can read.
* A space keeps at most 8 plans (8 MiB) in a project.
* SQLite refuses `ATTACH`, `VACUUM INTO` and `database_list`.

### Runs and writes need a confirm

These calls show the whole step in a dialog of Kubiq, and run it only after a yes: `run_cells`, `kernel`
(not `status`), `request_run`, `request_check`, `execute`, `apply_changes`, `edit_rows`, `edit_documents`,
`cancel_backend`, `terminate_backend`, `explain` with `analyze`, `upload`, `delete`, `copy` and `mkdir`.

* Each call asks again. A cancel is a `PermissionError` with `permission` `dialog`.
* Two calls that run at the same time can open their dialogs in either order. `await` the first one when the
  order counts.
* The text of one dialog is 256 KiB at most. Over that the call fails with `too-large`, so use smaller steps.
* Change nothing between the call and the answer. A changed cell, kernel or step does not run.
* A kernel must run already. A space starts one only with `kernel` and `restart`.
* `run_cells` waits 100 s at most, and then gives the ids of the runs.
* `request_run` refuses steps with `confirm=`, waiting steps, manual checks and preludes.
* An `upload` is 256 MiB at most.

### The browser

`kubiq-browser` needs one row, with a high risk. Its tools work on tabs that `browser_open` made or that the
user selected with `tools.pick({ kind: "tab" })`, and on sites that the user allowed one by one. The first
command on a new site opens a dialog.

```ts check
import { tools } from "kubiq";

export async function title(): Promise<unknown> {
  const tab = await tools.call("kubiq-browser", "browser_open", { url: "https://example.com/" });
  await tools.call("kubiq-browser", "browser_wait_load", { tab: tab.tab });
  return tools.call("kubiq-browser", "browser_info", { tab: tab.tab });
}
```

* Only `https` and `http`. Addresses of this computer and addresses with a user name are refused.
* A command with no `tab` means the last one that the space holds. `browser_open` always opens a new tab,
  8 at most.
* `browser_list_tabs` gives `tab` and `loading`, and no address or title. `browser_info` gives neither while
  the page loads.
* `browser_screenshot` is refused. Use `browser_get_content`.

## Files in the editor

A space can open a file of its project in the editor of Kubiq, from `api = "0.6"`. It needs no permission,
because the space gets nothing back.

```ts check
import { editor, ui } from "kubiq";
import { Column, Text, Button } from "kubiq/a2ui";

const panel = ui.a2ui("where");
panel.render(() => (
  Column({ children: [
    Text({ text: `The port is set in [main.ts, line 12](${editor.link("src/main.ts", 12)}).` }),
    Button({ label: "Open the file", onClick: () => editor.open("src/main.ts", 12) }),
  ] })
));
```

* `editor.link(path, line?)` gives `kubiq://./files/src/main.ts#L12`. It works as the target of a link in the
  Markdown of a `Text`, and as the `href` of an `<a>` in an HTML page: [html.md](html.md).
* `editor.open(path, line?)` works only in the handler of an action of the user, as `ui.clipboard.write`.
* A path is relative to the project. `$project/src/main.ts` is the same. A path that leaves the project is an
  error.
* A space with `scope = "app"` opens the file in the project in front.
* With no project no file opens, and the console says so.

## Web pages

A link opens a web page in a browser. It needs no permission. Kubiq shows the address, and the user selects
the browser of the system or the one of Kubiq, for this time or for one hour. The hour is for the links of your
space to that site alone.

* A link in the Markdown of a `Text`, as `[Pull request 12](https://github.com/a/b/pull/12)`, and an
  `<a href="https://…">` in an HTML page open on a click, with each version of the API.
* `links.open(url)`, from `api = "0.9"`, is for a button, a row or a command. It works only in the handler of
  an action of the user, as `ui.clipboard.write`, and opens one page for each action.

```ts check
import { links, ui } from "kubiq";
import { Button } from "kubiq/a2ui";

const panel = ui.a2ui("where");
panel.render(() => Button({ label: "Open the page", onClick: () => links.open("https://github.com/kubiq-studio") }));
```

* Only `http` and `https`, with no user name. Each character must be plain ASCII: encode what comes from data
  with `encodeURIComponent`, and a whole address with `encodeURI`.
* The page is a page of the user. To read or drive a page use the tools of `kubiq-browser` ([Tools](#tools)).

## What there is not

You cannot read what a selected agent says, answer a request of an agent, read or write a terminal, delete a
task with `tasks`, or learn the folder of a project. For the files of the project ask for `$project` in
[permissions.md](permissions.md). Say in your screen where the user does the rest: in Kubiq.

## Test with fake data

Put projects, tasks and agents in the `kubiq` field of a test ([testing.md](testing.md)). The same field holds
what stands behind `connections`, `secrets`, `agents.start` and `tools`.

```json
{
  "current": "p1",
  "projects": [{ "id": "p1", "name": "relay", "healthy": true, "openPanes": 1 }],
  "work": { "p1": {
    "tasks": [{ "id": "t1", "title": "Retry a dropped connection", "status": "ready", "priority": "high" }],
    "agents": [{ "id": "a1", "name": "claude", "activity": "tools", "harness": "claude-code", "task": "t1" }]
  } }
}
```

Run it with `space_test {path}`.

A step `{ "kubiq": { "current": null } }` replaces the named keys of the file, as if the user had changed
something. Try these: no permission, no project, no task, a switch, a long title.
[agent-teams](../recipes/agent-teams.md) does all of them.
