// The right panel: the chosen container with its load, or the chosen image with who uses it.

import { ui } from "kubiq";
import { Badge, Button, Chart, Column, Empty, KeyValue, Row, Scroll, Spacer, Status, Tabs, Text } from "kubiq/a2ui";
import { act, app, chosen, hooks, select } from "../app";
import { bytes, type Container } from "../model";
import { state } from "./list";

export const detail = ui.a2ui("detail");

function overview(c: Container) {
  return (
    <Column key="facts">
      <Text variant="caption" tone="muted" text="Image" />
      <Text variant="mono" text={c.image} />
      <Text variant="caption" tone="muted" text="Command" />
      <Text variant="mono" text={c.command} />
      <KeyValue items={[
        { key: "Project", value: c.project ?? "none" },
        { key: "Service", value: c.service ?? "none" },
        ...(c.ports.length ? c.ports.map((p, i) => ({ key: i ? "" : "Ports", value: p, mono: true })) : [{ key: "Ports", value: "none" }]),
        { key: "Network", value: c.networks.join(", ") || "none" },
        { key: "Volumes", value: c.mounts.join(", ") || "none" },
        { key: "Created", value: c.created },
        { key: "Id", value: c.id.slice(0, 12), mono: true },
      ]} />
    </Column>
  );
}

function usage(c: Container) {
  const h = c.state === "running" ? app.history.get(c.id) : undefined;
  if (app.notes.usage) return <Empty key="nousage" icon="triangle-alert" title="No usage data" text={app.notes.usage} />;
  if (!h?.last) return <Empty key="nousage" icon="activity" title="No usage data" text={c.state === "running" ? "Docker measures it now." : "The container does not run."} />;
  const u = h.last;
  const names = (v: number[]) => v.map(() => "");
  return (
    <Column key="usage">
      <Text variant="caption" tone="muted" text={`CPU, now ${u.cpu.toFixed(1)} % of one core`} />
      <Chart key="cpu" kind="area" height={128} unit="%" min={0} legend={false} labels={names(h.cpu)} series={[{ name: "CPU", tone: "chart-1", values: [...h.cpu] }]} />
      <Text variant="caption" tone="muted" text={`Memory, now ${Math.round(u.memory / 1048576)} of ${Math.round(u.memoryLimit / 1048576)} MiB`} />
      <Chart key="memory" kind="area" height={128} unit="bytes" min={0} legend={false} labels={names(h.memory)} series={[{ name: "Memory", tone: "chart-2", values: [...h.memory] }]} />
      <KeyValue items={[
        { key: "Received", value: bytes(u.netIn) }, { key: "Sent", value: bytes(u.netOut) },
        { key: "Disk read", value: bytes(u.diskRead) }, { key: "Disk write", value: bytes(u.diskWrite) },
        { key: "Processes", value: u.pids },
      ]} />
    </Column>
  );
}

function container(c: Container) {
  const s = state(c);
  const busy = app.pending.has(c.id);
  const live = c.state === "running";
  const wait = { disabled: busy, disabledReason: "Docker still works on the last command" };
  return (
    <Scroll key={`c-${c.id}`}>
      <Column>
        <Text variant="strong" text={c.name} />
        <Row align="center">
          <Status text={s.text} tone={s.tone} busy={s.busy ?? false} />
          <Spacer />
          <Text variant="caption" tone="muted" text={c.status.replace(/ \(.*\)/, "").replace(/^Exited/, "Ended")} />
        </Row>
        <Row>
          {live ? <Button key="stop" label="Stop" icon="square" variant="danger" {...wait} onClick={() => void act("stop", c.id)} />
            : <Button key="start" label="Start" icon="play" variant="primary" {...wait} onClick={() => void act("start", c.id)} />}
          <Button key="restart" label="Restart" icon="rotate-cw" {...wait} onClick={() => void act("restart", c.id)} />
        </Row>
        <Tabs key="tabs" tabs={[{ title: "Overview", child: overview(c) }, { title: "Usage", child: usage(c) }]} />
      </Column>
    </Scroll>
  );
}

function image() {
  const i = app.images.find((x) => app.image?.startsWith(`${x.repository}:${x.tag}:${x.id}:`));
  if (!i) return <Empty icon="layers" title="No image chosen" text="Choose an image to see which containers use it." />;
  const users = app.containers.filter((c) => c.image === `${i.repository}:${i.tag}`);
  return (
    <Scroll key="image">
      <Column>
        <Text variant="strong" text={`${i.repository}:${i.tag}`} />
        <KeyValue items={[{ key: "Size", value: bytes(i.size) }, { key: "Created", value: i.since }, { key: "Id", value: i.id, mono: true }]} />
        <Row key="head" align="center"><Text variant="strong" text="Containers" /><Spacer /><Badge text={users.length} tone={users.length ? "accent" : "muted"} /></Row>
        {users.map((c) => (
          <Row key={c.id} align="center">
            <Status text={c.name} tone={state(c).tone} />
            <Spacer />
            <Button label="Show" onClick={() => { app.view = "containers"; app.filter = ""; app.show = "all"; select(c.id); hooks.redraw(); }} />
          </Row>
        ))}
        {users.length ? null : <Text key="none" variant="caption" tone="muted" text="No container uses this image." />}
      </Column>
    </Scroll>
  );
}

detail.render(() => {
  if (app.view === "images") return image();
  const c = chosen();
  return c ? container(c) : <Empty icon="container" title="No container chosen" text="Choose a container to see its details." />;
});
