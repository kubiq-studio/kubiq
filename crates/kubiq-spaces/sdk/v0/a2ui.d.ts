/**
 * The A2UI components, typed. `import { Row, Text, Table } from "kubiq/a2ui"`.
 *
 * Each export is a function from properties to an element, so it works as a JSX tag
 * (`<Row gap={8}>…</Row>`) and as a call (`Row({ children: [...] })`). The set and the meaning of
 * each property are in `guide/reference/a2ui.md`.
 */
declare module "kubiq/a2ui" {
  import type { Element, Child, Surface as SurfaceObject, Tone, ActionEvent } from "kubiq";

  /** A literal, or `bind("/path")` to read it from the surface's data model. */
  type Bindable<T> = T | { path: string };
  /** A raw A2UI action, for an event that a function does not handle. */
  type Action = { event: { name: string; context?: Record<string, unknown>; userMessage?: string } } | { functionCall: { call: string; args?: Record<string, unknown> } };
  /** A function stays in the script. A string is the name of an event for `surface.on(name, fn)`. */
  type Handler<C = any> = ((event: ActionEvent & { context: C }) => void) | string | Action;

  /** What every component takes. `key` keeps an item's id when a list changes order. */
  interface Common { key?: string | number; id?: string; weight?: number }
  interface Children { children?: Child }

  type Justify = "start" | "center" | "end" | "spaceBetween" | "spaceAround" | "spaceEvenly" | "stretch";
  type Align = "start" | "center" | "end" | "stretch";

  interface TextProps extends Common { text?: Bindable<string | number>; variant?: "body" | "caption" | "h1" | "h2" | "h3" | "mono" | "strong"; tone?: Bindable<Tone>;
    /** `<Text>{n} files</Text>` is the same as `text`. Words, numbers or one `bind()`. */
    children?: Words;
  }
  type Words = string | number | boolean | null | undefined | { path: string } | Words[];
  interface BoxProps extends Common, Children {
    justify?: Justify; align?: Align;
    /** Pixels between the children. */
    gap?: number;
  }
  interface RowProps extends BoxProps {
    /** What does not fit goes to another line. */
    wrap?: boolean;
  }
  interface ListProps extends Common, Children { align?: Align; direction?: "vertical" | "horizontal" }
  interface CardProps extends Common, Children { child?: Child }
  interface DividerProps extends Common { axis?: "horizontal" | "vertical" }
  interface TabsProps extends Common { tabs: Array<{ title: Bindable<string>; child: Child }> }
  interface ModalProps extends Common { trigger: Child; content: Child }
  interface IconProps extends Common { name: Bindable<string>; tone?: Bindable<Tone>; size?: number }
  /** Kubiq loads no picture. It draws a frame with the description and the address. Use a page for a picture. */
  interface ImageProps extends Common { url: Bindable<string>; description?: Bindable<string> }
  interface ButtonProps extends Common, Children { child?: Child; label?: Bindable<string>; variant?: "primary" | "borderless" | "default" | "danger"; icon?: Bindable<string>; onClick?: Handler;
    disabled?: Bindable<boolean>;
    /** Why it is disabled, as the tooltip. */
    disabledReason?: Bindable<string>;
  }
  /**
   * The controls below write to the model, so `value` is a `bind()`. `onChange` comes after the
   * write, and needs that `bind()` too. A pointer that a template scopes does not call it.
   */
  interface TextFieldProps extends Common {
    label?: Bindable<string>; value?: Bindable<string>; placeholder?: Bindable<string>; onChange?: Handler<{ value: string }>;
    /** `longText` has several lines. `rows` is the least number of them. */
    variant?: "shortText" | "longText" | "number" | "obscured"; rows?: number;
  }
  interface CheckBoxProps extends Common { label?: Bindable<string>; value?: Bindable<boolean>; onChange?: Handler<{ value: boolean }> }
  interface SliderProps extends Common { label?: Bindable<string>; value?: Bindable<number>; min?: number; max?: number;
    /** Between two stops. The range must hold it a whole number of times. */
    step?: number; onChange?: Handler<{ value: number }> }
  interface Option { label: string; value: string }
  interface ChoicePickerProps extends Common { label?: Bindable<string>; options: Option[]; value?: Bindable<string[]>; variant?: "mutuallyExclusive" | "multipleSelection"; onChange?: Handler<{ value: string[] }> }
  interface DateTimeInputProps extends Common { label?: Bindable<string>; value?: Bindable<string>; enableDate?: boolean; enableTime?: boolean; onChange?: Handler<{ value: string }> }
  interface IconButtonProps extends Common { icon: Bindable<string>; label?: Bindable<string>; active?: Bindable<boolean>; tone?: Bindable<Tone>; onClick?: Handler; disabled?: Bindable<boolean>; disabledReason?: Bindable<string> }
  interface SelectProps extends Common { label?: Bindable<string>; options: Bindable<Option[]>; value?: Bindable<string>; placeholder?: string; width?: number; onChange?: Handler<{ value: string }> }
  interface SegmentedProps extends Common { label?: Bindable<string>; options: Bindable<Option[]>; value?: Bindable<string>; onChange?: Handler<{ value: string }> }
  interface PanelProps extends Common, Children { title?: Bindable<string>; subtitle?: Bindable<string>; icon?: string; tone?: Bindable<Tone>; child?: Child; actions?: Child[]; flush?: boolean; height?: number; fill?: boolean }
  interface GridProps extends Common, Children { columns?: number; gap?: number }
  interface CellProps extends Common, Children { child?: Child; span?: number; height?: number }
  interface SplitProps extends Common, Children { axis?: "horizontal" | "vertical"; ratio?: Bindable<number> }
  interface ScrollProps extends Common, Children { child?: Child; height?: number; flush?: boolean }
  interface BadgeProps extends Common { text: Bindable<string | number>; tone?: Bindable<Tone>; icon?: string }
  interface StatusProps extends Common { text: Bindable<string>; tone?: Bindable<Tone>; busy?: Bindable<boolean> }
  interface ProgressProps extends Common { value: Bindable<number>; label?: Bindable<string>; tone?: Bindable<Tone>; variant?: "bar" | "ring" }
  interface StatProps extends Common { label: Bindable<string>; value: Bindable<string | number>; unit?: string; delta?: Bindable<string | number>; deltaTone?: Bindable<Tone>; tone?: Bindable<Tone>; spark?: Bindable<number[]>; caption?: Bindable<string> }
  interface KeyValueItem { key: string; value: string | number | boolean | null; tone?: Tone; mono?: boolean }
  interface KeyValueProps extends Common { items: Bindable<KeyValueItem[]>; columns?: number }

