// Live or Picture: the same page two times, and one native strip that compares what the pages measure.

import { ui, layout, commands, batch, bind, type HtmlSurface } from "kubiq";
import { Button, Callout, Chart, Column, Panel, Row, Scroll, Table, Text } from "kubiq/a2ui";
import { blank, compare, KEEP, type Report, type Side } from "./numbers";

const PAGE = "web/index.html";
const pages: Record<Side, HtmlSurface> = {
  live: ui.html("live", PAGE, { render: "live" }),
  picture: ui.html("picture", PAGE, { render: "picture" }),
};
const reports: Record<Side, Report> = { live: blank(), picture: blank() };
const strip = ui.a2ui("strip", { rows: compare(reports.live, reports.picture), series: [] as unknown[], labels: [] as string[] });

let waits = false;
/** Two pages report at one time. One update serves both. */
function draw(): void {
  if (waits) return;
  waits = true;
  setTimeout(() => {
    waits = false;
    const { live, picture } = reports;
    const size = Math.max(live.fps.length, picture.fps.length);
    // Both lines end now, also when one page started later.
    const line = (list: number[]) => [...Array<number>(size - list.length).fill(0), ...list];
    batch(() => {
      strip.set("/rows", compare(live, picture));
      strip.set("/labels", Array.from({ length: size }, (_, i) => (i === size - 1 ? "now" : `-${size - 1 - i} s`)));
      strip.set("/series", [
        { name: "Live", tone: "chart-1", values: line(live.fps) },
        { name: "Picture", tone: "chart-3", values: line(picture.fps) },
      ]);
    });
  }, 100);
}

for (const side of ["live", "picture"] as Side[]) {
  const page = pages[side];
  page.expose("echo", (n: number) => n);
  page.on("ready", () => { reports[side] = blank(); draw(); });
  page.on("fps", (e: { fps: number; slowest: number }) => {
    const report = reports[side];
    report.fps.push(e.fps);
    if (report.fps.length > KEEP) report.fps.shift();
    report.slowest = e.slowest;
    draw();
  });
  page.on("paint", (e) => { reports[side].paint = e; draw(); });
  page.on("trip", (e) => { reports[side].trip = e; draw(); });
  page.on("typed", (e: { keys: number; composed: number }) => { Object.assign(reports[side], e); status(); });
  page.on("drag", (e: { moves: number }) => { reports[side].moves = e.moves; draw(); });
}

function status(): void {
  const text = (side: Side) => `${reports[side].keys} edits, ${reports[side].composed} by input method`;
  ui.status([
    { id: "live", icon: "app-window", text: `Live: ${text("live")}` },
    { id: "picture", icon: "image", text: `Picture: ${text("picture")}`, tone: "muted" },
  ]);
}

/** Not at the same time, so that one page does not slow the calls of the other. */
function measure(): void {
  pages.live.emit("ping");
  setTimeout(() => pages.picture.emit("ping"), 1500);
}

strip.render(() => (
  <Row gap={10} align="stretch">
    <Column weight={3} gap={8}>
      <Table id="numbers" fill rows={bind("/rows")} rowKey="key"
        columns={[
          { key: "measure", title: "The page measures", minWidth: 120 },
          { key: "live", title: "Live", kind: "mono", width: 76, align: "end" },
          { key: "picture", title: "Picture", kind: "mono", width: 76, align: "end" },
          { key: "better", title: "Better", kind: "badge", width: 76 },
          { key: "how", title: "How to get it", width: 136 },
        ]} />
    </Column>
    <Column weight={2} gap={8}>
      <Panel title="Frames per second" icon="activity" fill actions={[<Button id="measure" label="Measure calls" icon="repeat" onClick={measure} />]}>
        <Chart kind="line" height={152} legend min={0} unit="fps" series={bind("/series")} labels={bind("/labels")} />
      </Panel>
    </Column>
  </Row>
));

const expect = ui.a2ui("expect");
expect.render(() => (
  <Scroll flush>
    <Column gap={12}>
      <Callout tone="info" icon="info" title="The page cannot tell" text="Nor can the script. If both sides feel the same, both are pictures." />
      <Column gap={4}>
        <Text variant="strong" text="macOS and Windows" />
        <Text text="Left runs in the window. Its motion is smooth, the card stays under the pointer, and the input method opens at the caret." />
      </Column>
      <Column gap={4}>
        <Text variant="strong" text="Linux" />
        <Text text="Both sides are pictures. The numbers differ only by chance." />
      </Column>
      <Column gap={4}>
        <Text variant="strong" text="You said no, or it is not there" />
        <Text text="Left falls back to pictures." />
      </Column>
      <Column gap={4}>
        <Text variant="strong" text="What no number shows" />
        <Text text="A page measures up to its own paint. A picture then travels to the window. Drag both cards to see that part: the card on the right stays behind the pointer." />
      </Column>
    </Column>
  </Scroll>
));

layout.set({
  centre: {
    direction: "row", groups: [
      { panels: [{ id: "live", title: "Live: a browser in the window", icon: "app-window", surface: pages.live, flush: true }] },
      { panels: [{ id: "picture", title: "Picture: a browser elsewhere", icon: "image", surface: pages.picture, flush: true }] },
    ],
  },
  bottom: {
    size: 276, direction: "row", groups: [
      { share: 3, panels: [{ id: "strip", title: "The same numbers from both", icon: "columns-2", surface: strip }] },
      { share: 1, panels: [{ id: "expect", title: "What to expect", icon: "eye", surface: expect }] },
    ],
  },
});
commands.add({ id: "measure", title: "Measure the round trip again", icon: "repeat", run: measure });
status();
