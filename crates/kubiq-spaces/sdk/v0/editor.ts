// `editor`: files of the project in the editor of Kubiq. `src/editor.rs` reads the links.

import { send } from "./host";
import { str } from "./calls";

const LINK = "kubiq://./files/";

const lineOf = (line: unknown): number | null => {
  if (line === undefined || line === null) return null;
  if (!Number.isInteger(line) || (line as number) < 1 || (line as number) > 0xffffffff) throw new TypeError("line must be a whole number from 1.");
  return line as number;
};

/** The parts of a path in the project. */
const parts = (path: unknown): string[] => {
  const text = str(path, "path").replace(/^\$project\//, "");
  const list = text.split("/").filter((p) => p !== "" && p !== ".");
  if (text.startsWith("/") || !list.length || list.some((p) => p === ".." || /[\\:\u0000-\u001f\u007f-\u009f]/.test(p))) {
    throw new TypeError(`"${text}" is not a path in the project. Write "src/main.ts".`);
  }
  return list;
};

export const editor = {
  link(path: string, line?: number): string {
    const at = lineOf(line);
    // A bracket would end the target of a link in Markdown.
    const encoded = (p: string) => encodeURIComponent(p).replace(/[!'()*]/g, (c) => "%" + c.charCodeAt(0).toString(16).toUpperCase());
    return LINK + parts(path).map(encoded).join("/") + (at === null ? "" : `#L${at}`);
  },
  open(path: string, line?: number): void {
    send("openFile", { path: parts(path).join("/"), line: lineOf(line) });
  },
};
