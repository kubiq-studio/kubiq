import { bind, ui } from "kubiq";
import {
  Badge, Button, Card, Cell, Column, Divider, Grid, Icon, IconButton, Image, List, Modal, Panel, Row, Scroll,
  Segmented, Slider, Spacer, Split, Status, Surface, Tabs, Text, Toolbar,
} from "kubiq/a2ui";
import type { MakeGroup } from "../example";

const TONES = ["default", "accent", "success", "warning", "danger", "info", "muted"] as const;
const SERIES = ["chart-1", "chart-2", "chart-3", "chart-4"] as const;
const ICONS = ["box", "server", "database", "globe", "git-branch", "terminal", "bot", "folder", "file-text", "settings"];

const board = ui.canvas("gallery-board", { fit: true, readonly: true, locked: true });
board.node({ id: "web", x: 0, y: 0, w: 130, h: 56, title: "web", icon: "globe", status: "success" });
board.node({ id: "api", x: 200, y: 0, w: 130, h: 56, title: "api", icon: "server", status: "success" });
board.node({ id: "db", x: 400, y: 0, w: 130, h: 56, title: "postgres", icon: "database", status: "warning" });
board.edge({ id: "web-api", from: "web", to: "api" });
board.edge({ id: "api-db", from: "api", to: "db", tone: "warning" });

