/**
 * The space API. `import { ui, layout, state } from "kubiq"`.
 *
 * A space runs in its own QuickJS runtime with no ambient power: no file, no network, no process.
 * Every power is a call here, and a call that needs a permission checks the grant of `space.toml`.
 *
 * A later compatible version may add values to what a script receives: an event kind, a side, an
 * error, a property of a record. A script must accept values that it does not know there.
 */
declare module "kubiq" {
  type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
  type Tone = "default" | "accent" | "success" | "warning" | "danger" | "info" | "muted"
    | "chart-1" | "chart-2" | "chart-3" | "chart-4";
  type Off = () => void;

  // ── surfaces ────────────────────────────────────────────────────────────────

  /** Anything a panel, a canvas node or an A2UI `<Surface>` can hold. */
  interface Surface { readonly id: string; readonly kind: "a2ui" | "canvas" | "html"; close(): void }

  /** One A2UI element, from JSX (`kubiq/jsx-runtime`) or from `kubiq/a2ui`. */
  interface Element { readonly component: string; readonly props: Record<string, unknown>; readonly key?: string }
  type Child = Element | string | number | boolean | null | undefined | Child[];

  interface ActionEvent {
    name: string;
    surface: string;
    component: string;
    /** What the component adds: a table row, a tree key, a chart point. */
    context: any;
  }

  /** A native panel in Kubiq's own controls. */
  interface A2uiSurface<M = any> extends Surface {
    readonly kind: "a2ui";
    /**
     * Draw a tree. A function is kept, and `refresh()` calls it again. Only components that
     * changed cross to the interface. A handler prop (`onClick={fn}`) stays in the script.
     */
    render(tree: Element | (() => Element)): void;
    /** Run the kept function again. Calls inside one turn are joined into one. */
    refresh(): void;
    /** The data model that `bind("/path")` reads. */
    readonly model: M;
    get(pointer: string): any;
    set(pointer: string, value: unknown): void;
    /** Called when a control writes to the model. */
    onInput(fn: (pointer: string, value: any) => void): Off;
    /** Called for every named event. */
    on(name: string, fn: (event: ActionEvent) => void): Off;
    /** Create from a raw A2UI `createSurface` payload instead of a tree. */
    load(envelope: object): void;
  }