  interface TableColumn {
    key: string; title: string; width?: number; minWidth?: number;
    /** The field of the row to sort by, when it is not `key`. */
    sortKey?: string;
    /** A text that does not fit loses its middle and keeps its end. */
    cut?: "middle";
    align?: "start" | "center" | "end"; kind?: "text" | "mono" | "number" | "badge" | "status" | "progress" | "spark"; tones?: Record<string, Tone>;
  }
  /** A cell that says more than its text. `sort` orders it, then `text`, then `value`. */
  interface TableCell { text?: string; value?: string | number | null; sort?: string | number; tone?: Tone; busy?: boolean }
  interface TableAction { icon: string; label: string; name: string; tone?: Tone }
  interface RowContext<R> { row: R; key: string; index: number }
  interface TableProps<R = any> extends Common {
    columns: TableColumn[]; rows: Bindable<R[]>;
    /** The field that names a row. Without it: `key`, then `id`, then the position. */
    rowKey?: string;
    selected?: Bindable<string | null>; sort?: Bindable<{ key: string; desc?: boolean } | null>;
    actions?: TableAction[]; height?: number; fill?: boolean; empty?: string;
    onRow?: Handler<RowContext<R>>; onOpen?: Handler<RowContext<R>>; onAction?: Handler<RowContext<R> & { action: string }>;
  }

  interface TreeNode { id: string; label: string; icon?: string; tone?: Tone; detail?: string; badge?: string | number; children?: TreeNode[] }
  interface TreeProps extends Common {
    nodes: Bindable<TreeNode[]>; selected?: Bindable<string | null>; expanded?: Bindable<string[]>; height?: number; fill?: boolean;
    onSelect?: Handler<{ id: string; node: TreeNode }>; onToggle?: Handler<{ id: string; node: TreeNode }>;
  }

  interface Series { name: string; tone?: Tone; values: number[] }
  interface ChartProps extends Common {
    kind: "line" | "area" | "bar" | "stacked" | "scatter" | "donut" | "heatmap" | "gauge";
    series: Bindable<Series[]>; labels?: Bindable<string[]>; unit?: string; min?: number; max?: number;
    thresholds?: Array<{ value: number; tone: Tone }>; height?: number; fill?: boolean; legend?: boolean; smooth?: boolean;
    onPoint?: Handler<{ series: string; index: number; value: number | null; label: string }>;
    onRange?: Handler<{ from: number; to: number; fromLabel?: string; toLabel?: string }>;
  }

