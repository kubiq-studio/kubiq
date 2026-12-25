// The resource tree: subscription, resource group, resource.

import { ui, bind, type Tone } from "kubiq";
import { Column, Tree, Toolbar, IconButton, Text, Spacer } from "kubiq/a2ui";
import { GROUPS, SUBSCRIPTION } from "../sim";
import { estate, view, hooks } from "../app";

export const tree = ui.a2ui("tree", { selected: null as string | null, expanded: ["sub", ...GROUPS.map((g) => g.id)] });

const TONE: Record<string, Tone | undefined> = { success: "success", warning: "warning", danger: "danger", muted: "muted" };

function nodes() {
  const groups = GROUPS.map((g) => {
    const all = estate.inGroup(g.id);
    const list = view.issues ? all.filter((r) => estate.health(r) !== "success") : all;
    const bad = all.filter((r) => estate.health(r) !== "success").length;
    return {
      id: g.id, label: g.title, icon: "folder", 
      badge: bad || undefined, tone: bad ? ("warning" as Tone) : undefined,
      children: list.map((r) => ({
        id: r.id, label: r.name, icon: r.kind.icon, tone: TONE[estate.health(r)],
      })),
    };
  }).filter((g) => !view.issues || g.children.length);
  return [{ id: "sub", label: SUBSCRIPTION.name, icon: "key-round", children: groups }];
}

tree.render(() => (
  <Column gap={4}>
    <Toolbar>
      <Text variant="caption" tone="muted" text={view.issues ? "Needs attention" : `${estate.resources.length} resources, ${GROUPS.length} groups`} />
      <Spacer />
      <IconButton icon="triangle-alert" label="Show only what needs attention" active={view.issues} tone={view.issues ? "warning" : "muted"}
        onClick={() => { view.issues = !view.issues; hooks.redraw(); }} />
    </Toolbar>
    <Tree fill nodes={nodes()} selected={bind("/selected")} expanded={bind("/expanded")}
      onSelect={(e) => hooks.select(e.context.id === "sub" ? null : e.context.id, "tree")} />
  </Column>
));

/** Show the selection in the tree, with its group open. */
export function drawTree(): void {
  const id = view.selected;
  const want = id && (estate.resource(id) || estate.group(id)) ? id : id ? null : "sub";
  if (tree.model.selected !== want) tree.set("/selected", want);
  const group = id ? estate.resource(id)?.group : undefined;
  const open: string[] = tree.model.expanded;
  if (group && !open.includes(group)) tree.set("/expanded", [...open, group, "sub"]);
  tree.refresh();
}