  type Shape = "card" | "rect" | "round" | "ellipse" | "diamond" | "hexagon" | "cylinder" | "note" | "text";
  interface Badge { text: string; tone?: Tone }
  interface CanvasNode {
    id: string; x?: number; y?: number; w?: number; h?: number;
    shape?: Shape; tone?: Tone; filled?: boolean;
    title?: string; subtitle?: string; text?: string; icon?: string;
    badges?: Badge[]; progress?: number; status?: Tone; busy?: boolean;
    group?: string | null;
    /** The id of a node. When the user moves that node, this one moves with it. */
    follow?: string | null;
    /** The body of the node belongs to this surface: clicks, drags and the wheel. The title row and the frame move the node. */
    surface?: Surface | string | null;
    locked?: boolean; resizable?: boolean; data?: any;
  }
  type Side = "auto" | "top" | "right" | "bottom" | "left";
  interface CanvasEdge {
    id: string; from: string; to: string; fromSide?: Side; toSide?: Side; label?: string; tone?: Tone;
    route?: "curve" | "straight" | "elbow"; dash?: "solid" | "dashed" | "dotted";
    arrow?: "none" | "end" | "both"; animated?: boolean; width?: number;
  }
  interface CanvasGroup {
    id: string; title?: string; subtitle?: string; tone?: Tone; icon?: string; badges?: Badge[];
    x?: number; y?: number; w?: number; h?: number;
    /** `free` is a fence round its nodes. The others place them: `column` is a board's lane. */
    layout?: "free" | "column" | "row" | "grid"; columns?: number; gap?: number; pad?: number;
    solid?: boolean; accepts?: boolean; locked?: boolean; group?: string | null; data?: any;
  }
  interface CanvasOptions {
    grid?: boolean; snap?: number; readonly?: boolean; connect?: boolean;
    minimap?: boolean; controls?: boolean; fit?: boolean;
    /** The user cannot pan or zoom. The last `fit` holds when the size or the content changes. */
    locked?: boolean;
    /** Under this zoom a node shows its title in place of its surface. 0.55. */
    surfaceFrom?: number;
    /** Under this zoom a node is a mark with no text. 0.42. */
    detailFrom?: number;
  }
  /** The part of the board in view, in board units. In pixels the canvas is `w * zoom` by `h * zoom`. */
  interface Viewport { x: number; y: number; w: number; h: number; zoom: number }
  interface MovedNode {
    id: string; x: number; y: number; group: string | null; index: number | null;
    /** The place before the gesture. */
    from: { x: number; y: number; group: string | null; index: number | null };
  }
  interface CanvasEvents {
    /**
     * On drop, once for each gesture, with everything that moved. The document has the new places.
     * Call `node()` to put a node elsewhere.
     */
    move: { nodes: MovedNode[]; groups: Array<{ id: string; x: number; y: number }> };
    resize: { id: string; w: number; h: number };
    select: { ids: string[] };
    open: { id: string };
    connect: { from: string; to: string; fromSide: Side; toSide: Side };
    delete: { ids: string[] };
    ground: { x: number; y: number; double: boolean };
    /** The user panned or zoomed, or the canvas has a new size (`resized`). Your own `fit()` and `view()` do not send it. */
    view: Viewport & { resized: boolean };
    /** A key that the canvas does not use and that no command of the space takes. */
    key: { key: string };
  }

  /** The board behind Teams, driven by a script. */
  interface CanvasSurface extends Surface {
    readonly kind: "canvas";
    /** Add or change. A partial record merges into the one with the same id. */
    node(node: CanvasNode): void;
    edge(edge: Partial<CanvasEdge> & { id: string }): void;
    group(group: CanvasGroup): void;
    remove(...ids: string[]): void;
    /** Replace the whole document. */
    reset(doc: { nodes?: CanvasNode[]; edges?: CanvasEdge[]; groups?: CanvasGroup[]; options?: CanvasOptions }): void;
    order(ids: string[]): void;
    options(options: CanvasOptions): void;
    getNode(id: string): Readonly<Required<CanvasNode>> | undefined;
    getEdge(id: string): Readonly<CanvasEdge> | undefined;
    getGroup(id: string): Readonly<CanvasGroup> | undefined;
    readonly nodes: ReadonlyArray<Readonly<CanvasNode>>;
    readonly edges: ReadonlyArray<Readonly<CanvasEdge>>;
    readonly groups: ReadonlyArray<Readonly<CanvasGroup>>;
    readonly selection: ReadonlyArray<string>;
    select(ids: string[]): void;
    /** Show the named items, or everything. `align` says where the content goes in a canvas with room to spare. */
    fit(options?: { ids?: string[]; align?: "centre" | "top" | "left" | "top-left" }): void;
    /** What the user sees now. `w` and `h` are 0 until the canvas is on the screen. */
    readonly viewport: Viewport;
    view(view: { x?: number; y?: number; zoom?: number }): void;
    on<K extends keyof CanvasEvents>(name: K, fn: (event: CanvasEvents[K]) => void): Off;
  }

  /** A page of the space on its own origin. It has no `kubiq` API: only `window.space` (page.d.ts). */
  interface HtmlSurface extends Surface {
    readonly kind: "html";
    /** Send an event to the page: `space.on(name, fn)` there. */
    emit(name: string, data?: unknown): void;
    /** An event from the page: `space.emit(name, data)` there. */
    on(name: string, fn: (data: any) => void): Off;
    /** Offer a function to the page: `await space.call(name, ...args)` there. */
    expose(name: string, fn: (...args: any[]) => unknown): void;
  }

