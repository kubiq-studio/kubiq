// The HTML box of the map: where the requests come from and where they end, drawn by the page.

import { ui } from "kubiq";
import { flowPicture } from "../sim";
import { estate, view, hooks } from "../app";

export const flowPage = ui.html("flow", "web/index.html", { data: { picture: flowPicture(estate), selected: view.selected } });

let sent = "";
export function drawFlow(): void {
  const data = { picture: flowPicture(estate), selected: view.selected, time: estate.time() };
  const text = JSON.stringify(data);
  if (text === sent) return;
  sent = text;
  flowPage.emit("picture", data);
}

// A click on a band of the page selects the resource everywhere.
flowPage.on("pick", (id: string | null) => hooks.select(id && estate.resource(id) ? id : null, "page"));
