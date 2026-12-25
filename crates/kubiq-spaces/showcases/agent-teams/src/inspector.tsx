// The right panel: one agent, or the state of the whole team.

import { ui, bind } from "kubiq";
import { Column, Row, Text, Status, Button, Panel, KeyValue, Progress, Stat, Code, TextField, Divider, Badge, Spacer, Empty } from "kubiq/a2ui";
import { bucket, cost, working, type Agent, type Sim } from "./sim";
import { STATE, tokens, identity } from "./draw";

export const panel = ui.a2ui("inspector", { draft: "" });

export interface Actions {
  answer(id: string, allow: boolean): void;
  send(id: string): void;
  select(id: string | null): void;
}

const WHO = { you: "You", agent: "Agent", tool: "Tool" };

function ask(a: Agent, actions: Actions) {
  const p = a.pending!;
  return (
    <Panel title="Permission needed" icon="shield-alert" tone="warning">
      <Column gap={8}>
        <Text text={p.why} />
        <Code text={p.command} language="bash" height={44} />
        <Row gap={8}>
          <Button label="Deny" onClick={() => actions.answer(a.id, false)} />
          <Spacer />
          <Button label="Allow" variant="primary" icon="check" onClick={() => actions.answer(a.id, true)} />
        </Row>
      </Column>
    </Panel>
  );
}

export function agent(sim: Sim, a: Agent, actions: Actions) {
  const s = STATE[a.state];
  const task = sim.tasks.find((t) => t.id === a.task);
  const parent = a.by ? sim.agent(a.by) : undefined;
  const delegates = sim.agents.filter((d) => d.delegate && d.by === a.id);
  return (
    <Column gap={10}>
      <Column gap={2}>
        <Row align="center" gap={8}>
          <Text text={a.name} variant="h3" />
          <Spacer />
          <Button label="Close" variant="borderless" onClick={() => actions.select(null)} />
        </Row>
        <Text text={identity(a)} variant="caption" />
        <Status text={`${s.word} · ${a.note}`} tone={s.tone} busy={working(a.state)} />
      </Column>
      {a.pending ? ask(a, actions) : null}
      <Panel title="Conversation" icon="message-square">
        <Column gap={8}>
          {a.log.slice(-4).map((line, i) => (
            <Column key={`${a.log.length}-${i}`} gap={1}>
              {line.who === "tool" ? (
                <Text text={`▸ ${line.text}`} variant="mono" tone="muted" />
              ) : (
                <Column gap={1}>
                  <Text text={line.who === "you" ? "You" : a.name} variant="caption" tone={line.who === "you" ? "accent" : "muted"} />
                  <Text text={line.text} />
                </Column>
              )}
            </Column>
          ))}
          {a.delegate ? null : (
            <Row gap={6} align="end">
              <TextField weight={1} value={bind("/draft")} placeholder={`Message ${a.name}`} />
              <Button label="Send" onClick={() => actions.send(a.id)} />
            </Row>
          )}
        </Column>
      </Panel>
      <Panel title="Tools in use" icon="wrench">
        {a.tools.length ? (
          <KeyValue items={a.tools.slice(-4).map((t) => ({ key: t.name, value: `${t.uses} ${t.uses === 1 ? "call" : "calls"}`, mono: true }))} />
        ) : (
          <Text text="No tool call yet." variant="caption" />
        )}
      </Panel>
      <Panel title="Spend" icon="coins">
        <Column gap={8}>
          <Row gap={8}>
            <Stat weight={1} label="Tokens" value={tokens(a.tokens)} spark={a.spend} />
            <Stat weight={1} label="Cost" value={`$${cost(a).toFixed(2)}`} caption={a.tokens ? `${Math.round(a.cached * 100)}% cached` : "nothing spent"} />
          </Row>
          {a.delegate ? null : <Progress value={a.ctx / 100} label={`Context window ${a.ctx}% full`} tone={a.ctx >= 90 ? "danger" : a.ctx >= 75 ? "warning" : "success"} />}
        </Column>
      </Panel>
      <KeyValue items={[
        { key: "Task", value: task?.title ?? "none" },
        { key: "Started by", value: parent?.name ?? "you" },
        ...(delegates.length ? [{ key: "Delegates", value: delegates.map((d) => `${d.name} (${STATE[d.state].word})`).join(", ") }] : []),
      ]} />
    </Column>
  );
}

export function team(sim: Sim, actions: Actions) {
  const waiting = sim.agents.filter((a) => a.pending);
  const count = (b: string) => sim.agents.filter((a) => bucket(a.state) === b).length;
  const total = sim.agents.reduce((n, a) => n + a.tokens, 0);
  const money = sim.agents.reduce((n, a) => n + cost(a), 0);
  return (
    <Column gap={12}>
      <Column gap={2}>
        <Text text="Team" variant="h2" />
        <Text text="Select a card to read its conversation." variant="caption" />
      </Column>
      <Row gap={6}>
        <Badge text={`${count("running")} running`} tone="info" />
        <Badge text={`${count("waiting")} waiting`} tone="warning" />
        <Badge text={`${count("error")} error`} tone="danger" />
        <Badge text={`${count("ended")} ended`} tone="muted" />
      </Row>
      {waiting.length ? (
        <Panel title="Needs you" icon="shield-alert" tone="warning">
          <Column gap={10}>
            {waiting.map((a) => (
              <Column key={a.id} gap={4}>
                <Status text={a.name} tone="warning" />
                <Text text={a.pending!.command} variant="mono" />
                <Row><Button label="Review request" onClick={() => actions.select(a.id)} /></Row>
              </Column>
            ))}
          </Column>
        </Panel>
      ) : (
        <Panel title="Needs you" icon="shield-check">
          <Empty title="No request is open" text="An agent that needs a permission shows here." />
        </Panel>
      )}
      <Row gap={8}>
        <Stat weight={1} label="Tokens" value={tokens(total)} />
        <Stat weight={1} label="Cost" value={`$${money.toFixed(2)}`} />
      </Row>
      <Divider />
      <Panel title="Most context used" icon="gauge">
        <Column gap={8}>
          {sim.agents.filter((a) => !a.delegate).sort((a, b) => b.ctx - a.ctx).slice(0, 3).map((a) => (
            <Progress key={a.id} value={a.ctx / 100} label={a.name} tone={a.ctx >= 75 ? "warning" : "success"} />
          ))}
        </Column>
      </Panel>
    </Column>
  );
}
