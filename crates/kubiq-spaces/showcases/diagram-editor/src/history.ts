// The undo stack. Pure: no `kubiq` import. It keeps whole values, so the value must be one that
// is never changed in place (the edits of `model.ts` keep that rule).

export interface Entry<T> { value: T; label: string }

export interface History<T> {
  past: Entry<T>[];
  present: T;
  future: Entry<T>[];
  /** The key and the time of the last push, for joining a run of small edits into one step. */
  run: { key: string; at: number } | null;
  limit: number;
}

export function start<T>(present: T, limit = 200): History<T> {
  return { past: [], present, future: [], run: null, limit };
}

/**
 * Record a new value. `label` names the edit that made it ("Move", "Change label").
 *
 * `run` joins this edit to the one before when both have the same key and are close in time: the
 * letters of a word in a field are one step. The caller gives the clock, so this file needs none.
 */
export function push<T>(h: History<T>, value: T, label: string, run?: { key: string; at: number; within?: number }): History<T> {
  if (value === h.present) return h;
  const joined = run && h.run && h.run.key === run.key && run.at - h.run.at <= (run.within ?? 800) && h.past.length > 0;
  const past = joined ? h.past : [...h.past, { value: h.present, label }].slice(-h.limit);
  return { ...h, past, present: value, future: [], run: run ? { key: run.key, at: run.at } : null };
}

export const canUndo = <T>(h: History<T>) => h.past.length > 0;
export const canRedo = <T>(h: History<T>) => h.future.length > 0;
/** The name of the edit that `undo` would take back. */
export const undoLabel = <T>(h: History<T>) => h.past.at(-1)?.label ?? null;
export const redoLabel = <T>(h: History<T>) => h.future.at(-1)?.label ?? null;

export function undo<T>(h: History<T>): History<T> {
  const last = h.past.at(-1);
  if (!last) return h;
  return { ...h, past: h.past.slice(0, -1), present: last.value, future: [...h.future, { value: h.present, label: last.label }], run: null };
}

export function redo<T>(h: History<T>): History<T> {
  const last = h.future.at(-1);
  if (!last) return h;
  return { ...h, past: [...h.past, { value: h.present, label: last.label }], present: last.value, future: h.future.slice(0, -1), run: null };
}