  export const ui: {
    a2ui<M = any>(id: string, model?: M): A2uiSurface<M>;
    canvas(id: string, options?: CanvasOptions): CanvasSurface;
    /**
     * `page` is a path inside the space, for example `web/index.html`. The page may load every
     * file of its top folder, of `vendor/` and of `assets/`, and nothing else of the space.
     */
    html(id: string, page: string, options?: {
      data?: unknown;
      /**
       * `"live"` runs the page in a browser inside the window: smooth, with every gesture and input
       * method. It needs `live = true` under `[web]`. A page is a picture where the system has no
       * such browser, where the user said no, and when the page stands inside another surface.
       * `"picture"` draws the page elsewhere and shows pictures of it. It is the default.
       * @since 0.3
       */
      render?: "live" | "picture";
    }): HtmlSurface;
    /** A toast with the `id` of one on the screen replaces it. A few are on the screen at one time. */
    toast(text: string, options?: Tone | { tone?: Tone; id?: string }): void;
    /**
     * Only while the space handles an action of the user: a click, a key or a command. After an
     * `await` for a program, a request or a file it throws. The user sees that it happened. 1 MiB.
     */
    readonly clipboard: { write(text: string): void };
    confirm(spec: string | { title: string; text?: string; ok?: string; danger?: boolean }): Promise<boolean>;
    prompt(spec: string | { title: string; text?: string; value?: string; placeholder?: string }): Promise<string | null>;
    status(items: Array<{ id: string; text: string; tone?: Tone; icon?: string }>): void;
    readonly theme: { dark: boolean; tokens: Record<string, string> };
    onTheme(fn: () => void): Off;
  };

  interface Panel { id: string; title?: string; icon?: string; badge?: string; surface: Surface; closable?: boolean; flush?: boolean;
    /**
     * Stand in the docks of the Kubiq window, on the side of its region, beside Kubiq's own panels.
     * The user can drag it there. A panel of a side region stands there when the space has a centre
     * and this is not `false`. One of the centre stands there only when this is `true`.
     * @since 0.3
     */
    dock?: boolean;
  }
  type Region = Surface | Panel | Panel[] | { size?: number; panels: Panel[]; active?: string } | RegionSplit;
  /**
   * A region with stacks of panels side by side (`row`, the default) or one below the other. Each
   * stack has tabs of its own, and each panel can hold another kind of surface.
   * @since 0.3
   */
  interface RegionSplit { size?: number; direction?: "row" | "column"; groups: Group[] }
  /**
   * `share` is the part of the split that the group takes, against the others. 1 by default.
   * @since 0.3
   */
  type Group = Surface | Panel | Panel[] | { share?: number; panels: Panel[]; active?: string } | (RegionSplit & { share?: number });
  export const layout: {
    set(layout: { left?: Region; centre?: Region; right?: Region; bottom?: Region }): void;
    open(region: "left" | "centre" | "right" | "bottom", panel: Panel, options?: {
      /**
       * The id of a panel in that region. The new one goes into its stack.
       * @since 0.3
       */
      near?: string;
      /**
       * Make a new stack beside (`row`) or below (`column`) that one.
       * @since 0.3
       */
      split?: "row" | "column";
    }): void;
    close(panel: string): void;
    focus(panel: string): void;
    update(panel: string, patch: Partial<Panel>): void;
    on(name: "activate" | "close", fn: (panel: string) => void): Off;
  };

  // ── the instance ────────────────────────────────────────────────────────────

  export const space: {
    readonly id: string; readonly name: string; readonly version: string;
    /** The full version of the API that the host gave this run, for example `0.1.3`. */
    readonly api: string;
    /** The manifest's `[settings]`, with the user's values. */
    readonly settings: Record<string, any>;
    /** True when this run follows a reload. `state` is what the last run left. */
    readonly reloaded: boolean;
    onClose(fn: () => void): Off;
  };

