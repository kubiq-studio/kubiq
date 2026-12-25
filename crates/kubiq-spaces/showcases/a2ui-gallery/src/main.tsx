// The A2UI gallery: every component of `kubiq/a2ui`, live, with its source and its data.

import { ui, layout, commands, state, fs, type A2uiSurface } from "kubiq";
import * as catalog from "kubiq/a2ui";
import { Badge, Button, Cell, Code, Column, Grid, IconButton, Log, Panel, Row, Scroll, Spacer, Text, Toolbar, Tree } from "kubiq/a2ui";
import type { Example, Group, MakeGroup, Tools } from "./example";
import { pretty, sourceOf } from "./source";
import { layoutGroup } from "./groups/layout";
import { inputsGroup } from "./groups/inputs";
import { dataGroup } from "./groups/data";
import { chartsGroup } from "./groups/charts";
import { feedbackGroup } from "./groups/feedback";
import { kubiqGroup } from "./groups/kubiq";

interface Stage { group: Group; surface: A2uiSurface; first: string }

const makers: MakeGroup[] = [layoutGroup, inputsGroup, dataGroup, chartsGroup, feedbackGroup, kubiqGroup];
const sources: Record<string, string> = {};
const open = new Set<string>();
const events: Array<{ time: string; text: string }> = [];
let count = 0;

const stages: Stage[] = makers.map(makeStage);
let current = stages[0]!;
/** One example alone, or `null` for the whole group. */
let only: string | null = null;

const nav = ui.a2ui("nav", { selected: "layout", expanded: ["layout"] });
const data = ui.a2ui("data", { json: "" });
const seen = ui.a2ui("seen", { lines: [] as typeof events });

function note(text: string): void {
  count += 1;
  events.push({ time: String(count).padStart(3, "0"), text });
  if (events.length > 200) events.shift();
  seen.set("/lines", events.slice());
  layout.update("events", { badge: String(count) });
}

const brief = (value: unknown): string => {
  const text = JSON.stringify(value) ?? "";
  return text.length > 160 ? `${text.slice(0, 159)}…` : text;
};

function makeStage(make: MakeGroup): Stage {
  let surface!: A2uiSurface;
  const tools: Tools = {
    log: (name) => (event) => note(`${name} ${brief(event.context ?? {})}`),
    get: (pointer) => surface.get(pointer),
    set: (pointer, value) => { surface.set(pointer, value); surface.refresh(); showModel(); },
  };
  const group = make(tools);
  const first = JSON.stringify(group.model);
  surface = ui.a2ui(`stage-${group.id}`, JSON.parse(first));
  const stage: Stage = { group, surface, first };
  surface.onInput((pointer, value) => {
    note(`${pointer} = ${brief(value)}`);
    surface.refresh();
    showModel();
  });
  return stage;
}

function showModel(): void {
  data.set("/json", pretty(current.surface.model));
}

function toggle(id: string): void {
  if (open.has(id)) open.delete(id); else open.add(id);
  current.surface.refresh();
}

function frame(example: Example) {
  const shown = open.has(example.id);
  return (
    <Cell key={example.id} span={only ? 12 : example.span ?? 6}>
      <Panel title={example.title} subtitle={example.uses.length > 1 ? example.uses.join(", ") : undefined}
        actions={[<IconButton id={`src-${example.id}`} icon="code" label={shown ? "Hide the source" : "Show the source"} active={shown} onClick={() => toggle(example.id)} />]}>
        <Column gap={10}>
          <Text variant="caption" tone="muted" text={example.note} />
          {example.render()}
          {shown ? <Code language="tsx" text={sourceOf(sources[current.group.id] ?? "", example.id)} /> : null}
        </Column>
      </Panel>
    </Cell>
  );
}

