// The JSX runtime. `<Row gap={8}>` in a `.tsx` file becomes `jsx(Row, {gap: 8})`.

import { element, isElement } from "./a2ui";

/** `<>…</>`: its children, with no component of its own. */
export const Fragment = Symbol.for("kubiq.fragment");

export function jsx(type: any, props: any, key?: any): any {
  if (type === Fragment) return props ? props.children : null;
  if (typeof type === "function") {
    const out = type(props || {});
    if (key !== undefined && isElement(out) && out.key === undefined) out.key = String(key);
    return out;
  }
  return element(String(type), props, key);
}

export const jsxs = jsx;
export const jsxDEV = jsx;
