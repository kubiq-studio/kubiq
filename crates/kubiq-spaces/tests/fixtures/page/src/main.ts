import { ui, layout } from "kubiq";

// The script holds the data and decides. The page draws and says what the user did.
const parts = [
  { name: "Build", hours: 18 },
  { name: "Review", hours: 9 },
  { name: "Test", hours: 12 },
  { name: "Docs", hours: 4 },
];

const page = ui.html("page", "web/index.html", { data: { title: "Hours of the week", parts } });

page.on("pick", (name: string) => {
  console.log(`picked ${name}`);
  page.emit("picked", name);
});
page.on("add", (name: string) => {
  const part = parts.find((p) => p.name === name);
  if (part) part.hours += 1;
  page.emit("parts", parts);
});
page.expose("share", (name: string) => {
  const part = parts.find((p) => p.name === name);
  if (!part) throw new Error(`There is no part "${name}".`);
  return Math.round((100 * part.hours) / parts.reduce((sum, p) => sum + p.hours, 0));
});

layout.set({ centre: page });
