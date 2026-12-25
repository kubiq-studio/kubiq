import { bind } from "kubiq";
import { AgentCard, Button, Callout, Column, Diff, Meter, Row, Segmented, Slider, Steps, TaskCard, Timeline } from "kubiq/a2ui";
import type { MakeGroup } from "../example";

const DIFF = `diff --git a/crates/host/src/reaper.rs b/crates/host/src/reaper.rs
index 3b1f0c2..9ad27e1 100644
--- a/crates/host/src/reaper.rs
+++ b/crates/host/src/reaper.rs
@@ -18,9 +18,12 @@ impl Reaper {
     pub fn reap(&mut self, pane: PaneId) {
-        if let Some(child) = self.children.get(&pane) {
-            child.wait();
-        }
+        let Some(mut child) = self.children.remove(&pane) else {
+            return;
+        };
+        // The wait must not hold the lock of the table.
+        self.pool.spawn(move || child.wait());
     }
 
     pub fn len(&self) -> usize {`;
const ACTIVITIES = ["thinking", "writing", "tools", "needs-you", "ended", "failed"];

export const kubiqGroup: MakeGroup = ({ log, get }) => ({
  id: "kubiq",
  title: "Kubiq",
  icon: "bot",
  about: "Agents, tasks and work, drawn as Kubiq draws them. New in API 0.3.",
  model: { activity: "writing", context: 46, step: "tests", agent: "ada" },
  examples: [
    {
      id: "agent-card", title: "AgentCard", uses: ["AgentCard"], span: 6, note: "Change the activity and the context.",
      render: () => (
        <Column gap={10}>
          <Segmented id="activity" value={bind("/activity")} options={ACTIVITIES.map((v) => ({ label: v, value: v }))} />
          <Slider id="context" label="contextPercent" value={bind("/context")} min={0} max={100} step={1} />
          <AgentCard name="Ada" title="Make the reaper wait outside the lock" harness="claude-code" model="opus" branch="fix/reaper-lock"
            activity={bind("/activity")} contextPercent={bind("/context")} note="$1.84" selected onClick={log("AgentCard")} />
        </Column>
      ),
    },
    {
      id: "agent-harness", title: "AgentCard: harnesses", uses: ["AgentCard"], span: 6, note: "The mark comes from `harness`.",
      render: () => (
        <Column gap={6}>
          <AgentCard name="Bo" title="Port the picker" harness="codex" model="gpt" activity="tools" contextPercent={22} />
          <AgentCard name="Cy" title="Translate the guide" harness="gemini" activity="needs-you" contextPercent={71} />
          <AgentCard name="Di" title="Bench the index" harness="opencode" activity="ended" contextPercent={90} />
          <AgentCard name="Ed" harness="copilot" activity="failed" />
        </Column>
      ),
    },
    {
      id: "task-card", title: "TaskCard", uses: ["TaskCard"], span: 6, note: "A card of the board, with its state.",
      render: () => (
        <Column gap={6}>
          <TaskCard code="T-42" title="Make the reaper wait outside the lock" status="in-progress" priority="high" labels={["host", "bug"]} assignee="Ada" progress={0.6} selected onClick={log("TaskCard")} />
          <TaskCard code="T-43" title="Show the branch in the tab" status="in-review" priority="normal" labels={["ui"]} assignee="Bo" />
          <TaskCard code="T-44" title="Drop the old picker" status="blocked" priority="low" />
        </Column>
      ),
    },
    {
      id: "steps", title: "Steps", uses: ["Steps"], span: 6, note: "A plan with its progress. A press chooses a step.",
      render: () => (
        <Steps selected={bind("/step")} onSelect={log("Steps")} items={[
          { id: "read", title: "Read the reaper", state: "done", time: "0:42" },
          { id: "change", title: "Move the wait to the pool", state: "done", detail: "reaper.rs", time: "3:10" },
          { id: "tests", title: "Run the tests", state: "active", detail: "81 of 214" },
          { id: "bench", title: "Measure the lock", state: "skipped" },
          { id: "docs", title: "Update the document", state: "waiting" },
        ]} />
      ),
    },
    {
      id: "steps-row", title: "Steps: horizontal", uses: ["Steps"], span: 12, note: "The same plan across, for the top of a form.",
      render: () => (
        <Steps axis="horizontal" items={[
          { id: "a", title: "Build", state: "done" }, { id: "b", title: "Sign", state: "done" },
          { id: "c", title: "Upload", state: "failed" }, { id: "d", title: "Announce", state: "waiting" },
        ]} />
      ),
    },
    {
      id: "timeline", title: "Timeline", uses: ["Timeline"], span: 5, note: "What happened, in order.",
      render: () => (
        <Timeline height={230} onSelect={log("Timeline")} items={[
          { id: "1", time: "09:41", title: "Started", text: "On fix/reaper-lock", icon: "play", tone: "info" },
          { id: "2", time: "09:42", title: "Read 4 files", icon: "file-search" },
          { id: "3", time: "09:45", title: "cargo test -p kubiq-host", mono: true, icon: "terminal", text: "214 passed" },
          { id: "4", time: "09:47", title: "Asked for a review", icon: "git-pull-request", tone: "success" },
        ]} />
      ),
    },
    {
      id: "diff", title: "Diff", uses: ["Diff"], span: 7, note: "The text of `git diff`.",
      render: () => (
        <Diff height={230} text={DIFF} />
      ),
    },
    {
      id: "meter", title: "Meter", uses: ["Meter"], span: 6, note: "One bar out of parts. `max` leaves room for the rest.",
      render: () => (
        <Meter label="Context" unit="k tokens" max={200} legend items={[
          { label: "Cached", value: 64, tone: "chart-1" }, { label: "Input", value: 21, tone: "chart-2" }, { label: "Output", value: 9, tone: "chart-3" },
        ]} />
      ),
    },
    {
      id: "question", title: "Callout with an answer", uses: ["Callout"], span: 6, note: "How an agent asks the user.",
      render: () => (
        <Callout tone="warning" icon="hand" title={`${get("/agent") === "ada" ? "Ada" : "An agent"} needs you`} text="May I run cargo update? It changes Cargo.lock.">
          <Row gap={8}>
            <Button label="Allow once" variant="primary" onClick={log("Allow")} />
            <Button label="Deny" onClick={log("Deny")} />
          </Row>
        </Callout>
      ),
    },
  ],
});