  interface CodeProps extends Common { text: Bindable<string>; language?: string; height?: number; fill?: boolean }
  interface LogLine { time?: string; level?: "debug" | "info" | "warn" | "error"; source?: string; text: string }
  interface LogProps extends Common { lines: Bindable<LogLine[]>; height?: number; fill?: boolean; follow?: boolean }
  interface EmptyProps extends Common, Children { icon?: string; title?: Bindable<string>; text?: Bindable<string>; child?: Child; fill?: boolean }
  interface SurfaceProps extends Common { surface: SurfaceObject | string; height?: number }

  // ── What Kubiq is about: agents, tasks and work. Since 0.3 ──────────────────

  /** The state of one step, one entry or one task. @since 0.3 */
  type StepState = "waiting" | "active" | "done" | "failed" | "skipped";
  /** @since 0.3 */
  interface AgentCardProps extends Common {
    name: Bindable<string>;
    /** What it works on, one line. */
    title?: Bindable<string>;
    /** `claude-code`, `codex`, `gemini`, `opencode`, `copilot`. Gives the mark of the program. */
    harness?: Bindable<string>;
    model?: Bindable<string>; branch?: Bindable<string>;
    /** `thinking`, `writing`, `tools`, `needs-you`, `ended`, `failed`: as `Agent.activity`. */
    activity?: Bindable<string>;
    /** How much of its context is full, 0 to 100. */
    contextPercent?: Bindable<number>;
    /** A short text at the end, for example the cost. */
    note?: Bindable<string>;
    selected?: Bindable<boolean>;
    onClick?: Handler;
  }
  /** @since 0.3 */
  interface TaskCardProps extends Common {
    /** The short name, for example `T-42`. */
    code?: Bindable<string>;
    title: Bindable<string>;
    /** As `Task.status`. */
    status?: Bindable<string>;
    priority?: Bindable<"low" | "normal" | "high">;
    labels?: Bindable<string[]>; assignee?: Bindable<string>;
    /** 0 to 1. */
    progress?: Bindable<number>;
    selected?: Bindable<boolean>;
    onClick?: Handler;
  }
  /** @since 0.3 */
  interface Step { id: string; title: string; state?: StepState; detail?: string; time?: string }
  /** A plan with its progress, one step below the other or side by side. @since 0.3 */
  interface StepsProps extends Common { items: Bindable<Step[]>; axis?: "vertical" | "horizontal"; /** The bar with the count over the steps. On by default. @since 0.3 */ progress?: boolean; selected?: Bindable<string | null>; onSelect?: Handler<{ id: string; step: Step }> }
  /** @since 0.3 */
  interface Entry { id?: string; time?: string; title: string; text?: string; icon?: string; tone?: Tone; mono?: boolean }
  /** What happened, on a line with a mark for each entry. @since 0.3 */
  interface TimelineProps extends Common { items: Bindable<Entry[]>; height?: number; fill?: boolean; follow?: boolean; onSelect?: Handler<{ id: string; index: number; item: Entry }> }
  /** A unified diff (`git diff`), with the lines of both sides, coloured. @since 0.3 */
  interface DiffProps extends Common { text: Bindable<string>; height?: number; fill?: boolean }
  /** @since 0.3 */
  interface MeterPart { label: string; value: number; tone?: Tone }
  /** One bar out of several parts, with a legend: the tokens of a turn, the use of a budget. @since 0.3 */
  interface MeterProps extends Common { label?: Bindable<string>; items: Bindable<MeterPart[]>; max?: Bindable<number>; unit?: string; legend?: boolean }
  /** A message that needs attention, with an edge in its tone. @since 0.3 */
  interface CalloutProps extends Common, Children { title?: Bindable<string>; text?: Bindable<string>; tone?: Bindable<Tone>; icon?: string; child?: Child }

