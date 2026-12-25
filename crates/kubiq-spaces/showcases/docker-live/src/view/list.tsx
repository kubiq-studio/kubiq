// The centre: the numbers of the host, the table of containers or images, and the log.

import { ui, bind, type Tone } from "kubiq";
import { Badge, Button, Cell, Column, Empty, Grid, Log, Row, Segmented, Select, Spacer, Split, Stat, Status, Table, Text, TextField, Toolbar } from "kubiq/a2ui";
import { app, act, chosen, hooks, open, select } from "../app";
import { bytes, type Container, type Verb, type Why } from "../model";

export const list = ui.a2ui<any>("list", { rows: [], images: [], log: [], selected: null, image: null, sort: { key: "name" }, sizes: { key: "bytes", desc: true }, filter: "", view: "containers", show: "all" });

const DOING: Record<Verb, string> = { start: "Starting", stop: "Stopping", restart: "Restarting" };

export function state(c: Container): { text: string; tone: Tone; busy?: boolean } {
  const verb = app.pending.get(c.id);
  if (verb) return { text: DOING[verb], tone: "info", busy: true };
  if (c.state === "running") {
    if (c.health === "unhealthy") return { text: "Unhealthy", tone: "danger" };
    if (c.health === "starting") return { text: "Starting", tone: "info", busy: true };
    return { text: c.health === "healthy" ? "Healthy" : "Running", tone: "success" };
  }
  if (c.state === "exited") return { text: `Exited (${c.exitCode ?? "?"})`, tone: c.exitCode ? "warning" : "muted" };
  return { text: c.state[0]!.toUpperCase() + c.state.slice(1), tone: c.state === "dead" ? "danger" : "muted" };
}

const matches = (text: string) => text.toLowerCase().includes(app.filter.trim().toLowerCase());

function rows() {
  return app.containers
    .filter((c) => (app.show === "all" || (c.state === "running") === (app.show === "running")) && matches(`${c.name} ${c.image} ${c.project ?? ""}`))
    .map((c) => {
      const h = c.state === "running" ? app.history.get(c.id) : undefined;
      return {
        id: c.id, name: c.name, project: c.project ?? "",
        state: state(c), load: h ? h.cpu.slice(-16) : [],
        cpu: h?.last ? Number(h.last.cpu.toFixed(1)) : null,
        memory: h?.last ? Math.round(h.last.memory / 1048576) : null,
        ports: c.ports[0] ? c.ports[0].replace("/tcp", "") + (c.ports.length > 1 ? ` +${c.ports.length - 1}` : "") : "",
      };
    });
}

function images() {
  return app.images.filter((i) => matches(`${i.repository} ${i.tag}`)).map((i, n) => ({
    key: `${i.repository}:${i.tag}:${i.id}:${n}`, name: i.repository, tag: i.tag, id: i.id,
    bytes: Number((i.size / 1e6).toFixed(1)), since: i.since,
    used: app.containers.filter((c) => c.image === `${i.repository}:${i.tag}` || (i.tag === "latest" && c.image === i.repository)).length,
  }));
}

const sent = new Map<string, string>();
function put(pointer: string, value: unknown): void {
  const text = JSON.stringify(value) ?? "";
  if (sent.get(pointer) === text && JSON.stringify(list.get(pointer)) === text) return;
  sent.set(pointer, text);
  list.set(pointer, value);
}

export function drawList(): void {
  const all = images();
  // Show something at the right from the start: the largest image.
  if (app.view === "images" && !app.image) app.image = [...all].sort((a, b) => b.bytes - a.bytes)[0]?.key ?? null;
  put("/rows", rows());
  put("/images", all);
  put("/log", app.log);
  put("/selected", app.selected);
  put("/image", app.image);
  put("/view", app.view);
  put("/show", app.show);
  put("/filter", app.filter);
  list.refresh();
}
list.onInput((pointer, value) => {
  if (pointer === "/filter") { app.filter = value; drawList(); }
});

const HELP: Record<Why, { icon: string; title: string; text: string }> = {
  missing: { icon: "unplug", title: "Docker is not on this machine", text: "Kubiq found no program with the name docker on its PATH. Install Docker, then try again." },
  stopped: { icon: "power-off", title: "Docker is not running", text: "The docker program is here, but its daemon did not answer. Start Docker, then try again." },
  refused: { icon: "lock", title: "Docker refused this user", text: "Your user may not use the socket of Docker. Add the user to the docker group, sign in again, then try again." },
  denied: { icon: "shield-x", title: "You denied the Docker commands", text: "This space needs docker version and docker ps. Press Permissions at the top right to allow them." },
  old: { icon: "history", title: "This Docker is too old", text: "The space needs Docker 23 or later, because it reads the JSON format." },
  failed: { icon: "triangle-alert", title: "Docker gave an error", text: "The command ran and did not give an answer that the space can read." },
};

function problem() {
  const p = app.problem!;
  const help = HELP[p.why];
  return (
    <Empty fill icon={help.icon} title={help.title} text={help.text}>
      <Column align="center">
        <Row>
          <Button label="Try again" icon="rotate-cw" onClick={() => void open(false)} />
          <Button label="Show sample data" icon="flask-conical" variant="primary" onClick={() => void open(true)} />
        </Row>
        <Text variant="caption" tone="muted" text={p.message.length > 96 ? `${p.message.slice(0, 95)}…` : p.message} />
      </Column>
    </Empty>
  );
}

