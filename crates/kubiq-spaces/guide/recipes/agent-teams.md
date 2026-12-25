# Agent teams: a live map of workers, tasks and permissions

Cards for working agents, in a fence for each task, joined to the card that started them, with an
inspector that answers permissions. A switch puts the agents and tasks of the current project in the place
of the simulated ones. Start from it for a live picture of actors, their jobs and who
started whom: a CI run, a fleet of workers, open incidents.

Complete source: the example `agent-teams`, pages `examples/agent-teams/<file>` of `space_docs`

## Screen

```
+------------------------- centre -------------------------+-- right 320 ---+
| Simulated/Live  session  state  Hide done  Rearrange New | Agent | Tasks  |
|----------------------------------------------------------|----------------|
|                    [ Lead ]                              | name, state    |
|      +- task ------+   +- task ------+   +- task -----+  | permission     |
|      | [card]      |   | [card]      |   | [card]     |  | conversation   |
|      |  |-[sub]    |   | [card]      |   |  |-[sub]   |  | tools, spend   |
+------- one a2ui surface with a canvas inside ------------+---- a2ui ------+
| status: agents, delegates, how many need you, tokens, live or paused      |
```

## Decisions

* **The simulation is separate and seeded.** `tick()` advances it, `answer()` and `send()` change it. It
  has no `kubiq` import, and two runs give the same pictures.
* **Each agent follows a script of acts.** An act has a state, a note and a length in ticks. An act with a
  permission does not count down: the agent waits for the answer. A refusal swaps in another script.
* **Places are kept apart from data.** A map from id to `{x, y}` holds where each card is. The data says
  who the card is. A tick never moves a card that a person placed.
* **One function arranges, a second places a newcomer.** `tidy()` sets all places. `place()` puts a new
  card under the last one of its task, so that nothing else moves.
* **Draw writes only what changed.** Each tick changes a few cards of many.
* **Simulated and live have one shape.** `Team` is a list of agents, a list of tasks and `agent(id)`. The
  canvas draws a `Team` and does not know which one it is. The simulated one is the default, so the space is
  useful with no permission and no project.
* **The fence says the task, the card says the worker.** A delegate is a smaller card under its parent,
  on a rail. The state is a dot, an edge colour and a word, so it does not depend on colour alone.

## Files

Write them in this order.

| File | Holds |
|---|---|
| `src/scene.ts` | Sessions, tasks and agents with their scripts. No `kubiq` import |
| `src/sim.ts` | The seeded simulation. No `kubiq` import |
| `src/arrange.ts` | `tidy()` and `place()`. No `kubiq` import |
| `src/draw.ts` | Cards, fences, edges, the filter |
| `src/inspector.tsx` | One agent, or the team |
| `src/live.ts` | The live team: asks, listens, and gives the shape of the simulation |
| `src/live-panels.tsx` | One live agent, the live team, the tasks with a status to change, the empty states |
| `src/main.tsx` | Toolbar, canvas events, layout, commands, the clock |

## Build it

**1. The simulation.** A permission holds the agent until `answer`.

```ts check
export type State = "thinking" | "tools" | "needsYou" | "idle" | "done";
export interface Act { state: State; ticks: number; ask?: string }
export interface Agent { acts: Act[]; at: number; left: number; refused: Act[] }

function enter(a: Agent, at: number): void {
  a.at = at % a.acts.length;
  a.left = a.acts[a.at]!.ticks;                 // 0 holds for ever
}
export function tick(a: Agent): void {
  if (a.acts[a.at]!.ask || a.left === 0) return;
  if (--a.left === 0) enter(a, a.at + 1);
}
export function answer(a: Agent, allow: boolean): void {
  if (!a.acts[a.at]!.ask) return;
  if (!allow) a.acts = a.refused;
  enter(a, allow ? a.at + 1 : 0);
}
```

**2. The clock.** Add pause and step commands, start a few seconds late, and put the tick in `batch`
([program.md](../reference/program.md)).

**3. Arrange.** Cards with no task go in a row on top, then one column for each task, with delegates
indented under their parent. A `free` fence takes its size from its members.

**4. Draw what changed.** Merge the place into each node, `{ ...card, ...places.get(id) }`, and keep a
JSON signature of it. When you remove a node, the canvas removes its edges too: forget them.

```ts check
import { ui, type CanvasNode } from "kubiq";

const map = ui.canvas("map", { controls: true });
const drawn = new Map<string, string>();

export function draw(nodes: CanvasNode[]): void {
  const ids = new Set(nodes.map((n) => n.id));
  const stale = map.nodes.filter((n) => !ids.has(n.id)).map((n) => n.id);
  if (stale.length) map.remove(...stale);
  const kept = new Set([...map.nodes, ...map.groups, ...map.edges].map((x) => x.id));
  for (const id of [...drawn.keys()]) if (!kept.has(id)) drawn.delete(id);
  for (const n of nodes) {
    const key = JSON.stringify(n);
    if (drawn.get(n.id) === key) continue;
    drawn.set(n.id, key);
    map.node(n);
  }
}
```

A card has `icon`, `title` (the name), `subtitle` (kind, tool, model), `text` (the task, or the last
note for a delegate), `status` with `busy` for work, and badges for context, tokens and state.

**5. Edges.** A spawn is a dashed `elbow` with an arrow, from the bottom of the lead to the top of the
card. A delegate is a muted `elbow` from the left side of its parent to its own left side, with no arrow.
For a graph that runs left to right, use `fromSide: "right"` and `toSide: "left"`. Give each edge a stable id, such as `link:<agent>`. Edges do not go round cards: for a second card in a
column, use the outer side of both cards.

