// Release Form: four steps of a form, the summary beside it, and the run of the release.

import { ui, layout, commands, space, state, bind } from "kubiq";
import {
  Badge, Button, Callout, CheckBox, ChoicePicker, Column, DateTimeInput, Divider, Icon, KeyValue, Log, Panel, Row, Scroll, Segmented, Select,
  Slider, Spacer, Status, Steps, Text, TextField, Toolbar,
} from "kubiq/a2ui";
import * as r from "./release";
import type { Draft, Field, Line } from "./release";

type Mode = "form" | "running" | "done" | "stopped";

const form = ui.a2ui<Draft>("form", { ...r.EMPTY, ...state.get<Partial<Draft>>("draft", {}) });
const side = ui.a2ui("side");
const log = ui.a2ui("log", { lines: [] as Line[] });

let step = 0;
let furthest = 0;
/** Steps on which the user pressed Next with something wrong. Only these show a problem of an untouched field. */
const tried = new Set<number>();
const touched = new Set<Field>();
let mode: Mode = "form";
let paused = false;
let at = { task: 0, line: 0 };
let seconds = 0;

const draft = (): Draft => form.model;

function refresh(): void {
  form.refresh();
  side.refresh();
  const d = draft();
  const left = r.STEPS.reduce((n, _, i) => n + Object.keys(r.stepProblems(d, i)).length, 0);
  const words: Record<Mode, { text: string; tone: "warning" | "success" | "info" | "danger" }> = {
    form: left ? { text: `${left} ${left === 1 ? "answer" : "answers"} missing`, tone: "warning" } : { text: "Ready to release", tone: "success" },
    running: { text: "Release runs", tone: "info" }, done: { text: "Released", tone: "success" }, stopped: { text: "Rolled back", tone: "danger" },
  };
  ui.status([{ id: "state", icon: "rocket", ...words[mode] }, { id: "env", icon: "server", text: d.env, tone: "muted" }]);
}

form.onInput((pointer) => {
  const field = pointer.slice(1).split("/")[0] as Field;
  touched.add(field);
  // A service has its own people, so a person of another one goes.
  if (field === "service" && !r.service(draft()).people.includes(draft().approver)) form.set("/approver", "");
  state.set("draft", draft());
  refresh();
});

function go(to: number): void {
  step = to;
  furthest = Math.max(furthest, to);
  refresh();
}

function next(): void {
  if (Object.keys(r.stepProblems(draft(), step)).length) { tried.add(step); refresh(); return; }
  if (step < r.STEPS.length - 1) go(step + 1);
  else void begin();
}

async function begin(): Promise<void> {
  const d = draft();
  const first = r.STEPS.findIndex((_, i) => Object.keys(r.stepProblems(d, i)).length);
  if (first >= 0) { tried.add(first); go(first); return; }
  mode = "running";
  at = { task: 0, line: 0 };
  seconds = 0;
  log.set("/lines", []);
  frame(true);
  refresh();
}

// ── the fields ───────────────────────────────────────────────────────────────

/** The problem of a field, when the user has been there. */
function trouble(field: Field) {
  const text = touched.has(field) || tried.has(step) ? r.stepProblems(draft(), step)[field] : undefined;
  return text ? (
    <Row key={`${field}-problem`} id={`${field}-problem`} gap={6}>
      <Icon name="circle-alert" tone="danger" size={14} />
      <Text variant="caption" tone="danger" text={text} />
    </Row>
  ) : null;
}
const options = (...values: string[]) => values.map((v) => ({ label: v[0]!.toUpperCase() + v.slice(1), value: v }));

function what() {
  const d = draft();
  const s = r.service(d);
  return (
    <Column gap={16}>
      <Column gap={6}>
        <Select id="service" width={300} label="Service" value={bind("/service")} options={r.SERVICES.map((x) => ({ label: x.id, value: x.id }))} />
        <Text variant="caption" tone="muted" text={`${s.live} is live. ${s.owner} owns it, on ${s.replicas} pods.`} />
      </Column>
      <Segmented id="kind" label="Kind of change" value={bind("/kind")} options={options("patch", "minor", "major")} />
      <Column gap={6}>
        <Row gap={8} align="end">
          <TextField id="version" weight={1} label="New version" value={bind("/version")} placeholder={r.suggest(d)} />
          <Button id="suggest" label={`Use ${r.suggest(d)}`} onClick={() => { form.set("/version", r.suggest(draft())); touched.add("version"); refresh(); }} />
        </Row>
        {trouble("version")}
      </Column>
      <Column gap={6}>
        <TextField id="notes" label="What changes for the user" variant="longText" rows={4} value={bind("/notes")} placeholder="Refunds now show in the ledger at once." />
        {trouble("notes")}
      </Column>
      {d.kind === "major" ? <Callout tone="warning" icon="triangle-alert" title="A major change" text="Clients that use the old interface stop working. Tell their owners before you go on." /> : null}
    </Column>
  );
}

