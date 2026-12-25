// The left panel: native controls. A change goes to the page as one `options` event.

import { ui, bind } from "kubiq";
import { Column, Row, Text, Badge, CheckBox, Slider, Select, Divider, Spacer, Button } from "kubiq/a2ui";
import { AREAS, MEASURES, type Area, type Measure, type Package } from "./repo";

export interface Options {
  areas: Area[];
  distance: number; group: boolean; names: boolean;
  measure: Measure;
  x: Measure; y: Measure; log: boolean;
}

export const DEFAULTS = {
  apps: true, services: true, libs: true, tools: true,
  distance: 40, group: true, names: true,
  measure: "size" as Measure, x: "size" as Measure, y: "build" as Measure, log: true,
};
export type Model = typeof DEFAULTS;

/** The tones of the areas. The page draws the same ones from the tokens of the theme. */
export const TONES = { apps: "chart-1", services: "chart-2", libs: "chart-3", tools: "muted" } as const;

export const toOptions = (m: Model): Options => ({
  areas: AREAS.map((a) => a.id).filter((id) => m[id]),
  distance: m.distance, group: m.group, names: m.names, measure: m.measure, x: m.x, y: m.y, log: m.log,
});

const choices = (ids: Measure[]) => MEASURES.filter((m) => ids.includes(m.id)).map((m) => ({ label: m.title, value: m.id }));
const SUMS = choices(["size", "build", "commits"]);
const AXES = choices(["size", "build", "coverage", "commits", "dependants"]);

export function makeControls(repo: Package[], saved: Partial<Model>, changed: () => void) {
  const panel = ui.a2ui<Model>("controls", { ...DEFAULTS, ...saved });
  const count = (area: Area) => repo.filter((p) => p.area === area).length;

  panel.render(() => (
    <Column gap={8}>
      <Text variant="strong" text="Areas" />
      <Column gap={4}>
        {AREAS.map((a) => (
          <Row key={a.id} align="center">
            <CheckBox label={a.title} value={bind(`/${a.id}`)} />
            <Spacer />
            <Badge text={count(a.id)} tone={TONES[a.id]} />
          </Row>
        ))}
      </Column>
      <Divider />
      <Text variant="strong" text="Dependencies" />
      <Slider label="Link length" value={bind("/distance")} min={10} max={100} step={5} />
      <CheckBox label="Group by area" value={bind("/group")} />
      <CheckBox label="Show names" value={bind("/names")} />
      <Divider />
      <Text variant="strong" text="Sunburst" />
      <Select label="Arc size" options={SUMS} value={bind("/measure")} />
      <Divider />
      <Text variant="strong" text="Scatter" />
      <Select label="Horizontal" options={AXES} value={bind("/x")} />
      <Select label="Vertical" options={AXES} value={bind("/y")} />
      <CheckBox label="Log scales" value={bind("/log")} />
      <Divider />
      <Button label="Reset controls" icon="rotate-ccw" onClick={reset} />
    </Column>
  ));

  function reset(): void {
    for (const [key, value] of Object.entries(DEFAULTS)) panel.set(`/${key}`, value);
    changed();
  }
  panel.onInput((pointer, value) => {
    // The slider does not keep to its `step`.
    if (pointer === "/distance") panel.set(pointer, Math.round(value / 5) * 5);
    changed();
  });
  return panel;
}
