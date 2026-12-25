import { bind } from "kubiq";
import {
  Button, CheckBox, ChoicePicker, Column, DateTimeInput, IconButton, Row, Segmented, Select, Slider, Text, TextField,
} from "kubiq/a2ui";
import type { MakeGroup } from "../example";

export const inputsGroup: MakeGroup = ({ log, get, set }) => ({
  id: "inputs",
  title: "Inputs",
  icon: "text-cursor-input",
  about: "Each control writes to the model on the right.",
  model: {
    name: "payments-api", replicas: "3", token: "s3cret-value", notes: "Drain the queue first.\nThen restart.",
    telemetry: true, beta: false, load: 40, size: ["m"], regions: ["eu", "us"],
    date: "2027-01-14", when: "2027-01-14T09:30", env: "staging", view: "list", pinned: false,
  },
  examples: [
    {
      id: "button", title: "Button", uses: ["Button"], span: 7, note: "One primary button in a view.",
      render: () => (
        <Column gap={8}>
          <Row wrap gap={8}>
            <Button label="Deploy" variant="primary" icon="rocket" onClick={log("primary")} />
            <Button label="Restart" icon="rotate-cw" onClick={log("default")} />
            <Button label="Cancel" variant="borderless" onClick={log("borderless")} />
            <Button label="Delete" variant="danger" icon="trash-2" onClick={log("danger")} />
          </Row>
          <Row wrap gap={8}>
            <Button label="Deploy" variant="primary" disabled disabledReason="Choose a version first" />
            <Button label="Restart" disabled disabledReason="Nothing runs" />
          </Row>
        </Column>
      ),
    },
    {
      id: "icon-button", title: "IconButton", uses: ["IconButton"], span: 5, note: "The label is the tooltip. `active` is a switch.",
      render: () => (
        <Row gap={6}>
          <IconButton icon="copy" label="Copy" onClick={log("copy")} />
          <IconButton icon="pin" label="Pin" active={bind("/pinned")} onClick={() => set("/pinned", !get("/pinned"))} />
          <IconButton icon="star" label="Favourite" active tone="warning" onClick={log("star")} />
          <IconButton icon="trash-2" label="Delete" tone="danger" onClick={log("delete")} />
          <IconButton icon="lock" label="Locked" disabled disabledReason="You cannot change this" />
        </Row>
      ),
    },
    {
      id: "text-field", title: "TextField", uses: ["TextField"], span: 6, note: "Short, number and hidden text.",
      render: () => (
        <Column gap={10}>
          <TextField id="name" label="Service" value={bind("/name")} placeholder="payments-api" />
          <TextField label="Replicas" variant="number" value={bind("/replicas")} />
          <TextField label="Token" variant="obscured" value={bind("/token")} />
        </Column>
      ),
    },
    {
      id: "long-text", title: "TextField: longText", uses: ["TextField"], span: 6, note: "Several lines. `rows` is the least height.",
      render: () => (
        <TextField label="Notes for the operator" variant="longText" rows={6} value={bind("/notes")} />
      ),
    },
    {
      id: "checkbox", title: "CheckBox", uses: ["CheckBox"], span: 6, note: "A fact that is true or not.",
      render: () => (
        <Column gap={8}>
          <CheckBox id="telemetry" label="Send telemetry" value={bind("/telemetry")} onChange={log("CheckBox")} />
          <CheckBox label="Offer beta versions" value={bind("/beta")} />
        </Column>
      ),
    },
    {
      id: "slider", title: "Slider", uses: ["Slider"], span: 6, note: "Steps of 5. The script reads the value and draws the sentence.",
      render: () => (
        <Column gap={8}>
          <Slider id="load" label="Share of traffic" value={bind("/load")} min={0} max={100} step={5} onChange={log("Slider")} />
          <Text variant="caption" text={`${get("/load")} % goes to the new version`} />
        </Column>
      ),
    },
    {
      id: "choice", title: "ChoicePicker", uses: ["ChoicePicker"], span: 6, note: "One of a few, or several.",
      render: () => (
        <Row gap={24} align="start">
          <ChoicePicker weight={1} label="Size" variant="mutuallyExclusive" value={bind("/size")}
            options={[{ label: "Small", value: "s" }, { label: "Medium", value: "m" }, { label: "Large", value: "l" }]} />
          <ChoicePicker weight={1} label="Regions" variant="multipleSelection" value={bind("/regions")}
            options={[{ label: "Europe", value: "eu" }, { label: "United States", value: "us" }, { label: "Asia", value: "ap" }]} />
        </Row>
      ),
    },
    {
      id: "date", title: "DateTimeInput", uses: ["DateTimeInput"], span: 6, note: "A date, or a date with a time.",
      render: () => (
        <Column gap={10}>
          <DateTimeInput label="Release day" enableDate value={bind("/date")} />
          <DateTimeInput label="Start" enableDate enableTime value={bind("/when")} />
        </Column>
      ),
    },
    {
      id: "select", title: "Select", uses: ["Select"], span: 6, note: "One of many. The menu opens over the panel.",
      render: () => (
        <Select id="env" label="Environment" value={bind("/env")} onChange={log("Select")}
          options={["development", "staging", "production", "disaster-recovery"].map((v) => ({ label: v, value: v }))} />
      ),
    },
    {
      id: "segmented", title: "Segmented", uses: ["Segmented"], span: 6, note: "One of two to four. All of them stay in sight.",
      render: () => (
        <Segmented id="view" value={bind("/view")} onChange={log("Segmented")}
          options={[{ label: "List", value: "list" }, { label: "Board", value: "board" }, { label: "Calendar", value: "calendar" }]} />
      ),
    },
  ],
});
