// The panels of the live side: one agent, the team, and the tasks with what a person can change.

import { ui, bind, type A2uiSurface } from "kubiq";
import { Badge, Button, Column, Empty, KeyValue, Panel, Progress, Row, Select, Spacer, Status, Table, Text, TextField, Toolbar } from "kubiq/a2ui";
import { bucket, working, type Agent } from "./sim";
import { STATE, ctxTone, identity } from "./draw";
import { STATUS, statusWord, type Live } from "./live";

type Click = () => void;
const context = (a: Agent) => <Progress value={a.ctx / 100} label={`${a.name}: context ${a.ctx}% full`} tone={ctxTone(a.ctx) === "default" ? "success" : ctxTone(a.ctx)} />;

export function liveAgent(live: Live, a: Agent, close: Click) {
  const s = STATE[a.state];
  const parent = a.by ? live.agent(a.by) : undefined;
  return (
    <Column gap={10}>
      <Column gap={2}>
        <Row align="center" gap={8}>
          <Text text={a.name} variant="h3" />
          <Spacer />
          <Button label="Close" variant="borderless" onClick={close} />
        </Row>
        <Text text={identity(a)} variant="caption" />
        <Status text={s.word} tone={s.tone} busy={working(a.state)} />
      </Column>
      {a.pending || a.state === "needsYou" ? (
        <Panel title="Needs you" icon="shield-alert" tone="warning"><Text text="Answer it in Kubiq. A space cannot read or answer a request of an agent." /></Panel>
      ) : null}
      {context(a)}
      <KeyValue items={[
        { key: "Task", value: live.tasks.find((t) => t.id === a.task)?.title ?? "none" },
        { key: "Started by", value: parent?.name ?? "you" },
        { key: "Branch", value: a.branch || "none", mono: true },
      ]} />
      <Text text="The conversation stays in Kubiq." variant="caption" />
    </Column>
  );
}

export function liveTeam(live: Live) {
  const count = (b: string) => live.agents.filter((a) => bucket(a.state) === b).length;
  const open = live.all.filter((t) => t.status !== "done" && t.status !== "abandoned");
  return (
    <Column gap={12}>
      <Column gap={2}>
        <Text text={live.project?.name ?? "No project"} variant="h2" />
        <Text text={`${live.agents.length} agents, ${open.length} open tasks`} variant="caption" />
      </Column>
      <Row gap={6}>
        <Badge text={`${count("running")} running`} tone="info" />
        <Badge text={`${count("waiting")} waiting`} tone="warning" />
        <Badge text={`${count("error")} error`} tone="danger" />
        <Badge text={`${count("ended")} ended`} tone="muted" />
      </Row>
      {live.agents.length ? (
        <Panel title="Most context used" icon="gauge">
          <Column gap={8}>{[...live.agents].sort((a, b) => b.ctx - a.ctx).slice(0, 3).map((a) => <Column key={a.id}>{context(a)}</Column>)}</Column>
        </Panel>
      ) : null}
    </Column>
  );
}

/** What the canvas shows when there is no card. */
export function nobody(live: Live, back: Click) {
  return live.project ? (
    <Empty fill icon="bot" title="No agent works in this project" text="Start one in Kubiq and it shows here. The Tasks panel on the right has the tasks of the project.">
      <Button label="Show the simulated team" onClick={back} />
    </Empty>
  ) : (
    <Empty fill icon="folder" title="No project is open" text="Open a project in Kubiq. Its agents and tasks then show here.">
      <Button label="Show the simulated team" onClick={back} />
    </Empty>
  );
}

const TONE: Record<string, "info" | "success" | "warning" | "muted" | "default"> = { "in-progress": "info", "in-review": "info", done: "success", blocked: "warning", abandoned: "muted" };
let chosen: string | null = null;

/** The tasks. A click opens one, and its status can change. `tasks` has `/draft` in its model. */
export function liveTasks(live: Live, surface: A2uiSurface<{ draft: string }>, pick: (task: string) => void) {
  const task = live.all.find((t) => t.id === chosen);
  const failed = (e: Error) => { console.warn(e.message); ui.toast(e.message, "danger"); };
  const add = async () => {
    const title = surface.model.draft.trim();
    if (!title) return;
    await live.create(title).then(() => surface.set("/draft", ""), failed);
  };
  return (
    <Column gap={0}>
      <Toolbar>
        <TextField weight={1} value={bind("/draft")} placeholder="Name a new task" />
        <Button label="Add" icon="plus" onClick={add} disabled={!live.project} />
      </Toolbar>
      {task ? (
        <Panel title={task.title} icon="mode-tasks">
          <Column gap={6}>
            <Select label="Status" value={task.status} options={Object.entries(STATUS).map(([value, label]) => ({ value, label }))}
              onChange={(e) => live.move(task.id, e.context.value).catch(failed)} />
            {task.waitsOn.length ? <Text variant="caption" tone="warning" text={`Waits for ${task.waitsOn.map((id) => live.all.find((t) => t.id === id)?.title ?? "another task").join(", ")}`} /> : null}
          </Column>
        </Panel>
      ) : null}
      <Table rowKey="id" fill selected={chosen} empty={live.project ? "No task yet. Add one above." : "No project is open."}
        columns={[{ key: "title", title: "Task" }, { key: "agents", title: "Agents", kind: "number", width: 60, align: "end" }, { key: "status", title: "Status", kind: "status", width: 118 }]}
        rows={live.all.map((t) => ({
          id: t.id, title: t.title, agents: live.agents.filter((a) => a.task === t.id).length,
          status: { text: statusWord(t.status), tone: TONE[t.status] ?? "default" },
        }))}
        onRow={(e) => { chosen = chosen === e.context.key ? null : e.context.key; pick(e.context.key); surface.refresh(); }} />
    </Column>
  );
}
