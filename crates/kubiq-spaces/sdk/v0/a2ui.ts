// A2UI surfaces: elements, the flat component list, the difference between two renders, and the
// handlers that stay in the script.

import { send, stringify, parse } from "./host";
import { guard } from "./globals";
import { Base, registry, schedule, surfaceId, isSurface, embed } from "./surface";

const ELEMENT = Symbol.for("kubiq.element");
export const CATALOG = "https://kubiq.app/a2ui/v1_0/catalog.json";
const VERSION = "v1.0";

export interface El { $$: symbol; component: string; props: Record<string, any>; key?: string }

export function isElement(v: any): v is El {
  return v !== null && typeof v === "object" && v.$$ === ELEMENT;
}

export function element(component: string, props: Record<string, any> | null | undefined, key?: any): El {
  const p = props || {};
  const k = key ?? p.key;
  return { $$: ELEMENT, component, props: p, key: k === undefined || k === null ? undefined : String(k) };
}

/** `h("Row", {gap: 8}, a, b)`: an element without JSX. */
export function h(type: any, props?: Record<string, any> | null, ...children: any[]): any {
  const p: Record<string, any> = { ...(props || {}) };
  if (children.length) p.children = children.length === 1 ? children[0] : children;
  if (typeof type === "function") return type(p);
  return element(String(type), p);
}

const component = (name: string) => (props?: Record<string, any>) => element(name, props);

export const Text = component("Text");
export const Row = component("Row");
export const Column = component("Column");
export const List = component("List");
export const Card = component("Card");
export const Divider = component("Divider");
export const Tabs = component("Tabs");
export const Modal = component("Modal");
export const Icon = component("Icon");
export const Image = component("Image");
export const Button = component("Button");
export const TextField = component("TextField");
export const CheckBox = component("CheckBox");
export const Slider = component("Slider");
export const ChoicePicker = component("ChoicePicker");
export const DateTimeInput = component("DateTimeInput");
export const IconButton = component("IconButton");
export const Select = component("Select");
export const Segmented = component("Segmented");
export const Toolbar = component("Toolbar");
export const Spacer = component("Spacer");
export const Panel = component("Panel");
export const Grid = component("Grid");
export const Cell = component("Cell");
export const Split = component("Split");
export const Scroll = component("Scroll");
export const Badge = component("Badge");
export const Status = component("Status");
export const Progress = component("Progress");
export const Stat = component("Stat");
export const KeyValue = component("KeyValue");
export const Table = component("Table");
export const Tree = component("Tree");
export const Chart = component("Chart");
export const Code = component("Code");
export const Log = component("Log");
export const Empty = component("Empty");
export const Surface = component("Surface");

/** Components that hold one `child`. JSX children of these become that child. */
const SINGLE = new Set(["Card", "Button", "Panel", "Scroll", "Cell", "Empty", "Callout"]);
/** Properties that hold plain data. They are never searched for elements. */
const DATA = new Set(["rows", "nodes", "series", "lines", "items", "values", "labels", "options", "columns", "spark", "thresholds", "tones", "value", "text", "dataModel"]);

/** Controls that only write to the model. The SDK makes their `onChange` from that write. */
const WRITERS = new Set(["TextField", "CheckBox", "Slider", "ChoicePicker", "DateTimeInput"]);

const isBinding = (v: any): v is { path: string } => v !== null && typeof v === "object" && typeof v.path === "string" && !isElement(v);

/** The words between the tags of a `Text`: `<Text>{n} files</Text>`. */
function words(v: any): any {
  if (isBinding(v)) return v;
  if (Array.isArray(v)) return v.map(words).join("");
  if (v === null || v === undefined || typeof v === "boolean") return "";
  if (typeof v === "object") throw new TypeError("A Text holds words, numbers or one bind(). It holds no component.");
  return String(v);
}

/** What the renderer reads differently from what the types promise. */
function adapt(c: any): void {
  if (c.component === "Slider" && c.step !== undefined) {
    // The renderer wants the number of steps from one end to the other.
    const { min = 0, max = 1, step } = c;
    const steps = Math.round((max - min) / step);
    if (step > 0 && steps >= 1) c.steps = steps;
    delete c.step;
  }
}

