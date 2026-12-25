import { bind, ui } from "kubiq";
import { Button, Callout, Column, Empty, Progress, Row, Segmented, Status, Text } from "kubiq/a2ui";
import type { MakeGroup } from "../example";

type Kind = "info" | "success" | "warning" | "danger";
const WORDS: Record<Kind, string> = {
  info: "A new version is ready", success: "Deployed to staging", warning: "The disk is 81 % full", danger: "The build failed",
};

export const feedbackGroup: MakeGroup = ({ log, get, set }) => ({
  id: "feedback",
  title: "Feedback",
  icon: "message-square-warning",
  about: "What the space says back: a state, a question, a place with nothing in it.",
  model: { tone: "warning", answer: "No answer yet", work: 0.35 },
  examples: [
    {
      id: "callout", title: "Callout", uses: ["Callout"], span: 12, note: "A message that needs attention. Choose its tone.",
      render: () => (
        <Column gap={10}>
          <Segmented id="tone" value={bind("/tone")} options={["info", "success", "warning", "danger"].map((v) => ({ label: v, value: v }))} />
          <Callout tone={bind("/tone")} title={WORDS[get("/tone") as Kind]} text="The message says what happened, what it means and what to do next." icon="bell">
            <Row gap={8}>
              <Button label="Show details" onClick={log("Callout action")} />
              <Button label="Dismiss" variant="borderless" onClick={log("Dismiss")} />
            </Row>
          </Callout>
        </Column>
      ),
    },
    {
      id: "toast", title: "ui.toast", uses: [], span: 6, note: "A short message over the window. The same `id` replaces it.",
      render: () => (
        <Row wrap gap={8}>
          {(["info", "success", "warning", "danger"] as Kind[]).map((tone) => (
            <Button key={tone} id={`toast-${tone}`} label={tone} onClick={() => ui.toast(WORDS[tone], { tone, id: "gallery" })} />
          ))}
        </Row>
      ),
    },
    {
      id: "dialogs", title: "ui.confirm and ui.prompt", uses: [], span: 6, note: "Questions of the window. The answer comes to the script.",
      render: () => (
        <Column gap={8}>
          <Row wrap gap={8}>
            <Button id="confirm" label="Delete a branch" variant="danger" onClick={async () => {
              const yes = await ui.confirm({ title: "Delete feature/old-reaper?", text: "It has 2 commits that no other branch has.", ok: "Delete branch", danger: true });
              set("/answer", yes ? "You said: delete" : "You said: keep");
            }} />
            <Button id="prompt" label="Rename a branch" onClick={async () => {
              const name = await ui.prompt({ title: "New name", value: "feature/reaper" });
              set("/answer", name === null ? "You closed the question" : `The name is ${name}`);
            }} />
          </Row>
          <Text variant="caption" text={bind("/answer")} />
        </Column>
      ),
    },
    {
      id: "empty", title: "Empty", uses: ["Empty"], span: 6, note: "Why there is nothing, and what to do.",
      render: () => (
        <Empty icon="inbox" title="No open reviews" text="Your agents finished all their work. Start one to see it here."
          child={<Button label="Start an agent" variant="primary" icon="plus" onClick={log("Empty action")} />} />
      ),
    },
    {
      id: "work", title: "Work that runs", uses: ["Status", "Progress"], span: 6, note: "Say what runs, how far it is and how to stop it.",
      render: () => (
        <Column gap={12}>
          <Status text="Uploading 14 of 40 files" tone="info" busy />
          <Progress value={bind("/work")} />
          <Row gap={8}>
            <Button label="Add 10 %" icon="plus" onClick={() => set("/work", Math.min(1, get("/work") + 0.1))} />
            <Button label="Stop" variant="borderless" onClick={() => set("/work", 0)} />
          </Row>
        </Column>
      ),
    },
  ],
});