  /** Needs no permission. Saved as JSON in the instance's data folder. 1 MiB. */
  export const state: {
    get<T = any>(key: string, fallback?: T): T;
    set(key: string, value: unknown): void;
    delete(key: string): void;
    keys(): string[];
    clear(): void;
  };

  export const commands: {
    add(command: { id: string; title: string; icon?: string; key?: string; pinned?: boolean; run(): void }): Off;
  };

  // ── powers: each call checks the grant ──────────────────────────────────────

  /** `$bundle` (read, always granted), `$data` (read and write, always granted), and granted roots. */
  export const fs: {
    read(path: string): Promise<string>;
    write(path: string, text: string): Promise<void>;
    list(path: string): Promise<Array<{ name: string; dir: boolean; size: number }>>;
    exists(path: string): Promise<boolean>;
  };

  interface HttpResponse { status: number; ok: boolean; headers: Record<string, string>; text(): string; json<T = any>(): T }
  /** Only the hosts of `[permissions.http]`. */
  export const http: {
    fetch(url: string, init?: { method?: string; headers?: Record<string, string>; body?: string; timeoutMs?: number }): Promise<HttpResponse>;
  };

  interface ProgramLine { text: string; stream: "stdout" | "stderr" }
  /** A program that runs beside the script. It ends with the space, and with a reload. */
  interface Program {
    /**
     * The output, some lines at a time. Call it in the same step as `spawn`, or the first lines
     * are lost. `dropped` counts lines before these that were lost, because the script was slow.
     */
    onLines(fn: (lines: ProgramLine[], dropped: number) => void): Off;
    /** Ask the program to end. After 2 seconds it is stopped. */
    kill(): void;
    /** After the last line. `killed` is true after `kill()`. Rejected when it did not start. */
    readonly done: Promise<{ code: number; killed: boolean }>;
  }

  /** Only the commands of `[[permissions.proc]]`, by their `name`, with arguments that match. */
  export const proc: {
    /** No time limit. The row needs `stream = true`. Eight programs run at one time. */
    spawn(name: string, args?: string[]): Program;
    exec(name: string, args?: string[], options?: { stdin?: string; timeoutMs?: number }): Promise<{ code: number; stdout: string; stderr: string }>;
  };

  // ── Kubiq itself: projects, tasks and agents ────────────────────────────────

  /** @since 0.2 */
  interface Project {
    readonly id: string;
    readonly name: string;
    /** Kubiq can read the folder of the project. */
    readonly healthy: boolean;
    readonly openPanes: number;
  }
  /** @since 0.2 */
  type TaskStatus = "backlog" | "ready" | "blocked" | "in-progress" | "in-review" | "done" | "abandoned";
  /**
   * One card of the task board.
   * @since 0.2
   */
  interface Task {
    readonly id: string;
    /** Somebody else wrote it. Draw it as text, and never as HTML. */
    readonly title: string;
    readonly status: TaskStatus;
    readonly priority: "low" | "normal" | "high";
    readonly labels: string[];
    /** The id of the task that this one is a part of. */
    readonly parent: string | null;
    /** The ids of the tasks that must be finished first and are not. */
    readonly waitsOn: string[];
  }
  /** @since 0.2 */
  type AgentActivity = "thinking" | "writing" | "tools" | "needs-you" | "ended" | "failed";
  /**
   * One agent that runs in a project.
   * @since 0.2
   */
  interface Agent {
    readonly id: string;
    readonly name: string;
    /** What it works on, in its own words. */
    readonly title: string | null;
    readonly activity: AgentActivity;
    /** The program behind it, for example `claude-code`. */
    readonly harness: string;
    /** Empty until the agent says it. */
    readonly model: string;
    readonly branch: string;
    /** The id of its task. */
    readonly task: string | null;
    /** The id of the agent that started it. */
    readonly parent: string | null;
    /** How much of its context is full, from 0 to 100. */
    readonly contextPercent: number;
  }

