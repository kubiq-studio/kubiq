import { ui, layout, state, space, commands, bind } from "kubiq";
import { Column, Row, Text, Button, TextField, Table, Surface } from "kubiq/a2ui";
import { rows, type Item } from "./data";

interface Model { name: string; count: number }

const form = ui.a2ui<Model>("form", { name: "Ada", count: state.get("count", 0) });
let items: Item[] = rows(3);

function Counter(props: { value: number }) {
  return <Text key="counter" text={`count ${props.value}`} variant="strong" />;
}

form.render(() => (
  <Column>
    <Text text={`${space.settings.greeting} ${form.model.name}`} variant="h2" />
    <TextField label="Name" value={bind("/name")} />
    <Row>
      <Counter value={form.model.count} />
      <Button label="Add" onClick={() => {
        form.set("/count", form.model.count + 1);
        state.set("count", form.model.count);
      }} />
      <Button label="Named" onClick="named" />
    </Row>
    <Table rowKey="id" columns={[{ key: "id", title: "Id" }, { key: "label", title: "Label" }]} rows={items}
      onRow={(e) => console.log("row", e.context.row.id)} />
    {items.map((i) => <Text key={i.id} text={i.label} />)}
    plain text
  </Column>
));
form.on("named", (e) => { items = rows(items.length + 1); console.log("named from", e.component); });
form.onInput((pointer, value) => console.log("input", pointer, value));

const board = ui.canvas("board", { snap: 8 });
board.group({ id: "todo", title: "To do", layout: "column" });
board.group({ id: "done", title: "Done", layout: "column" });
board.node({ id: "a", title: "A", group: "todo" });
board.node({ id: "b", title: "B", group: "todo" });
board.node({ id: "c", title: "C", group: "done" });
board.node({ id: "inner", title: "Form", surface: form, w: 320, h: 240 });
board.edge({ id: "e1", from: "a", to: "c", label: "then" });
board.on("move", (e) => {
  const [m] = e.nodes;
  console.log("moved", e.nodes.length, m.id, "to", m.group, m.index, "from", m.from.group, m.from.index, board.nodes.map((n) => n.id).join(","));
  board.node({ id: m.id, tone: m.group === "done" ? "success" : "default" });
});
board.on("view", (e) => {
  console.log("view", e.resized, JSON.stringify(board.viewport));
  board.fit({ align: "top" });
});
board.on("select", (e) => ui.status([{ id: "sel", text: `${e.ids.length} selected` }]));

layout.set({ centre: { panels: [{ id: "board", title: "Board", surface: board }] }, right: form });
commands.add({ id: "reset", title: "Reset", run: () => { form.set("/count", 0); ui.toast("reset", "info"); } });
console.log("loaded", space.id, space.reloaded);
