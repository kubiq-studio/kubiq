# A2UI: native controls

`ui.a2ui(id, model?)` makes a surface. `render` takes a tree of components from `"kubiq/a2ui"`. The full
list of properties is in `a2ui.d.ts`. This page says which component to take and what each one expects.

## Which component

| Job | Component |
|---|---|
| Many things with the same facts | `Table` |
| Things inside things | `Tree` |
| Facts of one thing | `KeyValue`, in a right panel with a title and a `Status` |
| One important number | `Stat`, with `spark`, `delta` and `tone` |
| Change over time | `Chart` `line`, `area`, `stacked` |
| Compare categories | `Chart` `bar`. Parts of a whole with few parts: `donut` |
| Many series over time | `Chart` `heatmap`, one series for each row |
| A value in its range | `Chart` `gauge`, or `Progress` in a small place |
| Output of a program | `Log` with `follow` |
| YAML, JSON, a command | `Code` with `language` |
| One of 2 to 4 choices | `Segmented`. More: `Select` |
| State of a thing | `Status` (dot and word). A label: `Badge` |
| Nothing to show | `Empty` with an icon, a title, a reason and an action |
| An agent, a task | `AgentCard`, `TaskCard` |
| A plan and how far it is | `Steps` |
| What happened, in order | `Timeline`. Raw output: `Log` |
| Changes of files | `Diff` with the output of `git diff` |
| What a total is made of | `Meter` |
| A message that needs attention | `Callout` with a `tone` |

## Arrange

* `Column` and `Row` hold children. `weight={1}` on a child takes the free space of a row or column.
  `gap` is in pixels, 0 to 64. `wrap` lets a `Row` go on in a second line.
* `Toolbar` is a row with a rule under it. `Spacer` pushes what follows to the end.
* `Panel` is a titled frame for a part of a dashboard. `Grid` has 12 columns, and each `Cell` has a `span`.
* `Split` divides a panel in two. `Scroll` is for content longer than its place.
* `fill` on a `Table`, `Tree`, `Log`, `Code`, `Chart` or `Empty` takes the rest of the panel and scrolls inside. Use it for
  the main thing of a panel. Use `height` inside a dashboard.

In a panel under 340 px a `Grid` puts its cells under each other. Use a `Row` with `weight={1}` on each
child to keep two things side by side.

## A table

```tsx check
import { ui } from "kubiq";
import { Table } from "kubiq/a2ui";

interface Pod { key: string; name: string; phase: "Running" | "Pending" | "Failed"; cpu: number[]; memory: number; restarts: number }
const pods: Pod[] = [];
const table = ui.a2ui("pods", { selected: null as string | null, sort: { key: "name" } });

table.render(() => (
  <Table<Pod> fill rowKey="key" rows={pods} empty="No pods in this namespace."
    selected={{ path: "/selected" }} sort={{ path: "/sort" }}
    columns={[
      { key: "name", title: "Name", kind: "mono" },
      { key: "phase", title: "Status", kind: "status", width: 130, tones: { Running: "success", Pending: "warning", Failed: "danger" } },
      { key: "restarts", title: "Restarts", kind: "number", width: 80, align: "end" },
      { key: "cpu", title: "CPU", kind: "spark", width: 60 },
      { key: "memory", title: "Memory", kind: "progress", width: 100 },
    ]}
    actions={[{ icon: "trash-2", label: "Delete", name: "delete" }]}
    onRow={(e) => console.log("selected", e.context.key)}
    onAction={(e) => console.log(e.context.action, e.context.row.name)} />
));
```

* A row is known by its `rowKey`: a field name. Without it Kubiq takes the field `key`, then `id`, then the
  number of the row. `selected`, `e.context.key` and the scroll position hold on to it, so a table whose rows
  move needs one of the first three.
* `onRow` is a click, `onOpen` a double click, `onAction` a row button.
* `kind: "progress"` takes 0 to 1. `kind: "spark"` takes a list of numbers.
* A cell can also be an object: `{ text: "Running", tone: "success", busy: true }`.
* Sort by what the text means: a cell `{ text: "2 h", sort: 7200 }`, or `sortKey: "age"` on the column to sort
  by another field of the row.
* `minWidth` keeps a flexible column readable. `cut: "middle"` keeps the end of a long name, where two names
  often differ.

## A tree

A node is `{ id, label, icon?, tone?, detail?, badge?, children? }`. Bind `selected` and `expanded`, so
that the tree keeps its place when the data changes. Give a parent the worst tone of its children:
people then see a problem in a closed branch.

## Charts

```tsx check
import { ui, bind } from "kubiq";
import { Panel, Chart } from "kubiq/a2ui";

const dash = ui.a2ui("dash", { latency: [{ name: "p50", tone: "chart-1", values: [40, 42, 41] }, { name: "p99", tone: "chart-3", values: [180, 190, 420] }] });
dash.render(
  <Panel title="Latency" subtitle="p50 and p99" icon="timer">
    <Chart kind="line" series={bind("/latency")} labels={["10:00", "10:01", "10:02"]} unit="ms" min={0} height={200} legend
      thresholds={[{ value: 300, tone: "danger" }]}
      onRange={(e) => console.log("zoom to", e.context.from, e.context.to)}
      onPoint={(e) => console.log(e.context.series, e.context.value)} />
  </Panel>,
);
```

