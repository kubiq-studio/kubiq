# NSH queue: a list in a view of your own

A list of jobs that a person filters and retries, drawn with NSH. It copies the run list of a CI service.
Start from it when the rows need a look or a feedback that a `Table` does not give. For a plain list,
use a form.

The complete source is on this page. Read [nsh.md](../reference/nsh.md) first.

## Screen

```
+-------------------- centre: nsh ---------------------+
| [All] [Failed]                               3 jobs  |
| Build web                          failed    [Retry] |
| Test api                           done              |
| Deploy docs                        queued            |
+------------------------------------------------------+
```

## Decisions

* **The program holds the jobs, the view holds the filter.** The filter is only a matter of the screen.
* **The view gets the jobs with `call`.** `data` keeps its first value, and a `call` gives the current one.
* **One event, `jobs`, with the whole list.** The list is short, and the view cannot miss a change.
* **A form stands in for the view.** The space runs without the permission, and a test sees the form.

## Files

Write them in this order: `src/jobs.ts` (the model, with no `kubiq` import), `space.toml`, `src/main.tsx`
(the data, the bridge, the form), `ui/App.tsx` (the view).

## Build it

**1. The model and the manifest.** The program and the view both import the model.

```ts run=nsh-queue/src/jobs.ts
export interface Job { id: string; title: string; status: "queued" | "failed" | "done" }

export const sample = (): Job[] => [
  { id: "1", title: "Build web", status: "failed" },
  { id: "2", title: "Test api", status: "done" },
];
```

```toml run=nsh-queue/space.toml
manifest = 1
[space]
id = "example.nsh-queue"
name = "NSH queue"
version = "0.1.0"
api = "0.7"
entry = "src/main.tsx"
requires = ["gpui-fast"]
[ui]
nsh = true
```

**2. The program.** `changed` is the one place that saves and updates both screens.

```tsx run=nsh-queue/src/main.tsx
import { ui, layout, state, commands, type NshSurface } from "kubiq";
import { Column, Text, Table } from "kubiq/a2ui";
import { sample, type Job } from "./jobs";

let jobs: Job[] = state.get("jobs", sample());
let view: NshSurface | null = null;
let redraw = () => {};

function changed(): void {
  state.set("jobs", jobs);
  view?.emit("jobs", jobs);
  redraw();
}

function retry(id: string): void {
  jobs = jobs.map((j) => (j.id === id ? { ...j, status: "queued" } : j));
  changed();
}

commands.add({
  id: "add", title: "Add job", icon: "plus", pinned: true,
  run: () => {
    const id = String(jobs.length + 1);
    jobs = [...jobs, { id, title: `Job ${id}`, status: "queued" }];
    changed();
  },
});

try {
  view = ui.nsh("queue", "ui/App.tsx");
  view.expose("list", () => jobs);
  view.expose("retry", retry);
  layout.set({ centre: view });
} catch (error) {
  console.warn(String(error));
  const form = ui.a2ui("queue-form");
  form.render(() => (
    <Column>
      <Text tone="muted" text={String(error)} />
      <Text text={`${jobs.length} jobs`} />
      <Table rowKey="id" rows={jobs} columns={[{ key: "title", title: "Job" }, { key: "status", title: "Status" }]} />
    </Column>
  ));
  redraw = () => form.refresh();
  layout.set({ centre: form });
}
```

**3. The view.** Register the listener, then call for the list.

```tsx
import { cleanup, List, mount, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { space } from "kubiq/nsh";
import type { Job } from "../src/jobs";

function App() {
  const jobs = signal<Job[]>([]);
  const failedOnly = signal(false);
  const problem = signal("");
  const shown = () => (failedOnly() ? jobs().filter((j) => j.status === "failed") : jobs());

  cleanup(space.on("jobs", (next: Job[]) => jobs.set(next)));
  const run = (name: string, ...args: unknown[]) =>
    space.call(name, ...args).catch((e) => problem.set(String(e)));
  run("list").then((first) => first && jobs.set(first));

  const Filter = (props: { label: string; on: boolean }) => (
    <Button onPress={() => failedOnly.set(props.on)} class="rounded px-3 py-1 hover:bg-accent"
      classList={{ "bg-secondary": failedOnly() === props.on }}>
      <Text class="text-foreground">{props.label}</Text>
    </Button>
  );

  return (
    <View class="flex-1 gap-2 p-3">
      <View class="flex-row items-center gap-2">
        <Filter label="All" on={false} />
        <Filter label="Failed" on={true} />
        <Text class="ml-auto text-muted-foreground">{jobs().length} jobs</Text>
      </View>
      <Text class="text-destructive">{problem()}</Text>
      <List each={shown()} keyExtractor={(j) => j.id} estimatedItemSize={40} style={{ flex: 1 }}>
        {(job) => (
          <View class="flex-row items-center gap-3 border-b border-border px-2 py-2">
            <Text class="flex-1 text-foreground" numberOfLines={1}>{job().title}</Text>
            <Text classList={{ "text-destructive": job().status === "failed", "text-muted-foreground": job().status !== "failed" }}>
              {job().status}
            </Text>
            <If when={job().status === "failed"}>
              <Button onPress={() => run("retry", job().id)} class="rounded bg-primary px-3 py-1 active:opacity-60">
                <Text class="text-primary-foreground">Retry</Text>
              </Button>
            </If>
          </View>
        )}
      </List>
    </View>
  );
}

mount(App);
```

**4. The test.** A test denies `ui:nsh`, so it sees the form. It checks the program on each build of Kubiq.

```json run=nsh-queue/tests/queue.json
{
  "name": "Adds a job, with the form in place of the view",
  "allow": false,
  "steps": [
    { "expect": { "text": "2 jobs" } },
    { "command": "add" },
    { "expect": { "text": "3 jobs" } }
  ]
}
```

## Traps

* **`Text` with no colour class is black.** It is not readable in the dark theme.
* **The row function of `List` runs for a cell, not for a job.** Read `job()` in the JSX.
* **`data` does not change.** A view that reads only `space.data` shows old jobs.
* **A view cannot import `kubiq`.** Put shared types and functions in a file with no `kubiq` import.
* **A compile error of the view comes from `ui.nsh`.** The form shows it.

## Check it

Ask the user to do these, in both themes ([verify.md](../reference/verify.md)):

1. Press **Retry**. The job shows `queued` and the button goes.
2. Press **Failed**, then **Add job**. The count rises, and the new job is not in the list.
3. Answer **Deny** on the card. The form shows the reason and the same jobs.

## Change the subject

* **Pull request inbox.** A job is a pull request. The program gets the list through `connections`.
* **Log triage.** A job is an error group. The view shows the stack in a second column with `TextView`.
* **Service board.** Replace the list with a grid of cards, and send a `jobs` event from a timer.
