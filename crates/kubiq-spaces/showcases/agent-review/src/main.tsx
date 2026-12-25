// Agent Review: the agents on the left, the change in the centre, the plan and the facts on the right.

import { ui, layout, commands, space, batch } from "kubiq";
import {
  AgentCard, Button, Callout, Card, Column, Diff, Divider, Empty, KeyValue, Meter, Row, Scroll, Segmented, Spacer, Status, Steps, Table,
  TaskCard, Text, TextField, Timeline, Toolbar,
} from "kubiq/a2ui";
import * as sim from "./sim";

const agents = sim.start();
let now = sim.START;
let turn = 0;
let paused = false;
let chosen = agents[0]!;
let file: string | null = null;
let writing = false;

const roster = ui.a2ui("roster", { filter: "all" });
const tasks = ui.a2ui("tasks");
const review = ui.a2ui("review", { words: "", file: null as string | null });
const plan = ui.a2ui("plan");
const story = ui.a2ui("story");
const spend = ui.a2ui("spend");
const money = (n: number) => `$${n.toFixed(2)}`;
const waits = (a: sim.Agent) => a.phase === "asking" || a.phase === "review" || a.phase === "stopped";

function refresh(): void {
  batch(() => {
    for (const s of [roster, tasks, review, plan, story, spend]) s.refresh();
    const files = sim.filesOf(chosen);
    if (!files.some((f) => f.path === file)) file = files[0]?.path ?? null;
    review.set("/file", file);
    const forYou = agents.filter(waits).length;
    layout.update("roster", { badge: forYou ? String(forYou) : "" });
    layout.update("review", { title: `${chosen.job.task.code} ${chosen.job.task.title}` });
    ui.status([
      { id: "you", icon: "hand", text: forYou ? `${forYou} wait for you` : "Nobody waits for you", tone: forYou ? "warning" : "success" },
      { id: "work", icon: "bot", text: `${agents.filter((a) => a.phase === "working").length} working`, tone: "muted" },
      { id: "cost", icon: "coins", text: `${money(agents.reduce((sum, a) => sum + a.cost, 0))} today`, tone: "muted" },
    ]);
  });
}

function choose(agent: sim.Agent): void {
  if (agent === chosen) return;
  chosen = agent;
  file = null;
  writing = false;
  review.set("/words", "");
  refresh();
}

/** After an answer, go on to the next agent that waits. */
function next(): void {
  const list = agents.filter(waits);
  if (list.length) choose(list[(list.indexOf(chosen) + 1) % list.length]!);
}

function approve(): void {
  if (chosen.phase !== "review") return;
  sim.approve(chosen, now);
  ui.toast(`${chosen.job.branch} is merged`, "success");
  refresh();
}

function sendChanges(): void {
  const words = String(review.model.words).trim();
  if (!words) return ui.toast("Write what must change", "warning");
  sim.askForChanges(chosen, words, now);
  writing = false;
  review.set("/words", "");
  ui.toast(`${chosen.job.name} works on your changes`, "info");
  refresh();
}

function answer(yes: boolean): void {
  sim.answer(chosen, yes, now);
  refresh();
}

// ── left ─────────────────────────────────────────────────────────────────────

const FILTERS: Record<string, (a: sim.Agent) => boolean> = { all: () => true, you: waits, working: (a) => a.phase === "working" };

roster.render(() => {
  const list = agents.filter(FILTERS[roster.model.filter] ?? FILTERS.all!);
  return (
    <Column gap={8}>
      <Segmented id="filter" value={{ path: "/filter" }} onChange={() => roster.refresh()}
        options={[{ label: "All", value: "all" }, { label: "For you", value: "you" }, { label: "Working", value: "working" }]} />
      {list.length ? (
        <Scroll flush>
          <Column gap={6}>
            {list.map((a) => (
              <AgentCard key={a.job.id} id={`agent-${a.job.id}`} name={a.job.name} title={a.job.task.title} harness={a.job.harness} model={a.job.model}
                branch={a.job.branch} activity={sim.activity(a)} contextPercent={a.context} note={money(a.cost)} selected={a === chosen} onClick={() => choose(a)} />
            ))}
          </Column>
        </Scroll>
      ) : <Empty fill icon="coffee" title="Nobody here" text={roster.model.filter === "you" ? "No agent waits for you." : "No agent works now."} />}
    </Column>
  );
});