const isHandler = (k: string) => k.length > 2 && k.startsWith("on") && k[2] >= "A" && k[2] <= "Z";

function setPointer(model: any, pointer: string, value: any): any {
  if (pointer === "" || pointer === "/") return value;
  const parts = pointer.replace(/^\//, "").split("/").map((p) => p.replace(/~1/g, "/").replace(/~0/g, "~"));
  if (model === null || typeof model !== "object") model = {};
  let at = model;
  for (let i = 0; i < parts.length - 1; i++) {
    const k = parts[i];
    if (at[k] === null || typeof at[k] !== "object") at[k] = /^\d+$/.test(parts[i + 1]) ? [] : {};
    at = at[k];
  }
  const last = parts[parts.length - 1];
  if (value === undefined) {
    if (Array.isArray(at)) at.splice(Number(last), 1);
    else delete at[last];
  } else at[last] = value;
  return model;
}

function getPointer(model: any, pointer: string): any {
  if (pointer === "" || pointer === "/") return model;
  let at = model;
  for (const raw of pointer.replace(/^\//, "").split("/")) {
    if (at === null || typeof at !== "object") return undefined;
    at = at[raw.replace(/~1/g, "/").replace(/~0/g, "~")];
  }
  return at;
}

export class A2ui extends Base {
  static KIND = "a2ui";
  readonly kind = "a2ui";
  model: any;
  #tree: El | (() => any) | null = null;
  #sent = new Map<string, string>();
  #created = false;
  #dirty = false;
  #raw: any = null;
  #writes: { path: string; value: any }[] = [];
  #handlers = new Map<string, Function>();
  #names = new Map<string, Set<Function>>();
  #inputs = new Set<Function>();
  /** Pointer to the controls that write there and have an `onChange`. */
  #changes = new Map<string, { component: string; name: string }[]>();
  /** The surfaces this tree draws through `<Surface>`. */
  embeds = new Set<string>();

  constructor(id: string, model: any) {
    super(id);
    this.model = model === undefined ? {} : model;
    schedule(this);
  }

  render(tree: any): void {
    this.#tree = tree;
    this.#raw = null;
    this.#dirty = true;
    schedule(this);
  }

  refresh(): void {
    if (typeof this.#tree !== "function") return;
    this.#dirty = true;
    schedule(this);
  }

  get(pointer: string): any {
    return getPointer(this.model, pointer);
  }

  set(pointer: string, value: unknown): void {
    this.model = setPointer(this.model, pointer, value);
    this.#writes.push({ path: pointer || "/", value: value === undefined ? null : value });
    if (typeof this.#tree === "function") this.#dirty = true;
    schedule(this);
  }

  onInput(fn: (pointer: string, value: any) => void) {
    this.#inputs.add(fn);
    return () => { this.#inputs.delete(fn); };
  }

  on(name: string, fn: (event: any) => void) {
    let set = this.#names.get(name);
    if (!set) this.#names.set(name, (set = new Set()));
    set.add(fn);
    return () => { set!.delete(fn); };
  }

  load(envelope: any): void {
    const payload = envelope && envelope.createSurface ? envelope.createSurface : envelope;
    if (!payload || typeof payload !== "object") throw new TypeError("load() takes a createSurface payload.");
    this.#tree = null;
    this.#raw = { catalogId: CATALOG, ...payload, surfaceId: this.id };
    if (payload.dataModel !== undefined) this.model = parse(stringify(payload.dataModel));
    this.#dirty = true;
    schedule(this);
  }

  /** The user wrote to the model through a bound control. */
  _input(pointer: string, value: any): void {
    this.model = setPointer(this.model, pointer, value);
    for (const fn of [...this.#inputs]) guard(fn, pointer, value);
    for (const { component, name } of this.#changes.get(pointer) ?? []) {
      this._action({ name, surface: this.id, component, context: { value } });
    }
    this.refresh();
  }

  _action(event: { name: string; surface: string; component: string; context: any }): void {
    const own = this.#handlers.get(event.component + "\n" + event.name);
    if (own) guard(own, event);
    const named = this.#names.get(event.name);
    if (named) for (const fn of [...named]) guard(fn, event);
    if (!own && !(named && named.size)) console.debug(`No handler for the event "${event.name}" of ${this.id}/${event.component}.`);
    this.refresh();
  }

  _flush(): void {
    if (this.closed) return;
    if (this.#raw) {
      if (this.#created) send("a2ui", { surface: this.id, envelope: { version: VERSION, deleteSurface: { surfaceId: this.id } } });
      this.#sent = new Map();
      for (const c of this.#raw.components || []) if (c && typeof c.id === "string") this.#sent.set(c.id, stringify(c));
      send("a2ui", { surface: this.id, envelope: { version: VERSION, createSurface: this.#raw } });
      this.#raw = null;
      this.#created = true;
      this.#dirty = false;
      this.#writes = [];
      return;
    }
    let next: Map<string, any> | null = null;
    if (this.#dirty && this.#tree) {
      this.#dirty = false;
      next = this.#flatten();
    }
    if (!this.#created) {
      const components = next ? [...next.values()] : [];
      this.#sent = new Map();
      if (next) for (const [id, c] of next) this.#sent.set(id, stringify(c));
      const created = { surfaceId: this.id, catalogId: CATALOG, components, dataModel: this.model };
      send("a2ui", { surface: this.id, envelope: { version: VERSION, createSurface: created } });
      this.#created = true;
      this.#writes = [];
      return;
    }
    for (const w of this.#writes) {
      send("a2ui", { surface: this.id, envelope: { version: VERSION, updateDataModel: { surfaceId: this.id, path: w.path, value: w.value } } });
    }
    this.#writes = [];
    if (!next) return;
    const changed: any[] = [];
    const sent = new Map<string, string>();
    for (const [id, c] of next) {
      const text = stringify(c);
      sent.set(id, text);
      if (this.#sent.get(id) !== text) changed.push(c);
    }
    const removed: string[] = [];
    for (const id of this.#sent.keys()) if (!sent.has(id)) removed.push(id);
    this.#sent = sent;
    if (!changed.length && !removed.length) return;
    const update: any = { surfaceId: this.id, components: changed };
    if (removed.length) update.removed = removed;
    send("a2ui", { surface: this.id, envelope: { version: VERSION, updateComponents: update } });
  }

  _close(): void {
    if (this.#created) send("a2ui", { surface: this.id, envelope: { version: VERSION, deleteSurface: { surfaceId: this.id } } });
  }

  _inspect(): any {
    return {
      model: this.model,
      components: [...this.#sent.values()].map((t) => parse(t)),
      handlers: [...this.#handlers.keys()].map((k) => k.replace("\n", " ")),
      listeners: [...this.#names.keys()],
    };
  }

  /** Turn the element tree into the flat list A2UI wants, with a stable id for every component. */
  #flatten(): Map<string, any> {
    let root: any = typeof this.#tree === "function" ? this.#tree() : this.#tree;
    if (Array.isArray(root)) root = element("Column", { children: root });
    if (!isElement(root)) throw new TypeError(`render() of "${this.id}" needs an element, and got ${root === null ? "null" : typeof root}.`);
    const out = new Map<string, any>();
    const handlers = new Map<string, Function>();
    const embeds = new Set<string>();
    const changes = new Map<string, { component: string; name: string }[]>();

    const claim = (wanted: string): string => {
      if (!out.has(wanted)) return wanted;
      let n = 2;
      while (out.has(`${wanted}~${n}`)) n++;
      console.warn(`Two components of "${this.id}" have the id "${wanted}". Give list items a key.`);
      return `${wanted}~${n}`;
    };

    // A nested array is one slot of its parent, as a fragment is. So a list that grows or a child
    // that is absent does not rename the components after it.
    const children = (value: any, parent: string): string[] => {
      const ids: string[] = [];
      const walk = (v: any, slot: string) => {
        if (v === null || v === undefined || typeof v === "boolean") return;
        if (Array.isArray(v)) {
          for (let i = 0; i < v.length; i++) walk(v[i], slot === "" ? String(i) : `${slot}.${i}`);
          return;
        }
        const el = isElement(v) ? v : isSurface(v) ? element("Surface", { surface: v }) : element("Text", { text: String(v) });
        ids.push(visit(el, `${parent}.${el.key ?? slot}`));
      };
      if (Array.isArray(value)) walk(value, "");
      else walk(value, "0");
      return ids;
    };

    const convert = (v: any, owner: string, slot: string, depth: number): any => {
      if (v === null || typeof v !== "object") return typeof v === "function" ? undefined : v;
      if (isElement(v)) return visit(v, `${owner}.${v.key ?? slot}`);
      if (isSurface(v)) { embeds.add(v.id); return v.id; }
      if (depth > 4) return v;
      if (Array.isArray(v)) return v.map((x, i) => convert(x, owner, `${slot}.${isElement(x) && x.key ? x.key : i}`, depth + 1));
      const proto = Object.getPrototypeOf(v);
      if (proto !== Object.prototype && proto !== null) return v;
      const o: any = {};
      for (const k of Object.keys(v)) o[k] = convert(v[k], owner, `${slot}.${k}`, depth + 1);
      return o;
    };

    const visit = (el: El, wanted: string): string => {
      const props = el.props;
      // The protocol finds the outer element by the id `root`, so that one keeps it.
      const own = wanted !== "root" && typeof props.id === "string" && props.id;
      const id = claim(own || wanted);
      const c: any = { id, component: el.component };
      out.set(id, c);
      for (const k of Object.keys(props)) {
        const v = props[k];
        if (k === "key" || k === "id" || v === undefined) continue;
        if (k === "children") {
          if (el.component === "Text") {
            if (props.text === undefined) c.text = words(v);
          } else if (SINGLE.has(el.component) && props.child === undefined) {
            const ids = children(v, id);
            if (ids.length === 1) c.child = ids[0];
            else if (ids.length > 1) {
              const box = claim(`${id}.box`);
              out.set(box, { id: box, component: "Column", children: ids });
              c.child = box;
            }
          } else c.children = children(v, id);
        } else if (k === "onChange" && WRITERS.has(el.component)) {
          const name = typeof v === "string" ? v : typeof v === "function" ? "change" : v?.event?.name;
          if (typeof v === "function") handlers.set(id + "\n" + name, v);
          if (isBinding(props.value) && name) {
            const at = changes.get(props.value.path);
            if (at) at.push({ component: id, name });
            else changes.set(props.value.path, [{ component: id, name }]);
          } else console.warn(`${el.component} "${id}" has an onChange and no bound value, so nothing can change. Give it value={bind("/path")}.`);
        } else if (isHandler(k)) {
          if (typeof v === "function") {
            const name = k[2].toLowerCase() + k.slice(3);
            handlers.set(id + "\n" + name, v);
            c[k] = { event: { name, context: {} } };
          } else if (typeof v === "string") c[k] = { event: { name: v, context: {} } };
          else c[k] = v;
        } else if (k === "child" && (typeof v === "string" || typeof v === "number")) {
          c.child = visit(element("Text", { text: String(v) }), `${id}.child`);
        } else if (k === "surface") {
          c.surface = surfaceId(v);
          embeds.add(c.surface);
        } else if (DATA.has(k)) c[k] = v;
        else c[k] = convert(v, id, k, 0);
      }
      adapt(c);
      return id;
    };

    visit(root, "root");
    this.#handlers = handlers;
    this.#changes = changes;
    for (const id of embeds) embed(id);
    this.embeds = embeds;
    return out;
  }
}

export function a2ui(id: string, model?: any): A2ui {
  const old = registry.get(id);
  if (old) {
    if (old.kind !== "a2ui") throw new Error(`The surface "${id}" exists and is a ${old.kind} surface.`);
    return old as A2ui;
  }
  return new A2ui(id, model);
}
