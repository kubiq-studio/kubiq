// Sprint board: wires the model, the canvas, the toolbar, the panel and the commands.

import { ui, layout, state, commands, bind, batch } from "kubiq";
import { Column, Toolbar, TextField, Select, Segmented, IconButton, Button, Spacer, Text, Surface } from "kubiq/a2ui";
import * as model from "./board";
import { seed, PEOPLE, EPICS } from "./data";
import { surface, draw, cellOf, epicOf, PRIORITY } from "./canvas";
import { panel, load, read, editor, summary, type Actions } from "./panel";

let history = state.get<model.History | null>("history", null) ?? model.start(seed());
let selected: string | null = null;

const page = ui.a2ui("page", { text: "", assignee: "all", priority: "all", view: state.get("view", "lanes") });

const swim = () => page.model.view === "swim";
const card = () => history.present.cards.find((c) => c.key === selected);
const visible = () =>
  history.present.cards.filter((c) => model.matches(c, page.model, epicOf(c.epic).name));

function render(): void {
  batch(() => {
    const board = history.present;
    const shown = visible();
    draw(board, shown, swim());
    page.refresh();
    panel.refresh();
    const over = model.counts(board).filter((l) => l.over);
    ui.status([
      { id: "cards", text: shown.length === board.cards.length ? `${board.cards.length} cards` : `${shown.length} of ${board.cards.length} cards shown`, icon: "layers" },
      ...(over.length ? [{ id: "over", text: `${over.map((l) => model.LANES.find((x) => x.id === l.id)!.title).join(", ")}: over the limit`, tone: "warning" as const, icon: "triangle-alert" }] : []),
      ...(history.past.length ? [{ id: "undo", text: `Undo: ${history.past.at(-1)!.label}`, tone: "muted" as const, icon: "undo-2" }] : []),
    ]);
  });
}

/** Take a new history, keep it, and draw it. */
function apply(next: model.History): void {
  if (next === history) return render();
  history = next;
  state.set("history", history);
  const c = card();
  if (c) load(c);
  else selected = null;
  render();
}

const change = (board: model.Board, label: string) => apply(model.commit(history, board, label));
const undo = () => apply(model.undo(history));
const redo = () => apply(model.redo(history));

function select(key: string | null): void {
  selected = key;
  const c = card();
  if (c) load(c);
  panel.refresh();
}

const actions: Actions = {
  save() {
    const c = card();
    if (!c) return;
    change(model.update(history.present, c.key, read(c)), `edit ${c.key}`);
    ui.toast(`Saved ${c.key}`, "success");
  },
  remove() {
    const c = card();
    if (!c) return;
    selected = null;
    change(model.remove(history.present, c.key), `delete ${c.key}`);
    ui.toast(`Deleted ${c.key}. Undo brings it back.`);
  },
  close() {
    surface.select([]);
    select(null);
  },
  open(key) {
    surface.select([key]);
    select(key);
  },
};

async function create(): Promise<void> {
  const title = await ui.prompt({ title: "New card", text: "It goes to the top of the Backlog.", placeholder: "Title" });
  if (!title?.trim()) return;
  const made = model.add(history.present, title.trim(), card()?.epic ?? EPICS[0].id);
  selected = made.key;
  change(made.board, `add ${made.key}`);
  surface.select([made.key]);
}

surface.on("select", (e) => select(e.ids.length === 1 && model_has(e.ids[0]!) ? e.ids[0]! : null));
const model_has = (key: string) => history.present.cards.some((c) => c.key === key);

surface.on("move", (e) => {
  let board = history.present;
  const order = surface.nodes;
  // From the last card to the first, so that the card to insert before is in its place already.
  for (const m of [...e.nodes].reverse()) {
    const to = m.group ? cellOf(m.group) : null;
    const was = board.cards.find((c) => c.key === m.id);
    // A drop outside a lane changes nothing: the card goes back.
    if (!to || !was) continue;
    const mates = order.filter((n) => n.group === m.group).map((n) => n.id);
    board = model.move(board, m.id, to.lane, to.epic ?? was.epic, mates[mates.indexOf(m.id) + 1] ?? null);
  }
  const lane = model.LANES.find((l) => l.id === cellOf(e.nodes[0]?.group ?? "")?.lane)?.title;
  change(board, `move ${e.nodes.length === 1 ? e.nodes[0]!.id : `${e.nodes.length} cards`} to ${lane}`);
});

surface.on("delete", (e) => {
  const key = e.ids.find(model_has);
  if (!key) return;
  selected = key;
  actions.remove();
});

// The board stands at the top, also after a panel or the window changed its size.
const fit = () => surface.fit({ align: "top" });
surface.on("view", (e) => { if (e.resized) fit(); });

page.onInput((path) => {
  if (path === "/view") {
    state.set("view", page.model.view);
    render();
    fit();
    return;
  }
  render();
});

page.render(() => {
  const filtered = page.model.text || page.model.assignee !== "all" || page.model.priority !== "all";
  return (
    <Column gap={0}>
      <Toolbar>
        <TextField value={bind("/text")} placeholder="Filter cards" />
        <Select value={bind("/assignee")} width={132} options={[{ label: "Everyone", value: "all" }, ...PEOPLE.map((p) => ({ label: p.name, value: p.id }))]} />
        <Select value={bind("/priority")} width={132} options={[{ label: "Any priority", value: "all" }, ...Object.entries(PRIORITY).map(([value, p]) => ({ label: p.name, value }))]} />
        {filtered ? <IconButton id="clear-filter" icon="funnel-x" label="Clear the filter" onClick={clear} /> : null}
        <Spacer />
        <Segmented value={bind("/view")} options={[{ label: "Lanes", value: "lanes" }, { label: "By epic", value: "swim" }]} />
        <IconButton id="undo" icon="undo-2" label="Undo (Ctrl+Z)" disabled={!history.past.length} disabledReason="Nothing to undo" onClick={undo} />
        <IconButton id="redo" icon="redo-2" label="Redo (Ctrl+Shift+Z)" disabled={!history.future.length} disabledReason="Nothing to redo" onClick={redo} />
        <Button label="New card" icon="plus" variant="primary" onClick={create} />
      </Toolbar>
      <Surface surface={surface} />
    </Column>
  );
});

function clear(): void {
  page.set("/text", "");
  page.set("/assignee", "all");
  page.set("/priority", "all");
  render();
}

panel.render(() => {
  const c = card();
  return c ? editor(c, actions) : summary(history.present, actions);
});

commands.add({ id: "new", title: "New card", icon: "plus", key: "mod+n", run: () => { create(); } });
commands.add({ id: "undo", title: "Undo", icon: "undo-2", key: "mod+z", run: undo });
commands.add({ id: "redo", title: "Redo", icon: "redo-2", key: "mod+shift+z", run: redo });
commands.add({ id: "reset", title: "Restore the sample sprint", icon: "rotate-ccw", run: () => { selected = null; change(seed(), "restore the sample"); } });

layout.set({
  centre: { panels: [{ id: "board", title: "Board", icon: "kanban", surface: page, flush: true }] },
  right: { size: 300, panels: [{ id: "card", title: "Card", icon: "file-text", surface: panel }] },
});

render();
fit();