function where() {
  const d = draft();
  return (
    <Column gap={16}>
      <Segmented id="env" label="Environment" value={bind("/env")} options={options("staging", "production")} />
      <Column gap={6}>
        <ChoicePicker id="regions" label="Regions" variant="multipleSelection" value={bind("/regions")} options={r.REGIONS} />
        {trouble("regions")}
      </Column>
      <Select id="strategy" width={300} label="How the new version takes over" value={bind("/strategy")}
        options={[{ label: "Rolling: replace the pods in groups", value: "rolling" }, { label: "Canary: a part of the traffic first", value: "canary" }, { label: "Blue and green: switch at one moment", value: "blue-green" }]} />
      {d.strategy === "canary" ? (
        <Panel title="Canary" icon="bird">
          <Column gap={12}>
            <Slider id="canary" label="Share of the traffic, in percent" value={bind("/canary")} min={5} max={50} step={5} />
            <Segmented id="window" label="Minutes to watch" value={bind("/window")} options={options("10", "30", "60")} />
            <Text variant="caption" tone="muted" text={`About ${Math.max(1, Math.round((r.service(d).replicas * d.canary) / 100))} of ${r.service(d).replicas} pods in each region get the new version first.`} />
          </Column>
        </Panel>
      ) : null}
      {d.strategy === "blue-green" ? <Callout tone="info" icon="info" title="Twice the pods for one hour" text={`Each region runs ${r.service(d).replicas * 2} pods until the old ones stop.`} /> : null}
    </Column>
  );
}

function when() {
  const d = draft();
  const s = r.service(d);
  return (
    <Column gap={16}>
      <Segmented id="start" label="Start" value={bind("/start")} options={[{ label: "After I confirm", value: "now" }, { label: "At a set time", value: "later" }]} />
      {d.start === "later" ? (
        <Column gap={6}>
          <DateTimeInput id="when" label="Day and time" enableDate enableTime value={bind("/when")} />
          {trouble("when")}
        </Column>
      ) : null}
      {r.inFreeze(d) ? (
        <Callout tone="warning" icon="snowflake" title="Production is frozen" text={`From ${r.FREEZE.text}. A release needs a reason, and the on-call team sees it.`}>
          <Column gap={6}>
            <TextField id="reason" label="Why this cannot wait" value={bind("/reason")} placeholder="Refunds fail for all customers." />
            {trouble("reason")}
          </Column>
        </Callout>
      ) : null}
      {r.production(d) ? (
        <Column gap={16}>
          <Column gap={6}>
            <Select id="approver" width={300} label="Approved by" placeholder="Choose a person" value={bind("/approver")} options={s.people.map((p) => ({ label: p, value: p }))} />
            {trouble("approver")}
          </Column>
          <Column gap={8}>
            <CheckBox id="tests" label="All tests passed on staging" value={bind("/tests")} />
            {trouble("tests")}
            {s.database ? <CheckBox id="rollback" label="The migration can go back" value={bind("/rollback")} /> : null}
            {s.database ? trouble("rollback") : null}
          </Column>
        </Column>
      ) : <Callout tone="info" icon="info" title="Staging needs no approval" text="The team gets a message when the release starts." />}
      <CheckBox id="alerts" label="Hold the alerts of this service while it restarts" value={bind("/pauseAlerts")} />
    </Column>
  );
}

