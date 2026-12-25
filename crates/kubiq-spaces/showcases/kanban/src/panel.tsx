// The right panel: the editor of the selected card, or a summary of the sprint.

import { ui, bind } from "kubiq";
import { Column, Row, Text, TextField, Select, Slider, Button, Status, Progress, Badge, KeyValue, Divider, Spacer, Panel } from "kubiq/a2ui";
import { LANES, counts, type Board, type Card } from "./board";
import { EPICS, PEOPLE } from "./data";
import { PRIORITY, epicOf, personName } from "./canvas";

interface Form {
  title: string; lane: string; priority: string; assignee: string; epic: string; notes: string;
  labels: string; done: number;
}

export const panel = ui.a2ui<Form>("card-panel", { title: "", lane: "backlog", priority: "medium", assignee: "none", epic: "checkout", notes: "", labels: "", done: 0 });

export function load(card: Card): void {
  panel.set("/title", card.title);
  panel.set("/lane", card.lane);
  panel.set("/priority", card.priority);
  panel.set("/assignee", card.assignee || "none");
  panel.set("/epic", card.epic);
  panel.set("/notes", card.notes);
  panel.set("/labels", card.labels.join(", "));
  panel.set("/done", card.done);
}

export function read(card: Card): Partial<Card> {
  const m = panel.model;
  return {
    title: m.title.trim() || card.title,
    lane: m.lane as Card["lane"],
    priority: m.priority as Card["priority"],
    assignee: m.assignee === "none" ? "" : m.assignee,
    epic: m.epic,
    notes: m.notes,
    labels: m.labels.split(",").map((s) => s.trim()).filter(Boolean),
    done: Math.round(m.done),
  };
}

export interface Actions { save(): void; remove(): void; close(): void; open(key: string): void }

export function editor(card: Card, actions: Actions) {
  return (
    <Column gap={10}>
      <Row align="center" gap={8}>
        <Text text={card.key} variant="h3" />
        <Badge text={PRIORITY[card.priority].name} tone={PRIORITY[card.priority].tone} />
        <Badge text={epicOf(card.epic).name} tone={epicOf(card.epic).tone} />
        <Spacer />
        <Button label="Close" variant="borderless" onClick={actions.close} />
      </Row>
      <TextField id="title" key={`title-${card.key}`} label="Title" value={bind("/title")} />
      <Row gap={8}>
        <Select label="Lane" value={bind("/lane")} width={134} options={LANES.map((l) => ({ label: l.title, value: l.id }))} />
        <Select label="Priority" value={bind("/priority")} width={134} options={Object.entries(PRIORITY).map(([value, p]) => ({ label: p.name, value }))} />
      </Row>
      <Row gap={8}>
        <Select label="Assignee" value={bind("/assignee")} width={134} options={[{ label: "Unassigned", value: "none" }, ...PEOPLE.map((p) => ({ label: p.name, value: p.id }))]} />
        <Select label="Epic" value={bind("/epic")} width={134} options={EPICS.map((e) => ({ label: e.name, value: e.id }))} />
      </Row>
      <TextField key={`labels-${card.key}`} label="Labels" value={bind("/labels")} />
      <TextField key={`notes-${card.key}`} label="Notes" value={bind("/notes")} variant="longText" />
      {card.subtasks ? (
        <Column gap={4}>
          <Progress value={card.done / card.subtasks} label={`${card.done} of ${card.subtasks} subtasks done`} tone={card.done === card.subtasks ? "success" : "accent"} />
          <Slider key={`done-${card.key}`} label="Subtasks done" min={0} max={card.subtasks} step={1} value={bind("/done")} />
        </Column>
      ) : null}
      <Divider />
      <Row justify="spaceBetween">
        <Button label="Delete" variant="danger" icon="trash-2" onClick={actions.remove} />
        <Button label="Save changes" variant="primary" onClick={actions.save} />
      </Row>
    </Column>
  );
}

export function summary(board: Board, actions: Actions) {
  const n = counts(board);
  const done = board.cards.filter((c) => c.lane === "done").length;
  const urgent = board.cards.filter((c) => c.priority === "highest" && c.lane !== "done");
  return (
    <Column gap={12}>
      <Column gap={2}>
        <Text text="Sprint 24" variant="h2" />
        <Text text="Select a card to edit it. Drag a card to move it." variant="caption" />
      </Column>
      <Progress value={board.cards.length ? done / board.cards.length : 0} label={`${done} of ${board.cards.length} cards done`} tone="success" />
      <Panel title="Work in progress" icon="gauge">
        <Column gap={8}>
          {n.filter((l) => l.limit !== null).map((l) => (
            <Progress key={l.id} value={Math.min(1, l.count / l.limit!)} tone={l.over ? "warning" : "accent"}
              label={`${LANES.find((x) => x.id === l.id)!.title}: ${l.count} of ${l.limit}${l.over ? ", over the limit" : ""}`} />
          ))}
        </Column>
      </Panel>
      <Panel title="By epic" icon="layers">
        <KeyValue items={EPICS.map((e) => {
          const all = board.cards.filter((c) => c.epic === e.id);
          return { key: e.name, value: `${all.filter((c) => c.lane === "done").length} of ${all.length} done` };
        })} />
      </Panel>
      {urgent.length ? (
        <Panel title="Highest priority" icon="chevrons-up" tone="danger">
          <Column gap={8}>
            {urgent.map((c) => (
              <Column key={c.key} gap={2}>
                <Status text={`${c.key} · ${personName(c.assignee)}`} tone="danger" />
                <Text text={c.title} />
                <Row><Button label="Open card" onClick={() => actions.open(c.key)} /></Row>
              </Column>
            ))}
          </Column>
        </Panel>
      ) : null}
    </Column>
  );
}