  export function Text(props: TextProps): Element;
  export function Row(props: RowProps): Element;
  export function Column(props: BoxProps): Element;
  export function List(props: ListProps): Element;
  export function Card(props: CardProps): Element;
  export function Divider(props: DividerProps): Element;
  export function Tabs(props: TabsProps): Element;
  export function Modal(props: ModalProps): Element;
  export function Icon(props: IconProps): Element;
  export function Image(props: ImageProps): Element;
  export function Button(props: ButtonProps): Element;
  export function TextField(props: TextFieldProps): Element;
  export function CheckBox(props: CheckBoxProps): Element;
  export function Slider(props: SliderProps): Element;
  export function ChoicePicker(props: ChoicePickerProps): Element;
  export function DateTimeInput(props: DateTimeInputProps): Element;
  export function IconButton(props: IconButtonProps): Element;
  export function Select(props: SelectProps): Element;
  export function Segmented(props: SegmentedProps): Element;
  export function Toolbar(props: Common & Children): Element;
  export function Spacer(props: Common): Element;
  export function Panel(props: PanelProps): Element;
  export function Grid(props: GridProps): Element;
  export function Cell(props: CellProps): Element;
  export function Split(props: SplitProps): Element;
  export function Scroll(props: ScrollProps): Element;
  export function Badge(props: BadgeProps): Element;
  export function Status(props: StatusProps): Element;
  export function Progress(props: ProgressProps): Element;
  export function Stat(props: StatProps): Element;
  export function KeyValue(props: KeyValueProps): Element;
  export function Table<R = any>(props: TableProps<R>): Element;
  export function Tree(props: TreeProps): Element;
  export function Chart(props: ChartProps): Element;
  export function Code(props: CodeProps): Element;
  export function Log(props: LogProps): Element;
  export function Empty(props: EmptyProps): Element;
  export function Surface(props: SurfaceProps): Element;
  /** @since 0.3 */
  export function AgentCard(props: AgentCardProps): Element;
  /** @since 0.3 */
  export function TaskCard(props: TaskCardProps): Element;
  /** @since 0.3 */
  export function Steps(props: StepsProps): Element;
  /** @since 0.3 */
  export function Timeline(props: TimelineProps): Element;
  /** @since 0.3 */
  export function Diff(props: DiffProps): Element;
  /** @since 0.3 */
  export function Meter(props: MeterProps): Element;
  /** @since 0.3 */
  export function Callout(props: CalloutProps): Element;

  /** An element without JSX: `h(Row, { gap: 8 }, a, b)`. A string names a component of another catalog. */
  export function h<P>(type: ((props: P) => Element) | string, props?: P | null, ...children: Child[]): Element;
}

/** What `"jsx": "react-jsx"` with `"jsxImportSource": "kubiq"` compiles a tag to. */
declare module "kubiq/jsx-runtime" {
  import type { Element as KubiqElement, Child } from "kubiq";

  export const Fragment: unique symbol;
  export function jsx(type: unknown, props: unknown, key?: string | number): KubiqElement;
  export function jsxs(type: unknown, props: unknown, key?: string | number): KubiqElement;

  export namespace JSX {
    type Element = KubiqElement;
    /** A tag is a function of `kubiq/a2ui` or one of the space's own. No lower-case tag exists. */
    interface IntrinsicElements {}
    interface IntrinsicAttributes { key?: string | number }
    interface ElementChildrenAttribute { children: {} }
    type ElementType = (props: any) => KubiqElement | Child;
  }
}

/** The globals of the space runtime that the ES library types do not declare. */
declare function setTimeout(fn: (...args: any[]) => void, ms?: number, ...args: any[]): number;
declare function setInterval(fn: (...args: any[]) => void, ms?: number, ...args: any[]): number;
declare function clearTimeout(id: number | undefined): void;
declare function clearInterval(id: number | undefined): void;
declare function queueMicrotask(fn: () => void): void;
declare function structuredClone<T>(value: T): T;
declare function reportError(error: unknown): void;
declare const console: {
  log(...args: unknown[]): void; info(...args: unknown[]): void; debug(...args: unknown[]): void;
  warn(...args: unknown[]): void; error(...args: unknown[]): void; trace(...args: unknown[]): void;
  table(rows: unknown, columns?: string[]): void; dir(value: unknown): void;
  assert(ok: unknown, ...args: unknown[]): void; count(label?: string): void;
  time(label?: string): void; timeLog(label?: string, ...args: unknown[]): void; timeEnd(label?: string): void;
  group(...args: unknown[]): void; groupEnd(): void;
};
declare const performance: { now(): number };
declare const crypto: { randomUUID(): string };
declare class TextEncoder { readonly encoding: "utf-8"; encode(text?: string): Uint8Array }
declare class TextDecoder { constructor(label?: string); readonly encoding: "utf-8"; decode(input?: ArrayBuffer | ArrayBufferView): string }
declare class URLSearchParams {
  constructor(init?: string | Record<string, string> | Iterable<[string, string]> | URLSearchParams);
  append(key: string, value: string): void; delete(key: string): void; get(key: string): string | null;
  getAll(key: string): string[]; has(key: string): boolean; set(key: string, value: string): void; sort(): void;
  forEach(fn: (value: string, key: string, params: URLSearchParams) => void): void;
  keys(): IterableIterator<string>; values(): IterableIterator<string>; entries(): IterableIterator<[string, string]>;
  [Symbol.iterator](): IterableIterator<[string, string]>;
  readonly size: number; toString(): string;
}
declare class URL {
  constructor(url: string | URL, base?: string | URL);
  static canParse(url: string | URL, base?: string | URL): boolean;
  protocol: string; username: string; password: string; hostname: string; port: string; pathname: string; hash: string; search: string;
  readonly host: string; readonly origin: string; readonly href: string; readonly searchParams: URLSearchParams;
  toString(): string; toJSON(): string;
}