  /**
   * The projects of Kubiq. Needs `projects` in `[permissions.kubiq]`. With `"current"` the list has
   * one project at most: the one that the window shows now. The user can switch to another one.
   * @since 0.2
   */
  export const projects: {
    list(): Promise<Project[]>;
    /** The project that the window shows, or `null` when it shows none. */
    current(): Promise<Project | null>;
    /** Called once soon after, and then for each change, also when the user switches. */
    on(name: "change", fn: (now: { current: string | null; projects: Project[] }) => void): Off;
  };

  /**
   * The tasks of a project. Needs `tasks` in `[permissions.kubiq]`, and `"write"` for a change. A
   * change adds a comment to the task with the name of the space. 20 changes at once, then 2 each
   * second. The first 2,000 tasks.
   * @since 0.2
   */
  export const tasks: {
    /** Without `project` it is the current one. */
    list(project?: string): Promise<Task[]>;
    create(project: string, task: { title: string }): Promise<Task>;
    move(project: string, task: string, status: TaskStatus): Promise<Task>;
    setTitle(project: string, task: string, title: string): Promise<Task>;
    comment(project: string, task: string, text: string): Promise<void>;
    /**
     * Called once soon after with the whole list, and then for each change, ten times each second
     * at most. A change can take a second to arrive. Without `project` it follows the current one.
     */
    on(name: "change", fn: (now: { project: string | null; tasks: Task[] }) => void, project?: string): Off;
  };

  /**
   * The agents of a project. Needs `agents = "read"` in `[permissions.kubiq]`. The first 500.
   * @since 0.2
   */
  export const agents: {
    /** Without `project` it is the current one. */
    list(project?: string): Promise<Agent[]>;
    /** As `tasks.on`. */
    on(name: "change", fn: (now: { project: string | null; agents: Agent[] }) => void, project?: string): Off;
  };

  /**
   * `granted`: at least one row of the scope is allowed. `denied`: the user said no to each row.
   * `not-asked`: `space.toml` does not ask for it. `off`: the user turned the scope off in the
   * settings of Kubiq, for all spaces or for this one. A name that this Kubiq does not know is `off`.
   * @since 0.4
   */
  type ScopeState = "granted" | "denied" | "not-asked" | "off";
  /**
   * The names of the scopes: `http`, `web`, `web-live`, `fs-read`, `fs-write`, `proc`, `proc-stream`,
   * `projects`, `projects-all`, `tasks-read`, `tasks-write`, `agents-read`, `clipboard`.
   * @since 0.4
   */
  type ScopeId = string;

  /**
   * Which parts of the API this run has. Needs no permission. Use it to draw a screen that says what is
   * missing, before a call fails. A change of the settings starts the space again.
   * @since 0.4
   */
  export const scopes: {
    list(): Promise<Array<{ id: ScopeId; state: ScopeState }>>;
    state(id: ScopeId): Promise<ScopeState>;
    /** True for `granted`. */
    has(id: ScopeId): Promise<boolean>;
  };

  /**
   * `code` of every error that a power rejects with.
   * `denied`: the user said no. `not-granted`: `space.toml` does not ask for this call.
   * `failed` is everything that has no word of its own.
   */
  type ErrorCode = "denied" | "not-granted" | "not-found" | "timeout" | "too-large" | "failed";
  type PowerError = Error & { readonly code: ErrorCode };
  /** The error of the codes `denied` and `not-granted`. `permission` is `fs`, `http`, `proc` or `kubiq`. */
  export class PermissionError extends Error {
    readonly permission: string;
    readonly code: "denied" | "not-granted";
  }

  /** A binding to the surface's data model, for any A2UI property. */
  export function bind(pointer: string): any;
  /** Join many surface updates into one message to the interface. */
  export function batch(fn: () => void): void;
}
