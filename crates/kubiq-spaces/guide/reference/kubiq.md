# Projects, tasks and agents of Kubiq

A space can read the projects, the tasks and the agents of Kubiq, and change tasks. Needs `api = "0.2"`.

```toml
[permissions.kubiq]
projects = "current"      # or "all". Always needed: it is the scope of the other two
tasks = "read"            # or "write"
agents = "read"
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

## What there is not

You cannot send a prompt to an agent, read what it says, answer its request, read or write a terminal, delete
a task, or learn the folder of a project. For the files of the project ask for `$project` in
[permissions.md](permissions.md). Say in your screen where the user does the rest: in Kubiq.

## Test with fake data

Put projects, tasks and agents in the `kubiq` field of a test ([testing.md](testing.md)).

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