**6. A drag.** Give each delegate `follow: <parent id>`. The canvas then moves it with its parent, and the
one `move` event of the drag lists both. Save each place, and treat a drop in another fence as a new task.

```ts check
import { ui } from "kubiq";

const map = ui.canvas("map");
const places = new Map<string, { x: number; y: number }>();
const agents: { id: string; task: string; parent?: string }[] = [];

map.on("move", (e) => {
  for (const m of e.nodes) {
    const a = agents.find((x) => x.id === m.id);
    if (!a) continue;
    places.set(a.id, { x: m.x, y: m.y });
    if (!a.parent && m.group) a.task = m.group;            // open ground keeps the task
  }
  // then delete the signature of each moved node, and draw
});
```

**7. Permission in the inspector.** The request sits at the top of the panel, with why, the exact command
and two buttons. The team view lists open requests with a button that selects the card. The canvas only
marks the card, so that a person reads the command before the answer.

```tsx check
import { ui } from "kubiq";
import { Column, Row, Text, Code, Button, Panel, Spacer } from "kubiq/a2ui";

const panel = ui.a2ui("inspector");
let ask: { why: string; command: string } | null = { why: "CI signs the pushed branch.", command: "git push origin feat/sign" };
const answer = (allow: boolean) => { ask = null; ui.toast(allow ? "Allowed" : "Denied"); panel.refresh(); };

panel.render(() => ask ? (
  <Panel title="Permission needed" icon="shield-alert" tone="warning">
    <Column gap={8}>
      <Text text={ask.why} />
      <Code text={ask.command} language="bash" height={44} />
      <Row>
        <Button label="Deny" onClick={() => answer(false)} />
        <Spacer />
        <Button label="Allow" variant="primary" icon="check" onClick={() => answer(true)} />
      </Row>
    </Column>
  </Panel>
) : <Text text="No request is open." variant="caption" />);
```

Put toolbar and canvas in one surface with `<Surface surface={map} />`, and the inspector and a task
table in two tabs. A table row selects the first agent and calls `map.fit({ ids: [taskId] })` and `layout.focus`.

**8. The live side.** Ask first and listen after it. When `start` fails, set the switch back, say why in a
toast and keep the simulated team. When there is no agent, put an `Empty` in the place of the canvas that says
what to do. [kubiq.md](../reference/kubiq.md) has the calls.

```ts check
import { agents, projects, tasks, type Agent, type Task } from "kubiq";

export class Live {
  project: string | null = null;
  tasks: Task[] = [];
  agents: Agent[] = [];
  #off: (() => void)[] = [];
  constructor(private changed: () => void) {}

  async start(): Promise<void> {
    const [project, t, a] = await Promise.all([projects.current(), tasks.list(), agents.list()]);
    this.stop();
    this.project = project?.id ?? null; this.tasks = t; this.agents = a;
    this.#off = [
      projects.on("change", (e) => { this.project = e.current; this.changed(); }),
      tasks.on("change", (e) => { this.tasks = e.tasks; this.changed(); }),
      agents.on("change", (e) => { this.agents = e.agents; this.changed(); }),
    ];
  }
  stop(): void { for (const off of this.#off) off(); this.#off = []; }
  async move(task: string, status: Task["status"]): Promise<void> {
    if (this.project) await tasks.move(this.project, task, status);
  }
}
```

A live agent has no log, no tools and no tokens. Leave those panels out, and do not show a zero.

## Traps

* **A removed node takes its edges.** A cache that still holds an edge never draws it again (step 4).
* **Filter a card with its delegates.** If only the delegate matches a state, show both, or the delegate
  has no parent and no rail.
* **A new card can be hidden by the filter.** Put it in a task that the session filter shows, and open the
  state filter. Then select it.
* **A dropped card can cover another.** Keep it where the person put it, and offer `Rearrange`.
* **Today a card has one dot, one title line and badges.** There is no ring, corner chip or tooltip, and
  the title is cut. Put context in a badge and give it a warning tone near the limit.
* **A narrow fence cuts its subtitle first.** Put what must stay readable in the title or in a badge.
* **Today a `CheckBox` in a steps file needs a point.** A click on its label does nothing.

## Check it

Start each steps file with `{"command":"pause"}`, move time with `{"command":"step"}`, and use places
such as `{"node":"build","surface":"teams"}` and `{"text":"Allow"}` ([verify.md](../reference/verify.md)).

1. Select the waiting card. The inspector shows the command. Allow: the dot, the word and the count of
   open requests change.
2. Run again and deny. The agent does something else and does not stay blocked.
3. Step until a new agent appears. It has an edge to its starter, and no other card moves.
4. Drag a card to another fence, then `Rearrange`. Its delegates are under it.
5. Set each filter and set it back. All edges return.
6. Press Live with no permission: a toast says why, and the simulated team stays. Then write a test with fake
   data in its `kubiq` field: agents, a task that changes, a project with no agent, no project.
7. In both themes, at 1440x900 and 1100x700, names, states and both buttons are readable.

## Change the subject

* **CI pipeline map.** A card is a job, a fence is a stage, an edge is `needs`, and the permission is a
  manual approval. Shards are delegates, and logs go in a `Log` in a bottom panel. Arrange by depth in the
  graph ([diagram-editor](diagram-editor.md)).
* **Worker fleet.** A card is a worker, a fence is a queue. Confirm before a drag drains a worker.
* **Incident room.** The permission is "run this fix". Real data: [permissions.md](../reference/permissions.md).