function drawStage(stage: Stage): void {
  const { group, surface } = stage;
  surface.render(() => {
    const list = group.examples.filter((e) => only === null || e.id === only);
    const all = list.every((e) => open.has(e.id));
    return (
      <Column>
        <Toolbar>
          <Text variant="h3" text={group.title} />
          <Badge text={only ? "1 example" : `${list.length} examples`} tone="muted" />
          <Spacer />
          {only ? <Button id="show-group" label="Show the group" icon="layout-grid" onClick={() => pick(group.id)} /> : null}
          <Button id="all-sources" label={all ? "Hide sources" : "Show sources"} icon="code" onClick={() => {
            for (const e of list) if (all) open.delete(e.id); else open.add(e.id);
            surface.refresh();
          }} />
          <Button id="reset" label="Reset values" icon="rotate-ccw" onClick={reset} />
        </Toolbar>
        <Scroll>
          <Column gap={10}>
            <Text tone="muted" text={group.about} />
            <Grid gap={10}>{list.map(frame)}</Grid>
          </Column>
        </Scroll>
      </Column>
    );
  });
}

function reset(): void {
  const first = JSON.parse(current.first) as Record<string, unknown>;
  for (const [key, value] of Object.entries(first)) current.surface.set(`/${key}`, value);
  current.surface.refresh();
  showModel();
}

/** `id` is a group, or `group/example`. */
function pick(id: string): void {
  const [groupId, exampleId] = id.split("/");
  const next = stages.find((s) => s.group.id === groupId);
  if (!next) return;
  const changed = next !== current;
  current = next;
  only = exampleId ?? null;
  state.set("at", id);
  nav.set("/selected", id);
  if (changed || !nav.model.expanded.includes(groupId!)) nav.set("/expanded", [groupId!]);
  current.surface.refresh();
  if (changed) layout.update("stage", { surface: current.surface, title: current.group.title, icon: current.group.icon });
  showModel();
}

nav.render(() => (
  <Tree fill selected={{ path: "/selected" }} expanded={{ path: "/expanded" }} onSelect={(e) => pick(e.context.id)}
    nodes={stages.map(({ group }) => ({
      id: group.id, label: group.title, icon: group.icon, badge: group.examples.length,
      children: group.examples.map((e) => ({ id: `${group.id}/${e.id}`, label: e.title })),
    }))} />
));
data.render(<Code fill language="json" text={{ path: "/json" }} />);
seen.render(<Log fill follow lines={{ path: "/lines" }} />);

stages.forEach(drawStage);
layout.set({
  left: { size: 230, panels: [{ id: "nav", title: "Components", icon: "blocks", surface: nav }] },
  centre: { panels: [{ id: "stage", title: current.group.title, icon: current.group.icon, surface: current.surface, flush: true }] },
  right: {
    size: 310, direction: "column", groups: [
      { share: 1.4, panels: [{ id: "model", title: "Model of the surface", icon: "braces", surface: data, flush: true }] },
      { panels: [{ id: "events", title: "Events", icon: "activity", surface: seen, flush: true }] },
    ],
  },
});

commands.add({ id: "reset", title: "Reset values", icon: "rotate-ccw", run: reset });
stages.forEach(({ group }) => commands.add({ id: `show-${group.id}`, title: `Show ${group.title}`, icon: group.icon, run: () => pick(group.id) }));

// Every export of `kubiq/a2ui` that starts with a capital is a component. The gallery must show each one.
const names = Object.keys(catalog).filter((n) => /^[A-Z][a-z]/.test(n));
const shown = new Set(stages.flatMap((s) => s.group.examples.flatMap((e) => e.uses)));
const missing = names.filter((n) => !shown.has(n));
if (missing.length) console.warn(`No example shows: ${missing.join(", ")}`);
ui.status([
  { id: "count", icon: "blocks", text: `${names.length - missing.length} of ${names.length} components`, tone: missing.length ? "warning" : "success" },
  { id: "api", icon: "tag", text: "API 0.3", tone: "muted" },
]);

pick(state.get("at", "layout"));
note("Change a control, and see it here");

// The source of an example is its own file in the bundle, so it is always the code that runs.
for (const { group, surface } of stages) {
  fs.read(`$bundle/src/groups/${group.id}.tsx`).then(
    (text) => { sources[group.id] = text; surface.refresh(); },
    (error) => { console.error(`The source of ${group.id} did not load`, error); },
  );
}