function numbers() {
  const running = app.containers.filter((c) => c.state === "running").length;
  const last = (v: number[]) => v[v.length - 1] ?? 0;
  const t = app.total;
  const none = t.cpu.length === 0;
  const wait = app.notes.usage ? "no data" : "measuring";
  const [memory, memoryUnit] = bytes(last(t.memory)).split(" ") as [string, string];
  const sick = app.containers.filter((c) => c.state === "running" && c.health === "unhealthy").length;
  const failed = app.containers.filter((c) => c.state === "exited" && c.exitCode).length;
  return (
    <Grid key="numbers" columns={12} gap={4}>
      <Cell span={3}><Stat label="Running" value={running} unit={`of ${app.containers.length}`} delta={sick ? `${sick} unhealthy` : undefined} deltaTone="danger" caption={failed ? `${failed} ended with an error` : "No failed container"} /></Cell>
      <Cell span={3}><Stat label="Images" value={app.images.length} unit={bytes(app.images.reduce((n, i) => n + i.size, 0))} caption="A shared layer counts each time" /></Cell>
      <Cell span={3}><Stat label="CPU" value={none ? "–" : last(t.cpu).toFixed(0)} unit="% of a core" spark={t.cpu.slice(-30)} caption={none ? wait : undefined} /></Cell>
      <Cell span={3}><Stat label="Memory" value={none ? "–" : memory} unit={none ? undefined : memoryUnit} spark={t.memory.slice(-30)} caption={none ? wait : undefined} /></Cell>
    </Grid>
  );
}

function onAction(name: string, id: string): void {
  const c = app.containers.find((x) => x.id === id);
  if (!c) return;
  if (name === "logs") select(id);
  else if (name === "power") void act(c.state === "running" ? "stop" : "start", id);
  else void act("restart", id);
}

function containers() {
  const c = chosen();
  const top = (
    <Table key="containers" fill rowKey="id" rows={bind("/rows")} selected={bind("/selected")} sort={bind("/sort")}
      empty={app.filter ? `No container matches “${app.filter}”` : app.containers.length ? "No container in this state" : "Docker has no containers"}
      columns={[
        { key: "name", title: "Name", kind: "mono" },
        { key: "project", title: "Project", width: 92 },
        { key: "state", title: "Status", kind: "status", width: 116 },
        { key: "load", title: "CPU", kind: "spark", width: 54 },
        { key: "cpu", title: "%", kind: "number", align: "end", width: 48 },
        { key: "memory", title: "MiB", kind: "number", align: "end", width: 50 },
        { key: "ports", title: "Ports", kind: "mono", width: 124 },
      ]}
      actions={[
        { icon: "power", label: "Start or stop", name: "power" },
        { icon: "rotate-cw", label: "Restart", name: "restart" },
        { icon: "scroll-text", label: "Logs", name: "logs" },
      ]}
      onRow={(e) => select(e.context.key)}
      onAction={(e) => onAction(e.context.action, e.context.key)} />
  );
  const live = c?.state === "running";
  const bottom = (
    <Column key="log">
      <Toolbar>
        <Text variant="strong" text="Logs" />
        <Text variant="caption" tone="muted" text={c?.name ?? "No container"} />
        <Spacer />
        {c ? <Status key="follow" text={app.paused ? "paused" : live ? "following" : "stopped"} tone={live && !app.paused ? "success" : "muted"} /> : null}
      </Toolbar>
      {app.notes.logs ? <Empty key="nolog" icon="triangle-alert" title="No log" text={app.notes.logs} />
        : app.log.length ? <Log key="lines" fill follow lines={bind("/log")} />
          : <Empty key="empty" icon="scroll-text" title="No lines" text={c ? "This container has written nothing." : "Choose a container."} />}
    </Column>
  );
  return <Split key="split" axis="vertical" ratio={0.62}>{top}{bottom}</Split>;
}

list.render(() => {
  if (app.phase === "problem") return problem();
  if (app.phase === "looking") {
    return <Column justify="center" align="center"><Status text="Looking for Docker" tone="info" busy /></Column>;
  }
  const own = app.view === "containers";
  return (
    <Column>
      <Toolbar>
        <Segmented key="view" options={[{ label: "Containers", value: "containers" }, { label: "Images", value: "images" }]} value={bind("/view")}
          onChange={(e) => { app.view = e.context.value; app.filter = ""; hooks.redraw(); }} />
        <Column key="find" weight={1}><TextField placeholder={own ? "Filter by name, image or project" : "Filter by name or tag"} value={bind("/filter")} /></Column>
        {own ? <Select key="show" width={112} value={bind("/show")} options={[{ label: "All", value: "all" }, { label: "Running", value: "running" }, { label: "Stopped", value: "stopped" }]}
          onChange={(e) => { app.show = e.context.value; hooks.redraw(); }} /> : null}
        {app.sample ? <Badge key="sample" text="Sample data" tone="warning" icon="flask-conical" /> : null}
        {app.sample ? <Button key="real" label="Use Docker" onClick={() => void open(false)} /> : null}
      </Toolbar>
      {own ? numbers() : null}
      {own ? containers() : (
        <Table key="images" fill rowKey="key" rows={bind("/images")} selected={bind("/image")} sort={bind("/sizes")}
          empty={app.notes.images ?? (app.filter ? `No image matches “${app.filter}”` : "Docker has no images")}
          columns={[
            { key: "name", title: "Repository", kind: "mono" },
            { key: "tag", title: "Tag", kind: "mono", width: 100 },
            { key: "id", title: "Image id", kind: "mono", width: 118 },
            { key: "used", title: "Containers", kind: "number", align: "end", width: 92 },
            { key: "bytes", title: "MB", kind: "number", align: "end", width: 64 },
            { key: "since", title: "Created", width: 116 },
          ]}
          onRow={(e) => { app.image = e.context.key; hooks.redraw(); }} />
      )}
    </Column>
  );
});
