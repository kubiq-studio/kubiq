/**
 * What a page of a space sees: `window.space`. A page has no `kubiq` module, no file and no
 * process. It speaks with the script that opened it (`ui.html` in kubiq.d.ts), and it reaches the
 * network only where `[web]` of space.toml says so.
 *
 * The page also has the tokens of the theme as CSS variables: `var(--kubiq-accent)`.
 */
type SpaceJson = null | boolean | number | string | SpaceJson[] | { [key: string]: SpaceJson };

interface SpaceTheme {
  readonly dark: boolean;
  /** Token name to `#rrggbb`, for a chart library that takes no CSS variable. */
  readonly tokens: Readonly<Record<string, string>>;
}

interface SpacePage<Data = any> {
  /** The `data` option of `ui.html`. */
  readonly data: Data;
  readonly theme: SpaceTheme;
  /**
   * Hear an event of the script: `surface.emit(name, data)` there. Events that came before the
   * first listener of their name are kept and given to it (the last 256).
   */
  on(name: string, fn: (data: any) => void): () => void;
  /** Send an event to the script: `surface.on(name, fn)` there. Throws when 10 000 messages wait. */
  emit(name: string, data?: unknown): void;
  /** Call a function of the script: `surface.expose(name, fn)` there. */
  call<T = any>(name: string, ...args: unknown[]): Promise<T>;
  onTheme(fn: (theme: SpaceTheme) => void): () => void;
}

declare const space: SpacePage;
interface Window {
  readonly space: SpacePage;
}