tasks.render(() => (
  <Scroll flush>
    <Column gap={6}>
      {agents.map((a) => (
        <TaskCard key={a.job.task.code} id={`task-${a.job.task.code}`} code={a.job.task.code} title={a.job.task.title} status={sim.PHASE[a.phase].status}
          priority={a.job.task.priority} labels={a.job.task.labels} assignee={a.job.name} progress={sim.progress(a)} selected={a === chosen} onClick={() => choose(a)} />
      ))}
    </Column>
  </Scroll>
));

// ── centre ───────────────────────────────────────────────────────────────────

function banner() {
  const { job, ask, phase } = chosen;
  if (ask) {
    return (
      <Callout tone="warning" icon="hand" title={ask.title} text={ask.text}>
        <Row gap={8}>
          <Button id="allow" label={ask.allow} variant="primary" icon="check" onClick={() => answer(true)} />
          <Button id="deny" label={ask.deny} onClick={() => answer(false)} />
        </Row>
      </Callout>
    );
  }
  if (phase === "stopped") {
    return (
      <Callout tone="danger" icon="octagon-x" title={`${job.name} stopped`} text="You denied a step that the plan needs. Start it again to get the question again.">
        <Button id="again" label="Start again" icon="play" onClick={() => { sim.resume(chosen, now); refresh(); }} />
      </Callout>
    );
  }
  if (phase === "approved") return <Callout tone="success" icon="git-merge" title="Merged" text={`${job.branch} is in main. ${job.name} ended.`} />;
  if (phase === "review") return <Callout tone="accent" icon="git-pull-request" title="What changed" text={job.summary} />;
  return null;
}

review.render(() => {
  const { job, phase } = chosen;
  const files = sim.filesOf(chosen);
  const shown = files.find((f) => f.path === file) ?? files[0];
  const total = files.map((f) => sim.counts(f.diff)).reduce((a, b) => ({ plus: a.plus + b.plus, minus: a.minus + b.minus }), { plus: 0, minus: 0 });
  const state = sim.PHASE[phase];
  const ready = phase === "review";
  const why = phase === "approved" ? "It is merged" : phase === "working" ? `${job.name} still works` : `${job.name} has a question first`;
  return (
    <Column gap={0}>
      <Toolbar>
        <Text variant="mono" text={job.branch} />
        <Status text={state.text} tone={state.tone} busy={phase === "working"} />
        <Spacer />
        <Button id="ask-changes" label="Ask for changes" disabled={!ready} disabledReason={why} onClick={() => { writing = !writing; refresh(); }} />
        <Button id="approve" label="Approve" variant="primary" icon="check" disabled={!ready} disabledReason={why} onClick={approve} />
      </Toolbar>
      <Card weight={1}>
        <Column gap={10}>
          {banner()}
          {writing && ready ? (
            <Column gap={8}>
              <TextField id="words" label={`What must ${job.name} change?`} variant="longText" rows={3} value={{ path: "/words" }} placeholder="Name the file and what you expect." />
              <Row gap={8}>
                <Spacer />
                <Button label="Cancel" variant="borderless" onClick={() => { writing = false; refresh(); }} />
                <Button id="send" label="Send to the agent" variant="primary" icon="send" onClick={sendChanges} />
              </Row>
            </Column>
          ) : null}
          {shown ? (
            <Column gap={8} weight={1}>
              <Row gap={8}>
                <Text variant="strong" text={files.length === 1 ? "1 file" : `${files.length} files`} />
                <Text tone="success" variant="mono" text={`+${total.plus}`} />
                <Text tone="danger" variant="mono" text={`-${total.minus}`} />
                <Spacer />
                <Text variant="caption" tone="muted" text={ready || phase === "approved" ? job.checks : "The checks run at the end"} />
              </Row>
              <Table id="files" rowKey="path" height={30 + files.length * 30} selected={{ path: "/file" }}
                rows={files.map((f) => {
                  const c = sim.counts(f.diff);
                  return {
                    path: f.path, plus: { text: `+${c.plus}`, sort: c.plus, tone: "success" }, minus: { text: c.minus ? `-${c.minus}` : "0", sort: c.minus, tone: c.minus ? "danger" : "muted" },
                    seen: chosen.viewed.includes(f.path) ? { text: "Viewed", tone: "success" } : { text: "New", tone: "muted" },
                  };
                })}
                columns={[
                  { key: "path", title: "File", kind: "mono", cut: "middle", minWidth: 140 },
                  { key: "plus", title: "Added", kind: "mono", width: 62, align: "end" },
                  { key: "minus", title: "Removed", kind: "mono", width: 74, align: "end" },
                  { key: "seen", title: "Review", kind: "status", width: 84 },
                ]}
                actions={[{ icon: "check", label: "Mark as viewed", name: "viewed" }]}
                onRow={(e) => { file = e.context.key; refresh(); }}
                onAction={(e) => {
                  const path = e.context.key;
                  chosen.viewed = chosen.viewed.includes(path) ? chosen.viewed.filter((p) => p !== path) : [...chosen.viewed, path];
                  refresh();
                }} />
              <Diff id="diff" fill text={shown.diff} />
            </Column>
          ) : <Empty fill icon="file-diff" title="No change yet" text={phase === "working" ? `${job.name} reads the code. The first file shows here when it is written.` : `${job.name} has not written a file. Answer above, and the work goes on.`} />}
        </Column>
      </Card>
    </Column>
  );
});

