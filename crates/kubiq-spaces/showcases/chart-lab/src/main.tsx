// Chart Lab: a page of d3 charts between two native panels. The script holds the data and the
// options. The page holds the selection and sends it.

import { ui, layout, commands, state, batch } from "kubiq";
import { makeRepo, MEASURES } from "./repo";
import { makeControls, toOptions, type Model } from "./controls";
import { makeSelection, type Choice } from "./selection";

const repo = makeRepo(11);
let messages = 0;
let trip: number | null = null;

const controls = makeControls(repo, state.get<Partial<Model>>("controls", {}), send);
const page = ui.html("charts", "web/index.html", {
  data: { packages: repo, measures: MEASURES, options: toOptions(controls.model) },
});
const selection = makeSelection(repo, {
  clear: () => page.emit("clear"),
  focus: (id) => page.emit("focus", id),
});
selection.areas(toOptions(controls.model).areas);

/** A slider sends many changes in one turn at most once. */
let waits = false;
function send(): void {
  controls.refresh();
  if (waits) return;
  waits = true;
  queueMicrotask(() => {
    waits = false;
    const options = toOptions(controls.model);
    state.set("controls", controls.model);
    page.emit("options", { options, sent: performance.now() });
    selection.areas(options.areas);
    status();
  });
}

page.on("select", (choice: Choice) => {
  messages += 1;
  batch(() => { selection.choose(choice); status(); });
});
page.on("drawn", (sent: number) => { trip = performance.now() - sent; status(); });

/** The page is ready at the start and when it loads again. It then holds only its first `data`. */
page.on("ready", () => {
  page.emit("options", { options: toOptions(controls.model), sent: null });
  if (selection.choice.ids.length) page.emit("choose", selection.choice);
  if (selection.focus) page.emit("focus", selection.focus);
});

function status(): void {
  ui.status([
    { id: "packages", text: `${selection.size} packages`, icon: "package" },
    { id: "messages", text: `${messages} ${messages === 1 ? "selection" : "selections"} from the page`, tone: "muted", icon: "arrow-left-right" },
    ...(trip === null ? [] : [{ id: "trip", text: `control to chart ${Math.round(trip)} ms`, tone: "muted" as const, icon: "timer" }]),
  ]);
}

layout.set({
  left: { size: 224, panels: [{ id: "controls", title: "Controls", icon: "sliders-horizontal", surface: controls }] },
  centre: { panels: [{ id: "charts", surface: page, flush: true }] },
  right: { size: 304, panels: [{ id: "selection", title: "Selection", icon: "table-2", surface: selection.panel }] },
});
commands.add({ id: "clear", title: "Clear selection", icon: "x", run: () => page.emit("clear") });
status();
