// The JSON tab: the diagram as text on the left, and a field to bring a text in on the right.

import { ui, bind, fs } from "kubiq";
import { Split, Panel, Column, Row, Code, TextField, Button, Status } from "kubiq/a2ui";
import { serialise } from "../model";
import { doc, importText } from "../app";

const FILE = "diagram.json";
const SAMPLE = `{
  "name": "Sign-up",
  "direction": "LR",
  "shapes": [
    { "id": "form", "form": "rect", "label": "Sign-up form" },
    { "id": "valid", "form": "diamond", "label": "Valid?", "tone": "accent" },
    { "id": "users", "form": "cylinder", "label": "Users", "tone": "chart-3" },
    { "id": "mail", "form": "hexagon", "label": "Welcome mail" }
  ],
  "links": [
    { "from": "form", "to": "valid" },
    { "from": "valid", "to": "form", "label": "no", "dash": "dashed" },
    { "from": "valid", "to": "users", "label": "yes" },
    { "from": "users", "to": "mail" }
  ]
}`;

export const code = ui.a2ui("code", { text: "", draft: SAMPLE, note: "", tone: "muted", lines: "" });

code.render(() => (
  <Split axis="horizontal" ratio={0.56}>
    <Panel title="Export" subtitle={bind("/lines")} icon="braces" flush fill
      actions={[<Button key="save" icon="save" label="Save to file" onClick={() => { void save(); }} />]}>
      <Code text={bind("/text")} language="json" fill />
    </Panel>
    <Panel title="Import" subtitle="A shape without a place gets the auto-layout" icon="file-input" fill>
      <Column gap={10}>
        <Row gap={6} align="center" wrap>
          <Button icon="play" label="Apply to the board" variant="primary" onClick={() => apply()} />
          <Button icon="flask-conical" label="Sample" onClick={() => code.set("/draft", SAMPLE)} />
          <Button icon="pencil" label="Edit current" onClick={() => code.set("/draft", serialise(doc()))} />
          <Button icon="file-up" label="Load the file" onClick={() => { void load(); }} />
        </Row>
        <Status text={bind("/note")} tone={bind("/tone")} />
        <TextField label="Paste a diagram as JSON" value={bind("/draft")} variant="longText" rows={20} />
      </Column>
    </Panel>
  </Split>
));

function say(note: string, tone: string): void {
  code.set("/note", note);
  code.set("/tone", tone);
}

function apply(): void {
  const draft = String(code.model.draft).trim();
  if (!draft) return say("The field is empty. Paste a diagram, or take the sample.", "warning");
  const error = importText(draft);
  if (error) return say(error, "danger");
  say(`Read "${doc().name}": ${doc().shapes.length} shapes and ${doc().links.length} lines. Undo brings the old diagram back.`, "success");
}

async function save(): Promise<void> {
  await fs.write(FILE, serialise(doc()));
  say(`Wrote $data/${FILE}.`, "success");
  ui.toast(`Saved to $data/${FILE}`, "success");
}

async function load(): Promise<void> {
  if (!await fs.exists(FILE)) return say(`There is no $data/${FILE} yet. "Save to file" writes it.`, "warning");
  code.set("/draft", await fs.read(FILE));
  say(`Read $data/${FILE} into the field. "Apply to the board" opens it.`, "muted");
}

export function drawCode(): void {
  const text = serialise(doc());
  if (code.model.text !== text) {
    code.set("/text", text);
    code.set("/lines", `${text.split("\n").length} lines, ${text.length} characters`);
  }
}

say("The field holds a sample.", "muted");
