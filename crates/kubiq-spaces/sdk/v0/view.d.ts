/**
 * What an NSH view of a space sees of Kubiq: the module `kubiq/nsh`. A view has no `kubiq` module, no
 * file, no process and no network. It speaks with the program that opened it (`ui.nsh` in kubiq.d.ts).
 * All else comes from `nsh` and `nsh/base`: https://nsh.dev/llms.txt
 */
declare module "kubiq/nsh" {
  /**
   * The program that opened the view.
   * @since 0.7
   */
  export const space: {
    /** The `data` option of `ui.nsh`. */
    readonly data: any;
    /**
     * Hear an event of the program: `surface.emit(name, data)` there. Events that came before the
     * first listener of their name are kept and given to it (the last 256).
     */
    on(name: string, fn: (data: any) => void): () => void;
    /** Send an event to the program: `surface.on(name, fn)` there. */
    emit(name: string, data?: unknown): void;
    /** Call a function of the program: `surface.expose(name, fn)` there. */
    call<T = any>(name: string, ...args: unknown[]): Promise<T>;
  };
}

/**
 * The controls of Kubiq for an NSH view: square, with a coloured edge on the left. They follow the theme.
 * `class` and `style` add to the look, for example a margin or a width.
 */
declare module "kubiq/nsh/kit" {
  /** @since 0.8 */
  export type Tone = "neutral" | "accent" | "success" | "warning" | "danger" | "info";
  /** @since 0.8 */
  export interface Look { class?: string; style?: object; children?: any }
  /**
   * The root of a view: the ground, the text colour and the text size of Kubiq. A `Text` in it needs no class.
   * @since 0.8
   */
  export function Panel(props: Look): any;
  /**
   * A surface with an edge in the colour of `tone`. With `onPress` it is a button.
   * @since 0.8
   */
  export function Card(props: Look & { tone?: Tone; selected?: boolean; onPress?: () => void }): any;
  /**
   * A button. The default of `variant` is `secondary`. A view has one `primary` at most.
   * @since 0.8
   */
  export function Button(props: Look & {
    variant?: "primary" | "secondary" | "ghost" | "danger";
    disabled?: boolean;
    onPress?: () => void;
  }): any;
  /**
   * A row of options with one selected.
   * @since 0.8
   */
  export function Choice(props: Look & {
    options: { value: string; label?: string }[];
    value: string;
    onChange?: (value: string) => void;
  }): any;
  /**
   * A text input on one line. The bottom edge lights while it has the keyboard.
   * @since 0.8
   */
  export function Field(props: Look & {
    value: string;
    onChange?: (value: string) => void;
    onSubmit?: () => void;
    placeholder?: string;
    masked?: boolean;
    tone?: Tone;
  }): any;
  /**
   * A state: a dot in the colour of `tone`, and the word for it.
   * @since 0.8
   */
  export function Chip(props: Look & { label: string; tone?: Tone }): any;
  /**
   * The heading of a group, in small capital letters.
   * @since 0.8
   */
  export function Label(props: { text: string; class?: string }): any;
}