export const layoutGroup: MakeGroup = ({ log, get }) => ({
  id: "layout",
  title: "Text and layout",
  icon: "layout-template",
  about: "Words, boxes and the frames that hold them.",
  model: { justify: "start", gap: 8, ratio: 0.35 },
  examples: [
    {
      id: "text", title: "Text: variants", uses: ["Text"], span: 6, note: "Seven sizes and faces.",
      render: () => (
        <Column gap={4}>
          <Text variant="h1" text="h1 Release 2.4 is ready" />
          <Text variant="h2" text="h2 Release 2.4 is ready" />
          <Text variant="h3" text="h3 Release 2.4 is ready" />
          <Text variant="strong" text="strong Release 2.4 is ready" />
          <Text text="body Release 2.4 is ready" />
          <Text variant="caption" text="caption Release 2.4 is ready" />
          <Text variant="mono" text="mono git tag v2.4.0" />
        </Column>
      ),
    },
    {
      id: "tones", title: "Text: tones", uses: ["Text"], span: 6, note: "A tone says what a thing means. The last four are for series.",
      render: () => (
        <Row gap={24} align="start">
          <Column gap={4}>
            {TONES.map((tone) => <Text key={tone} tone={tone} text={tone} />)}
          </Column>
          <Column gap={4}>
            {SERIES.map((tone) => <Text key={tone} tone={tone} text={tone} />)}
          </Column>
        </Row>
      ),
    },
    {
      id: "row", title: "Row", uses: ["Row"], span: 7, note: "`justify` and `gap` place the children. Change both.",
      render: () => (
        <Column gap={12}>
          <Segmented id="justify" value={bind("/justify")}
            options={["start", "center", "end", "spaceBetween"].map((v) => ({ label: v, value: v }))} />
          <Slider id="gap" label="gap" value={bind("/gap")} min={0} max={32} step={4} />
          <Row justify={get("/justify")} gap={get("/gap")}>
            <Badge text="one" tone="accent" />
            <Badge text="two" tone="info" />
            <Badge text="three" tone="success" />
          </Row>
        </Column>
      ),
    },
    {
      id: "wrap", title: "Row: wrap", uses: ["Row"], span: 5, note: "What does not fit goes to the next line.",
      render: () => (
        <Row wrap gap={6}>
          {["rust", "typescript", "good first issue", "performance", "regression", "macos", "windows", "docs", "needs design", "blocked"]
            .map((label) => <Badge key={label} text={label} />)}
        </Row>
      ),
    },
    {
      id: "column", title: "Column and weight", uses: ["Column", "Spacer"], span: 6, note: "`weight` takes the free room of a row. A `Spacer` is only room.",
      render: () => (
        <Column gap={8}>
          <Row gap={8}>
            <Card weight={1}><Text text="weight 1" /></Card>
            <Card weight={2}><Text text="weight 2" /></Card>
          </Row>
          <Row gap={8}>
            <Text text="Start" />
            <Spacer />
            <Text text="End, after a Spacer" tone="muted" />
          </Row>
        </Column>
      ),
    },
    {
      id: "card", title: "Card and Divider", uses: ["Card", "Divider"], span: 6, note: "A frame for one thing. A rule between two.",
      render: () => (
        <Card>
          <Column gap={8}>
            <Row gap={8}>
              <Icon name="package" tone="accent" />
              <Text variant="strong" text="kubiq-host 0.9.4" />
              <Spacer />
              <Status text="Published" tone="success" />
            </Row>
            <Divider />
            <Text variant="caption" text="14 commits, 3 authors, 2 days ago" />
          </Column>
        </Card>
      ),
    },
    {
      id: "grid", title: "Grid and Cell", uses: ["Grid", "Cell"], span: 12, note: "12 columns. In a narrow panel the cells go under each other.",
      render: () => (
        <Grid gap={8}>
          <Cell span={12}><Card><Text text="span 12" /></Card></Cell>
          <Cell span={4}><Card><Text text="span 4" /></Card></Cell>
          <Cell span={8}><Card><Text text="span 8" /></Card></Cell>
        </Grid>
      ),
    },
    {
      id: "split", title: "Split", uses: ["Split"], span: 12, note: "Two parts of one height. The slider writes `ratio`.",
      render: () => (
        <Column gap={8}>
          <Slider id="ratio" label="ratio" value={bind("/ratio")} min={0.2} max={0.8} step={0.05} />
          <Split axis="horizontal" ratio={bind("/ratio")}>
            <Card><Text text="First" /></Card>
            <Card><Text text="Second" /></Card>
          </Split>
        </Column>
      ),
    },
    {
      id: "scroll", title: "Scroll", uses: ["Scroll"], span: 6, note: "Content that is higher than its place.",
      render: () => (
        <Scroll height={120}>
          <Column gap={6}>
            {Array.from({ length: 14 }, (_, i) => <Text key={i} text={`Line ${i + 1} of 14`} tone={i % 2 ? "muted" : "default"} />)}
          </Column>
        </Scroll>
      ),
    },
    {
      id: "list", title: "List", uses: ["List"], span: 6, note: "Children of one kind, down or across.",
      render: () => (
        <List>
          {[["Fix the reaper", "done"], ["Split the coordinator", "review"], ["Write the guide", "open"]].map(([title, state]) => (
            <Row key={title} gap={8}>
              <Icon name="circle-dot" tone={state === "done" ? "success" : state === "review" ? "info" : "muted"} />
              <Text text={title!} />
              <Spacer />
              <Text variant="caption" text={state!} />
            </Row>
          ))}
        </List>
      ),
    },
    {
      id: "tabs", title: "Tabs", uses: ["Tabs"], span: 6, note: "One view at a time, inside a panel.",
      render: () => (
        <Tabs tabs={[
          { title: "Overview", child: <Text text="The first tab holds a sentence." /> },
          { title: "Checks", child: <Row gap={12}><Status text="Build" tone="success" /><Status text="Lint" tone="success" /><Status text="Tests" tone="info" busy /></Row> },
          { title: "Notes", child: <Text tone="muted" text="Nobody wrote a note." /> },
        ]} />
      ),
    },
    {
      id: "modal", title: "Modal", uses: ["Modal"], span: 6, note: "A press on the trigger shows the content below it.",
      render: () => (
        <Modal
          trigger={<Button id="open-modal" label="Open the modal" icon="square-arrow-out-up-right" onClick={log("Modal trigger")} />}
          content={(
            <Column gap={8}>
              <Text variant="h3" text="Rotate the signing key" />
              <Text text="Two builds use the old key. They keep it until they end." />
            </Column>
          )} />
      ),
    },
    {
      id: "toolbar", title: "Toolbar", uses: ["Toolbar"], span: 6, note: "A row with a rule under it, for the top of a panel.",
      render: () => (
        <Toolbar>
          <Text variant="strong" text="12 files" />
          <Spacer />
          <IconButton icon="list-filter" label="Filter" onClick={log("Filter")} />
          <IconButton icon="arrow-up-down" label="Sort" onClick={log("Sort")} />
          <Button label="Commit" variant="primary" onClick={log("Commit")} />
        </Toolbar>
      ),
    },
    {
      id: "panel", title: "Panel", uses: ["Panel"], span: 6, note: "A titled frame. This one stands in another.",
      render: () => (
        <Panel title="Deploys" subtitle="last 24 hours" icon="rocket" tone="warning"
          actions={[<IconButton icon="rotate-cw" label="Refresh" onClick={log("Panel action")} />]}>
          <Text text="7 passed, 1 waits for approval." />
        </Panel>
      ),
    },
    {
      id: "icon", title: "Icon", uses: ["Icon"], span: 6, note: "By name, with a tone and a size. An unknown name shows as its text.",
      render: () => (
        <Column gap={10}>
          <Row wrap gap={14}>
            {ICONS.map((name) => <Icon key={name} name={name} />)}
          </Row>
          <Row gap={14} align="center">
            <Icon name="bell" size={14} tone="muted" />
            <Icon name="bell" size={20} tone="warning" />
            <Icon name="bell" size={28} tone="danger" />
          </Row>
        </Column>
      ),
    },
    {
      id: "image", title: "Image", uses: ["Image"], span: 6, note: "Kubiq loads no picture. It draws the description and the address.",
      render: () => (
        <Image url="https://example.com/architecture.png" description="The two halves and the bus between them" />
      ),
    },
    {
      id: "surface", title: "Surface", uses: ["Surface"], span: 12, note: "Another surface in this one. Here a canvas.",
      render: () => (
        <Surface surface={board} height={150} />
      ),
    },
  ],
});