function summary() {
  const d = draft();
  const s = r.service(d);
  const part = (index: number, icon: string, items: Array<{ key: string; value: string; mono?: boolean; tone?: "warning" }>) => (
    <Panel key={String(index)} title={r.STEPS[index]!.title} icon={icon} actions={[<Button id={`edit-${index}`} label="Edit" variant="borderless" onClick={() => go(index)} />]}>
      <KeyValue items={items} />
    </Panel>
  );
  return (
    <Column gap={12}>
      {part(0, "package", [{ key: "Service", value: s.id, mono: true }, { key: "Version", value: `${s.live} to ${d.version}`, mono: true }, { key: "Kind", value: d.kind }, { key: "Notes", value: d.notes.trim() }])}
      {part(1, "globe", [{ key: "Environment", value: d.env, tone: r.production(d) ? "warning" : undefined }, { key: "Regions", value: r.REGIONS.filter((x) => d.regions.includes(x.value)).map((x) => x.label.split(" (")[0]).join(", ") }, { key: "Strategy", value: r.strategyText(d) }])}
      {part(2, "calendar", [{ key: "Start", value: r.startText(d) }, ...(r.production(d) ? [{ key: "Approved by", value: d.approver }] : []), { key: "Alerts", value: d.pauseAlerts ? "Held while it restarts" : "On" }])}
      {r.production(d) ? (
        <Column gap={6}>
          <TextField id="confirm" label={`Write ${s.id} to confirm the release to production`} value={bind("/confirm")} />
          {trouble("confirm")}
        </Column>
      ) : null}
    </Column>
  );
}

// ── the run ──────────────────────────────────────────────────────────────────

function runView() {
  const d = draft();
  const list = r.tasks(d);
  return (
    <Column gap={16}>
      {mode === "done" ? (
        <Callout tone="success" icon="circle-check" title={`${d.service} ${d.version} is live on ${d.env}`} text={`${d.regions.length} ${d.regions.length === 1 ? "region" : "regions"} in ${seconds} s. The old version stays ready for one hour.`}>
          <Button id="again" label="Plan another release" icon="plus" onClick={fresh} />
        </Callout>
      ) : mode === "stopped" ? (
        <Callout tone="danger" icon="undo-2" title="You stopped the release" text={`${r.service(d).live} serves all traffic again. Your answers are still in the form.`}>
          <Button id="back-to-form" label="Back to the form" onClick={() => { mode = "form"; refresh(); }} />
        </Callout>
      ) : null}
      <Steps items={list.map((t, i) => ({
        id: t.id, title: t.title,
        state: i < at.task || mode === "done" ? "done" : i > at.task ? (mode === "stopped" ? "skipped" : "waiting") : mode === "stopped" ? "failed" : "active",
        detail: i === at.task && mode === "running" ? t.lines[Math.max(0, at.line - 1)]![1] : t.detail,
      }))} />
    </Column>
  );
}

function tick(): void {
  if (mode !== "running" || paused) return;
  const list = r.tasks(draft());
  const task = list[at.task]!;
  const [level, text] = task.lines[at.line]!;
  seconds += 7;
  log.set("/lines", [...log.model.lines, { time: `${String(Math.floor(seconds / 60)).padStart(2, "0")}:${String(seconds % 60).padStart(2, "0")}`, level, source: task.id, text }]);
  at = at.line + 1 < task.lines.length ? { ...at, line: at.line + 1 } : { task: at.task + 1, line: 0 };
  if (at.task === list.length) {
    mode = "done";
    ui.toast(`${draft().service} ${draft().version} is live`, "success");
  }
  refresh();
}

async function stop(): Promise<void> {
  const yes = await ui.confirm({ title: "Stop the release and go back?", text: `${r.service(draft()).live} takes all traffic again.`, ok: "Roll back", danger: true });
  if (!yes || mode !== "running") return;
  mode = "stopped";
  log.set("/lines", [...log.model.lines, { time: "", level: "error", source: "user", text: `rolled back to ${r.service(draft()).live}` }]);
  refresh();
}

function fresh(): void {
  mode = "form";
  step = furthest = 0;
  tried.clear();
  touched.clear();
  for (const [key, value] of Object.entries(r.EMPTY)) form.set(`/${key}`, value);
  state.delete("draft");
  frame(false);
  refresh();
}

// ── the panels ───────────────────────────────────────────────────────────────

