// The JSX of an example, cut out of the source file of its group. So the text on the screen is the
// code that runs. No `kubiq` import.

/** From `render: () => (` of the example `id` to the bracket that closes it. */
export function sourceOf(file: string, id: string): string {
  const start = file.indexOf(`id: "${id}"`);
  const open = file.indexOf("render: () => (", start);
  if (start < 0 || open < 0) return `// ${id}: no source`;
  const lines = file.slice(open).split("\n");
  const end = lines.findIndex((line, i) => i > 0 && line === "      ),");
  return lines.slice(1, end).map((line) => line.replace(/^ {8}/, "")).join("\n");
}

/** JSON with a list of plain values on one line. */
export function pretty(value: unknown, pad = ""): string {
  if (value === null || typeof value !== "object") return JSON.stringify(value) ?? "null";
  const next = pad + "  ";
  if (Array.isArray(value)) {
    if (value.every((v) => v === null || typeof v !== "object")) return JSON.stringify(value).replace(/,/g, ", ");
    return `[\n${value.map((v) => next + pretty(v, next)).join(",\n")}\n${pad}]`;
  }
  const entries = Object.entries(value);
  if (!entries.length) return "{}";
  return `{\n${entries.map(([k, v]) => `${next}${JSON.stringify(k)}: ${pretty(v, next)}`).join(",\n")}\n${pad}}`;
}
