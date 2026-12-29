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
  interface Surface { readonly id: string; readonly kind: "a2ui" | "canvas" | "html" | "nsh"; close(): void }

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

  /**
   * A view in TSX that Kubiq draws with NSH, on GPUI Fast. It has no `kubiq` API: only `kubiq/nsh`
   * (view.d.ts).
   * @since 0.7
   */
  interface NshSurface extends Surface {
    readonly kind: "nsh";
    /** Send an event to the view: `space.on(name, fn)` there. */
    emit(name: string, data?: unknown): void;
    /** An event from the view: `space.emit(name, data)` there. */
    on(name: string, fn: (data: any) => void): Off;
    /** Offer a function to the view: `await space.call(name, ...args)` there. */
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
       * `"picture"` draws the page elsewhere and shows pictures of it. It is the default. For WebGL in a
       * picture, write `webgl = true` under `[web]`, from API 0.9.
       * @since 0.3
       */
      render?: "live" | "picture";
    }): HtmlSurface;
    /**
     * `file` is a path inside the space, for example `ui/App.tsx`. The view may import other files of
     * the space and its `[libs]`. It needs `nsh = true` under `[ui]` and the permission `ui:nsh`, or a
     * `PermissionError` comes. Kubiq on the stock GPUI has no NSH and does not load such a space.
     * @since 0.7
     */
    nsh(id: string, file: string, options?: {
      data?: unknown;
      /**
       * `"kubiq"` gives the classes of the view the shape of Kubiq: square corners, its type sizes and its
       * mono font. It is the default. `"standard"` keeps the shape of Tailwind. Both have the colours of the
       * theme, and the controls of `kubiq/nsh/kit` look the same in both.
       * @since 0.8
       */
      look?: "kubiq" | "standard";
    }): NshSurface;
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
    /**
     * Open a panel in the docks of the Kubiq window, on that side, and bring it to the front. Call it at
     * any time, for example in the handler of a button. A panel with the same `id` moves there. The
     * panel stands where the space has a tab: in Spaces, and in the IDE and the Explorer of its project
     * (of each project for a space with `scope = "app"`), also when the space itself is not in front.
     * `layout.set` closes it only when it has a panel with the same `id`. The user can close it, and then
     * `on("close")` runs.
     * `closable` is `true` when the panel does not say it. 8 panels at one time.
     * @since 0.6
     */
    dock(side: "left" | "right" | "bottom" | "centre", panel: Panel | Surface): void;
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

  /** `$bundle` (read, always granted), `$data` (read and write, always granted), granted roots, and `$picked`. */
  export const fs: {
    read(path: string): Promise<string>;
    write(path: string, text: string): Promise<void>;
    list(path: string): Promise<Array<{ name: string; dir: boolean; size: number }>>;
    exists(path: string): Promise<boolean>;
    /**
     * Ask the user for files, in a dialog of Kubiq. They can be anywhere on the disk. Needs
     * `[permissions.pick]`. Empty when the user cancels. One dialog of Kubiq is open at a time.
     * @since 0.5
     */
    pick(options?: {
      /** `file` is the default. `save` gives one file that the space may write, and that may not exist yet. */
      kind?: "file" | "files" | "folder" | "save";
      /** What the space says in the dialog. */
      title?: string;
      /** `["csv", "tsv"]`. A help for the user, and no check. */
      extensions?: string[];
      /** The name that a `save` starts with. */
      name?: string;
    }): Promise<Picked[]>;
    /** The bytes of a file. 16 MiB at most. @since 0.5 */
    readBytes(path: string): Promise<Uint8Array>;
    /** 16 MiB at most. @since 0.5 */
    writeBytes(path: string, bytes: Uint8Array): Promise<void>;
  };

  /**
   * What the user selected. `path` works in each call of `fs` until the space closes, also after a
   * reload. It is not the path on the disk. A folder opens all that is in it, and a file only itself.
   * @since 0.5
   */
  interface Picked { readonly path: string; readonly name: string; readonly size: number; readonly dir: boolean }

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

  /**
   * The lines of the shell of `[[permissions.shell]]`, by their `name`. Each parameter is a variable of
   * the shell, so its value is never a part of the command. It must match its expression.
   * Not on Windows yet.
   * @since 0.5
   */
  export const shell: {
    run(name: string, params?: Record<string, string | number>, options?: { stdin?: string; timeoutMs?: number }): Promise<{ code: number; stdout: string; stderr: string }>;
    /** No time limit. The row needs `stream = true`. It counts as a program of `proc.spawn`. */
    spawn(name: string, params?: Record<string, string | number>): Program;
  };

  // ── what the user selects or keeps ──────────────────────────────────────────

  /**
   * A connection of the user. No field holds a credential.
   * @since 0.5
   */
  interface Connection {
    readonly id: string;
    readonly provider: string;
    readonly label: string;
    readonly account: string;
    /** The address of a self-hosted service. */
    readonly instance: string | null;
  }

  /**
   * Requests with a connection of the user. Needs `[[permissions.connections]]`. The space sees only the
   * connections that the user selected for it, and never a credential.
   * @since 0.5
   */
  export const connections: {
    /** The ones that the user selected for this space. */
    list(): Promise<Connection[]>;
    /**
     * Ask the user to select one, each time. `null` when the user cancels. The answer holds until the
     * space closes. When the user says so, Kubiq remembers it for this space.
     */
    pick(options: { provider: string; reason?: string }): Promise<Connection | null>;
    /**
     * The connection that the user selected last. When there is none, Kubiq asks the user. A cancel is an
     * error with the code `denied`, and Kubiq then does not ask by itself again for 30 seconds.
     * @since 0.5
     */
    use(options: { provider: string; reason?: string }): Promise<Connection>;
    /**
     * `connection` is the id of a connection, or the name of a provider. A provider does first what
     * `use` does.
     *
     * `path` starts with `/` and is joined to the address of the API. With `access = "read"` only `GET`
     * and `HEAD` go out. The host adds the credential, so a header for it is an error. A redirect that
     * leaves the API is not followed: the answer has its status, and `location` without the query.
     */
    fetch(connection: string, path: string, init?: { method?: string; headers?: Record<string, string>; body?: string; timeoutMs?: number }): Promise<HttpResponse>;
  };

  /**
   * Values that Kubiq keeps for this space. Needs `[[permissions.secrets]]`. No call gives one back, and
   * the host takes a value that went out from here out of each later answer.
   * @since 0.5
   */
  export const secrets: {
    /** Kubiq asks the user in a dialog of its own. `false` when the user cancels. */
    ask(name: string, options?: { reason?: string }): Promise<boolean>;
    /** Keep a value that the script has. 4 characters at least, and 16 KiB at most. */
    set(name: string, value: string): Promise<void>;
    has(name: string): Promise<boolean>;
    delete(name: string): Promise<void>;
    /**
     * A mark for the value of a header of `http.fetch`. The host puts the value in its place, for the
     * hosts of the secret only. With `body = true` in the manifest the mark can also be in the body. In a
     * body with a JSON `content-type` it stands inside a string:
     * `JSON.stringify({ key: secrets.use("openai") })`. A mark in a URL is an error. One open space sends
     * 32 different values at most.
     */
    use(name: string): string;
  };

  /**
   * The end of a sign-in. Exchange it for tokens one time, and soon.
   * @since 0.6
   */
  interface SignIn {
    readonly code: string;
    /** Send this same address with the code. */
    readonly redirectUri: string;
    /** The `code_verifier` of PKCE. Send it with the code. */
    readonly codeVerifier: string;
    /** The `nonce` claim of the ID token must have this value. */
    readonly nonce: string;
    /** What else the service sent, for example `iss`. */
    readonly params: Record<string, string>;
  }

  /**
   * A sign-in with OpenID Connect or OAuth 2.0, in the browser of the user. Needs
   * `[[permissions.oidc]]`, which names the service. Kubiq holds the endpoint for the answer on this
   * machine.
   * @since 0.6
   */
  export const oidc: {
    /**
     * Ask the user in a dialog of Kubiq, open the sign-in page, and wait for the code. Kubiq adds
     * `response_type`, `redirect_uri`, `state`, `nonce` and the challenge of PKCE, and checks the state
     * of the answer. Get the tokens with `http.fetch` then. A cancel is a `PermissionError` with
     * `permission` `dialog`, and a no at the service is one with `oidc`. A newer sign-in ends this one.
     */
    authorize(name: string, options: {
      /** The authorization endpoint of the service. It can have a query. */
      url: string;
      clientId: string;
      /** `openid` when it is absent. */
      scope?: string;
      /** More parameters, for example `prompt` or `audience`. */
      params?: Record<string, string>;
      reason?: string;
      /** The time that the user has at the service. 5 minutes, and 10 at most. */
      timeoutMs?: number;
    }): Promise<SignIn>;
  };

  /**
   * Files of the project in the editor of Kubiq. It needs no permission, because the space gets nothing
   * back. A path is relative to the project: `src/main.ts`. `$project/src/main.ts` is the same.
   * For a space with `scope = "app"` it is the project in front.
   * @since 0.6
   */
  export const editor: {
    /**
     * A link that opens the file on a click. Use it as the target of a link in the Markdown of a `Text`
     * component, or as the `href` of an `<a>` in an HTML page.
     */
    link(path: string, line?: number): string;
    /**
     * Open the file now, at a line when there is one. Only while the space handles an action of the
     * user, as `ui.clipboard.write`.
     */
    open(path: string, line?: number): void;
  };

  /**
   * Web pages in a browser. It needs no permission: Kubiq shows the address, and the user selects the
   * browser of the system or the one of Kubiq. In both the page is a page of the user, and the space gets
   * nothing back.
   *
   * A link in the Markdown of a `Text` and an `<a href="https://…">` in an HTML page do the same on a
   * click, with no call.
   * @since 0.9
   */
  export const links: {
    /**
     * Open an `http` or `https` address. Only while the space handles an action of the user, as
     * `ui.clipboard.write`. Encode what comes from data with `encodeURIComponent`.
     */
    open(url: string): void;
  };

  /**
   * What the running space has for the agents of Kubiq: functions that they call, and events that they
   * subscribe to. An agent reaches them with the tools `space_functions`, `space_call`,
   * `space_subscribe` and `space_events` of the MCP server `kubiq-spaces`. Needs
   * `[permissions.channel]`. Without it each call here throws a `PermissionError`. When the user said no
   * or turned the scope `channel` off, nothing throws, and no agent sees the function or the event.
   *
   * A name starts with a small letter and has letters, digits, `_`, `.` and `-`, 64 at most. `about`
   * tells an agent what it is for, in 1000 characters at most. `input`, `output` and `data` describe a
   * shape in any JSON value of 8 KiB at most: a sentence, an example or a JSON schema. Kubiq does not
   * check values against them.
   * @since 0.6
   */
  export const channel: {
    /**
     * Let agents call `run`. Its value, or the value of its promise, is the answer, 256 KiB as JSON at
     * most. An error that it throws goes to the agent as a text. `args` is what the agent sent, so check
     * it: it is a text or a value from outside. `call.agent` is the name of the agent. The call is no
     * action of the user, so `editor.open` and `ui.clipboard.write` refuse in it. The same name again
     * replaces the function. The answer removes it. 64 functions at most.
     */
    expose(
      name: string,
      options: { about: string; input?: unknown; output?: unknown },
      run: (args: any, call: { readonly agent: string }) => unknown,
    ): Off;
    /**
     * Declare an event, and get the function that sends it to the agents that subscribed. The data is
     * 64 KiB as JSON at most. 20 events leave in one second, and 40 at one time after a pause. Kubiq
     * drops what comes past that, and the console says so. 32 events at most.
     */
    event(name: string, options: { about: string; data?: unknown }): (data?: unknown) => void;
  };

  /**
   * A database, a store or a tab that the user selected. `driver` is `postgres`, `s3` and so on. No field
   * holds an address or an account.
   * @since 0.5
   */
  interface Instance { readonly id: string; readonly name: string; readonly driver: string }

  /**
   * The tools of the MCP servers of Kubiq. Needs `[[permissions.tools]]`, which names each one.
   * @since 0.5
   */
  export const tools: {
    /** The ones that the user allowed. `schema` is the JSON Schema of `args`. `reads`: it changes nothing. */
    list(): Promise<Array<{ server: string; name: string; description: string; schema: any; reads: boolean }>>;
    /**
     * Ask the user to select a database, a store or a tab of the browser of Kubiq for these tools. `null`
     * when the user cancels. It needs a row for a server that uses one. The `name` of a tab is its id.
     * @since 0.5
     */
    pick(options: { kind: "database" | "store" | "tab"; reason?: string }): Promise<Instance | null>;
    /** Without `project` it is the current one. The answer is 1 MiB at most. Four calls at one time. */
    call(server: string, tool: string, args?: object, options?: { project?: string }): Promise<any>;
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
    /**
     * Ask the user for one more project. The space then sees it beside the current one until it closes.
     * When the user says so, Kubiq remembers it for this space. `null` when the user cancels.
     * @since 0.5
     */
    pick(options?: { reason?: string }): Promise<Project | null>;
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
    /**
     * Ask the user for an agent to send texts to. Needs `agents = "message"`. The answer holds until the
     * space closes. `null` when the user cancels.
     * @since 0.5
     */
    pick(options?: { reason?: string }): Promise<Agent | null>;
    /** To an agent that the user selected or that the space started. 32 KiB at most. @since 0.5 */
    send(agent: string, text: string): Promise<void>;
    /** Stop the turn of such an agent. @since 0.5 */
    cancel(agent: string): Promise<void>;
    /** End an agent that the space started. @since 0.5 */
    stop(agent: string): Promise<void>;
    /**
     * Start an agent with a text. Needs `[permissions.agents]`. The user confirms each start in a dialog
     * and can select another harness, model or definition and fewer `mcps`. The answer has only the id.
     * A cancel is a `PermissionError` with `permission` `dialog`. Four at one time, and 20 starts in an
     * hour.
     * @since 0.5
     */
    start(options: {
      prompt: string;
      /** `chat` is the default: a tab that the user sees and that stays. `headless` has no tab and ends with the space. */
      kind?: "chat" | "headless";
      /** Without it the current one. */
      project?: string;
      /** One of `definitions` of the manifest. */
      definition?: string;
      harness?: string;
      model?: string;
      /** Some of `mcps` of the manifest. */
      mcps?: string[];
      name?: string;
    }): Promise<AgentRun>;
  };

  /**
   * An agent that the space started.
   * @since 0.5
   */
  interface AgentRun {
    readonly agent: string;
    send(text: string): Promise<void>;
    cancel(): Promise<void>;
    stop(): Promise<void>;
    /** What it says, what it does, and the end of each turn. */
    on(name: "text", fn: (text: string) => void): Off;
    on(name: "activity", fn: (activity: AgentActivity) => void): Off;
    on(name: "end", fn: (end: { text: string; ok: boolean; reason?: string }) => void): Off;
    /** The end of the first turn, with its last text. */
    readonly done: Promise<{ text: string; ok: boolean; reason?: string }>;
  }

  /**
   * `granted`: at least one row of the scope is allowed. `denied`: the user said no to each row.
   * `not-asked`: `space.toml` does not ask for it. `off`: the user turned the scope off in the
   * settings of Kubiq, for all spaces or for this one. A name that this Kubiq does not know is `off`.
   * @since 0.4
   */
  type ScopeState = "granted" | "denied" | "not-asked" | "off";
  /**
   * The names of the scopes: `http`, `web`, `web-live`, `fs-read`, `fs-write`, `proc`, `proc-stream`,
   * `projects`, `projects-all`, `tasks-read`, `tasks-write`, `agents-read`, `clipboard`. Since 0.5
   * also `fs-pick`, `connections`, `connections-write`, `secrets`, `agents-message`, `agents-start`,
   * `agents-headless`, `shell`, `tools-read`, `tools-write`. Since 0.6 also `oidc`
   * and `channel`. Since 0.9 also `web-gl`.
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
  /**
   * The error of the codes `denied` and `not-granted`. `permission` is `fs`, `http`, `proc` or `kubiq`,
   * and since 0.5 also `pick`, `connections`, `secrets`, `agents`, `shell`, `tools`, since 0.6 also
   * `oidc` and `channel`, or `dialog` for a dialog of Kubiq that the user cancelled. After three cancels in a row in one minute, each dialog of
   * the space is refused for one minute.
   */
  export class PermissionError extends Error {
    readonly permission: string;
    readonly code: "denied" | "not-granted";
  }

  /** A binding to the surface's data model, for any A2UI property. */
  export function bind(pointer: string): any;
  /** Join many surface updates into one message to the interface. */
  export function batch(fn: () => void): void;
}