form.render(() => {
  const d = draft();
  const here = r.STEPS[step]!;
  const wrong = Object.keys(r.stepProblems(d, step)).length;
  const last = step === r.STEPS.length - 1;
  if (mode !== "form") {
    return (
      <Column>
        <Toolbar>
          <Text variant="h3" text={`${d.service} ${d.version}`} />
          <Status text={mode === "running" ? "Running" : mode === "done" ? "Live" : "Rolled back"} tone={mode === "running" ? "info" : mode === "done" ? "success" : "danger"} busy={mode === "running"} />
          <Spacer />
          {mode === "running" ? <Button id="stop" label="Stop and roll back" variant="danger" onClick={stop} /> : null}
        </Toolbar>
        <Scroll>{runView()}</Scroll>
      </Column>
    );
  }
  return (
    <Column>
      <Toolbar>
        <Steps id="steps" axis="horizontal" weight={1} selected={here.id}
          items={r.STEPS.map((s, i) => ({ id: s.id, title: s.title, state: i === step ? "active" : i < furthest || i < step ? (Object.keys(r.stepProblems(d, i)).length ? "failed" : "done") : "waiting" }))}
          onSelect={(e) => { const i = r.STEPS.findIndex((s) => s.id === e.context.id); if (i <= furthest) go(i); }} />
      </Toolbar>
      <Scroll>
        <Column gap={16}>
          <Column gap={2}>
            <Text variant="h2" text={here.title} />
            <Text tone="muted" text={here.about} />
          </Column>
          {[what, where, when, summary][step]!()}
        </Column>
      </Scroll>
      <Divider />
      <Toolbar>
        <Text variant="caption" tone={wrong && tried.has(step) ? "danger" : "muted"} text={wrong && tried.has(step) ? `${wrong} ${wrong === 1 ? "answer needs" : "answers need"} a change` : `Step ${step + 1} of ${r.STEPS.length}`} />
        <Spacer />
        <Button id="back" label="Back" disabled={step === 0} disabledReason="This is the first step" onClick={() => go(step - 1)} />
        <Button id="next" label={last ? `Release to ${d.env}` : "Next"} variant="primary" icon={last ? "rocket" : undefined} onClick={next} />
      </Toolbar>
    </Column>
  );
});

side.render(() => {
  const d = draft();
  const s = r.service(d);
  const known = !r.problems(d).version;
  return (
    <Scroll flush>
      <Column gap={12}>
        <Row gap={8}>
          <Text variant="h3" text={s.id} />
          <Spacer />
          <Badge text={d.env} tone={r.production(d) ? "warning" : "info"} />
        </Row>
        <KeyValue items={[
          { key: "Live", value: s.live, mono: true }, { key: "New", value: known ? d.version : "Not chosen yet", mono: known, tone: known ? undefined : "muted" },
          { key: "Regions", value: `${d.regions.length} of ${r.REGIONS.length}` }, { key: "Start", value: r.startText(d) },
        ]} />
        {mode === "form" ? <Divider /> : null}
        {mode === "form" ? <Text variant="strong" text="What will run" /> : null}
        {mode === "form" ? <Steps items={r.tasks(d).map((t) => ({ id: t.id, title: t.title, detail: t.id === "check" ? undefined : t.detail, state: "waiting" }))} /> : null}
        <Text variant="caption" tone="muted" text={r.strategyText(d)} />
      </Column>
    </Scroll>
  );
});
log.render(() => <Log fill follow lines={bind("/lines")} />);

/** The output has no place before the first run, because it has nothing to say. */
function frame(output: boolean): void {
  layout.set({
    centre: { panels: [{ id: "form", title: "New release", icon: "rocket", surface: form, flush: true }] },
    right: { size: 330, panels: [{ id: "side", title: "This release", icon: "clipboard-list", surface: side }] },
    ...(output ? { bottom: { size: 190, panels: [{ id: "log", title: "Output", icon: "terminal", surface: log, flush: true }] } } : {}),
  });
}
frame(false);
commands.add({ id: "fresh", title: "Start over", icon: "rotate-ccw", pinned: true, run: fresh });
commands.add({ id: "pause", title: "Pause the run", icon: "pause", run: () => { paused = !paused; } });
commands.add({ id: "advance", title: "One step of the run", icon: "step-forward", run: () => { const was = paused; paused = false; tick(); paused = was; } });
refresh();
setInterval(tick, Number(space.settings.tickMs) || 450);