// ── right ────────────────────────────────────────────────────────────────────

plan.render(() => {
  return <Scroll flush><Steps items={sim.plan(chosen)} /></Scroll>;
});

story.render(() => <Timeline fill follow items={chosen.entries.map((e) => ({ ...e }))} />);

spend.render(() => {
  const { tokens, job, cost, context } = chosen;
  const all = agents.reduce((sum, a) => sum + a.cost, 0);
  return (
    <Scroll flush>
      <Column gap={14}>
        <Meter label="Tokens" unit="k" legend items={[
          { label: "Cached", value: tokens.cached, tone: "chart-1" }, { label: "Input", value: tokens.input, tone: "chart-2" }, { label: "Output", value: tokens.output, tone: "chart-3" },
        ]} />
        <Meter label="Cost of this task" unit="USD" legend max={job.budget} items={[{ label: job.name, value: cost, tone: cost > job.budget * 0.8 ? "warning" : "success" }]} />
        <Divider />
        <Meter label="Cost of all agents" unit="USD" legend items={agents.map((a, i) => ({ label: a.job.name, value: a.cost, tone: (["chart-1", "chart-2", "chart-3", "chart-4", "muted"] as const)[i] }))} />
        <KeyValue items={[
          { key: "Model", value: job.model }, { key: "Context", value: `${context} % full`, tone: context > 80 ? "warning" : undefined },
          { key: "Budget", value: `${money(cost)} of ${money(job.budget)}` }, { key: "All agents", value: money(all) },
        ]} />
      </Column>
    </Scroll>
  );
});

layout.set({
  left: {
    size: 296, direction: "column", groups: [
      { share: 1.7, panels: [{ id: "roster", title: "Agents", icon: "bot", surface: roster }] },
      { panels: [{ id: "tasks", title: "Tasks", icon: "list-todo", surface: tasks }] },
    ],
  },
  centre: { panels: [{ id: "review", title: "Review", icon: "git-pull-request", surface: review, flush: true }] },
  right: {
    size: 296, direction: "column", groups: [
      { panels: [{ id: "plan", title: "Plan", icon: "list-checks", surface: plan }, { id: "spend", title: "Spend", icon: "coins", surface: spend }] },
      { panels: [{ id: "story", title: "Timeline", icon: "clock", surface: story }] },
    ],
  },
});

function pauseCommand(): void {
  commands.add({ id: "pause", title: paused ? "Resume agents" : "Pause agents", icon: paused ? "play" : "pause", pinned: true, run: () => { paused = !paused; pauseCommand(); } });
}
function step(): void {
  now += 45;
  sim.tick(agents, turn++, now);
  refresh();
}
pauseCommand();
commands.add({ id: "next", title: "Next that waits", icon: "arrow-right", key: "alt+n", pinned: true, run: next });
commands.add({ id: "approve", title: "Approve the work", icon: "check", run: approve });
commands.add({ id: "step", title: "Move the agents one step", icon: "step-forward", run: step });

refresh();
setTimeout(() => setInterval(() => { if (!paused) step(); }, Number(space.settings.tickMs) || 1600), 4000);
