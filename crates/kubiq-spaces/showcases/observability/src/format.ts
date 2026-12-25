const two = (n: number) => String(n).padStart(2, "0");

/** `14:32` or `14:32:05`, from seconds since a midnight. */
export function clock(t: number, seconds = false): string {
  const s = ((Math.round(t) % 86400) + 86400) % 86400;
  const text = `${two(Math.floor(s / 3600))}:${two(Math.floor((s % 3600) / 60))}`;
  return seconds ? `${text}:${two(s % 60)}` : text;
}

/** How long, short: `40s`, `6m`, `3h`. */
export function span(seconds: number): string {
  const s = Math.max(0, Math.round(seconds));
  return s < 60 ? `${s}s` : s < 3600 ? `${Math.round(s / 60)}m` : `${Math.round(s / 3600)}h`;
}

export const round = (v: number, digits = 0): number => Math.round(v * 10 ** digits) / 10 ** digits;
export const ms = (v: number): string => `${Math.round(v)} ms`;
export const percent = (ratio: number): string => `${(ratio * 100).toFixed(2)}%`;
