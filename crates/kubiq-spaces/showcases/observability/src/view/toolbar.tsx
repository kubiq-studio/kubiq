import { bind } from "kubiq";
import { Toolbar, Text, Select, Segmented, Badge, Button, Status, Spacer } from "kubiq/a2ui";
import { SERVICES, ENVS } from "../sim";
import { view } from "./data";

export interface Controls {
  env(v: string): void;
  service(v: string): void;
  range(v: string): void;
  refresh(v: string): void;
  reset(): void;
}

export function toolbar(on: Controls) {
  const live = !view.zoom && !view.paused && view.refresh !== "0";
  return (
    <Toolbar>
      <Text variant="h3" text="Shop platform" />
      <Select width={136} options={Object.keys(ENVS).map((e) => ({ label: e, value: e }))} value={bind("/env")} onChange={(e) => on.env(e.context.value)} />
      <Select width={148} options={[{ label: "All services", value: "all" }, ...SERVICES.map((s) => ({ label: s.id, value: s.id }))]} value={bind("/service")} onChange={(e) => on.service(e.context.value)} />
      <Spacer />
      {view.zoom ? <Badge icon="zoom-in" tone="accent" text={bind("/window")} /> : null}
      {view.zoom ? <Button label="Reset zoom" icon="rotate-ccw" onClick={() => on.reset()} /> : null}
      <Segmented options={["15m", "1h", "6h", "24h"].map((r) => ({ label: r, value: r }))} value={bind("/range")} onChange={(e) => on.range(e.context.value)} />
      <Select width={104} options={[{ label: "Off", value: "0" }, { label: "1 s", value: "1" }, { label: "5 s", value: "5" }, { label: "30 s", value: "30" }]} value={bind("/refresh")} onChange={(e) => on.refresh(e.context.value)} />
      <Status text={live ? "Live" : view.zoom ? "Zoomed" : "Paused"} tone={live ? "success" : "muted"} busy={live} />
    </Toolbar>
  );
}
