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