* `values` has one number for each entry of `labels`. Send 40 to 120 points. More cannot be seen.
* `onRange` gives indexes, not values. Keep the zoom in a variable and give a way back.
* Put live series in the model and use `dash.set("/latency", series)` in the tick.
* Use `chart-1` to `chart-4` for series, and `success`, `warning` and `danger` only when a series is good
  or bad, such as 2xx and 5xx.

## Agents, tasks and work

These components need `api = "0.3"` in `space.toml`.

```tsx check
import { ui, bind } from "kubiq";
import { Column, Button, AgentCard, TaskCard, Steps, Timeline, Diff, Meter, Callout } from "kubiq/a2ui";

const work = ui.a2ui("work", { step: "test" as string | null });
work.render(
  <Column>
    <AgentCard name="Ports" title="Moves the names into one enum" harness="claude-code" model="opus" branch="feat/ports"
      activity="tools" contextPercent={42} note="$1.24" onClick={() => console.log("open")} />
    <TaskCard code="T-42" title="Name the ports in one place" status="in-progress" priority="high" labels={["api"]} progress={0.6} />
    <Steps selected={bind("/step")} onSelect={(e) => console.log(e.context.step.title)} items={[
      { id: "read", title: "Read the code", state: "done", time: "0:42" },
      { id: "test", title: "Write a test", state: "active", detail: "Two of five are done." },
      { id: "ship", title: "Update the guide" },
    ]} />
    <Timeline height={200} follow items={[
      { time: "12:04", title: "Agent started", icon: "play", tone: "accent" },
      { time: "12:06", title: "Ran the tests", text: "214 passed", mono: true },
    ]} />
    <Diff text={"--- a/x.ts\n+++ b/x.ts\n@@ -1 +1 @@\n-old\n+new\n"} />
    <Meter label="Context" unit="tok" max={200000} items={[{ label: "Cache", value: 84000 }, { label: "Input", value: 12400 }]} />
    <Callout tone="warning" title="Two agents write the same file" text="The one that saves last wins."><Button label="Show both" /></Callout>
  </Column>,
);
```

* `activity`, `harness`, `contextPercent` and `status` take the values of `Agent` and `Task` as they are.
* A card answers the pointer only when it has an `onClick`.
* A step without a `state` is `waiting`. `progress={false}` takes the bar away, for a plan that has not begun. `Steps axis="horizontal"` goes vertical in a narrow place.
* `Steps` draws 100 steps, and a `Timeline` with no `height` and no `fill` draws 100 entries. Give a long
  `Timeline` a `height` or `fill`. `follow` keeps the newest entry in view until the user scrolls up.
* `Diff` takes several files in one text. It cuts a long line and does not wrap it.
* `Meter` without `max` shows the parts of their sum. `legend={false}` hides the names.

## Words and numbers

* `<Text>{count} files</Text>` and `<Text text={`${count} files`} />` are the same. A component inside `Text` is
  an error. A `Text` with nothing to draw is named in the console.
* A link in the Markdown of a `Text` to `editor.link(path, line)` opens that file of the project
  ([kubiq.md](kubiq.md#files-in-the-editor)). A link to an `https` address opens the page in the browser that
  the user selects.
* `Stat value={8} unit="of 11"` shows `8` large and `of 11` small.

## Forms

Bind each field to the model of the surface, and read the model when the user saves:

```tsx check
import { ui, bind } from "kubiq";
import { Column, Row, TextField, Select, CheckBox, Button, Spacer } from "kubiq/a2ui";

const form = ui.a2ui("form", { title: "", owner: "ana", blocked: false });

function save(): void {
  const title = form.model.title.trim();
  if (!title) return ui.toast("Give the card a title", "warning");
  console.log("save", { ...form.model, title });
}

form.render(
  <Column>
    <TextField label="Title" value={bind("/title")} />
    <Select label="Owner" value={bind("/owner")} options={[{ label: "Ana", value: "ana" }, { label: "Bo", value: "bo" }]} />
    <CheckBox label="Blocked by another card" value={bind("/blocked")} />
    <Row><Spacer /><Button label="Save card" variant="primary" onClick={save} /></Row>
  </Column>,
);
```

* `TextField variant="longText" rows={6}` has several lines.
* `Slider step={5}` moves in steps of 5 from `min`.
* `onChange` on a field runs after the model has the new value: `onChange={(e) => apply(e.context.value)}`. It
  needs a `value` that is bound. `form.onInput` hears every field of the surface.
* `disabled` with `disabledReason="Select a row first"` tells the user why a button does nothing.

When the user selects another item, fill the form with `form.set("/title", card.title)`. Do not refill
it while the user types.
