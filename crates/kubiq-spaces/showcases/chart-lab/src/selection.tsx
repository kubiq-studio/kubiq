// The right panel: what the page chose, as a native table, and the package of the pressed row.

import { ui, bind } from "kubiq";
import { Column, Row, Text, Table, KeyValue, Button, Badge, Spacer, Divider } from "kubiq/a2ui";
import { AREAS, totals, bytes, seconds, type Package } from "./repo";
import { TONES } from "./controls";

export interface Choice { ids: string[]; source: string | null; label: string }

const FROM: Record<string, string> = { graph: "the graph", sunburst: "the sunburst", scatter: "the scatter plot" };

const count = (n: number) => `${n} ${n === 1 ? "package" : "packages"}`;

export function makeSelection(repo: Package[], actions: { clear(): void; focus(id: string | null): void }) {
  const byId = new Map(repo.map((p) => [p.id, p]));
  let choice: Choice = { ids: [], source: null, label: "" };
  let areas: string[] = AREAS.map((a) => a.id);
  const list = () => (choice.ids.length ? choice.ids.map((id) => byId.get(id)!) : repo).filter((p) => areas.includes(p.area));

  const panel = ui.a2ui<any>("selection", { rows: [], selected: null, sort: { key: "size", desc: true } });

  /** A `Stat` cuts a value of six characters at this width, so this is a smaller one. */
  const sum = (label: string, value: string) => (
    <Column key={label} weight={1}>
      <Text variant="caption" tone="muted" text={label} />
      <Text variant="h3" text={value} />
    </Column>
  );

  function facts(p: Package) {
    return (
      <Column key="facts" gap={6}>
        <Divider />
        <Row align="center">
          <Text variant="strong" text={p.id} />
          <Spacer />
          <Badge text={AREAS.find((a) => a.id === p.area)!.title} tone={TONES[p.area]} />
        </Row>
        <KeyValue items={[
          { key: "Team", value: p.team },
          { key: "Coverage", value: `${p.coverage} %`, tone: p.coverage < 50 ? "warning" : undefined },
          { key: "Commits, 90 d", value: p.commits },
          { key: "Uses", value: count(p.deps.length) },
          { key: "Used by", value: count(p.dependants) },
        ]} />
      </Column>
    );
  }

  panel.render(() => {
    const rows = list();
    const t = totals(rows);
    const some = choice.ids.length > 0;
    const focus = panel.model.selected ? byId.get(panel.model.selected) : undefined;
    return (
      <Column>
        <Row align="center">
          <Column gap={0} weight={1}>
            <Text variant="strong" text={some ? `${t.packages} of ${repo.length} packages` : `All ${t.packages} packages`} />
            <Text variant="caption" tone="muted" text={some ? (choice.label || `From ${FROM[choice.source ?? ""] ?? "the page"}`) : "Select in a chart to fill this table"} />
          </Column>
          {some ? <Button key="clear" label="Clear" onClick={actions.clear} /> : null}
        </Row>
        <Row>
          {sum("Source", bytes(t.size))}
          {sum("Build", seconds(t.build))}
          {sum("Coverage", `${Math.round(t.coverage)} %`)}
        </Row>
        <Table fill rowKey="id" rows={bind("/rows")} selected={bind("/selected")} sort={bind("/sort")} empty="No package here"
          columns={[
            { key: "id", title: "Package", kind: "mono" },
            { key: "size", title: "kB", kind: "number", align: "end", width: 50 },
            { key: "build", title: "Build, s", kind: "number", align: "end", width: 64 },
          ]}
          onRow={(e) => press(e.context.key)} />
        {focus ? facts(focus) : null}
      </Column>
    );
  });

  /** A second press on the row lets it go. */
  function press(id: string): void {
    focus = focus === id ? null : id;
    panel.set("/selected", focus);
    panel.refresh();
    actions.focus(focus);
  }
  let focus: string | null = null;

  function draw(): void {
    const rows = list();
    panel.set("/rows", rows.map(({ id, size, build }) => ({ id, size, build })));
    if (focus && !rows.some((p) => p.id === focus)) { focus = null; panel.set("/selected", null); actions.focus(null); }
    panel.refresh();
  }
  draw();
  return {
    panel,
    choose(next: Choice): void { choice = next; draw(); },
    areas(next: string[]): void { areas = next; draw(); },
    get choice() { return choice; },
    get focus() { return focus; },
    get size() { return list().length; },
  };
}
