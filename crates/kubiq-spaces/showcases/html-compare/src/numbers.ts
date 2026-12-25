// What the two pages report, and the table that compares them. No `kubiq` import.

export type Side = "live" | "picture";
export interface Report {
  fps: number[]; slowest: number | null;
  paint: { median: number; worst: number; count: number } | null;
  trip: { median: number; worst: number; count: number } | null;
  keys: number; composed: number; moves: number | null;
}
export const KEEP = 40;
export const blank = (): Report => ({ fps: [], slowest: null, paint: null, trip: null, keys: 0, composed: 0, moves: null });

export interface Row { key: string; measure: string; live: string; picture: string; better: { text: string; tone: "success" | "muted" }; how: string }

const ms = (n: number | undefined | null) => (n === undefined || n === null ? null : `${n < 10 ? n.toFixed(1) : Math.round(n)} ms`);
const lastOf = (list: number[]) => list[list.length - 1];

/** `less` is true when a small number is good. A gap under a fifth is no gap: two equal pages differ by that much. */
function row(key: string, measure: string, how: string, a: number | null | undefined, b: number | null | undefined, show: (n: number) => string, less: boolean): Row {
  const both = typeof a === "number" && typeof b === "number";
  const gap = both ? Math.abs(a - b) / Math.max(a, b, 0.001) : 0;
  const live = both && (less ? a < b : a > b);
  return {
    key, measure, how,
    live: typeof a === "number" ? show(a) : "–", picture: typeof b === "number" ? show(b) : "–",
    better: !both ? { text: "–", tone: "muted" } : gap < 0.2 ? { text: "Equal", tone: "muted" } : { text: live ? "Live" : "Picture", tone: "success" },
  };
}

export function compare(live: Report, picture: Report): Row[] {
  const time = (n: number) => ms(n)!;
  return [
    row("fps", "Frame rate", "Runs by itself", lastOf(live.fps), lastOf(picture.fps), (n) => `${n} fps`, false),
    row("slowest", "Slowest frame", "In the last second", live.slowest, picture.slowest, time, true),
    row("paint", "Click to paint", "Click the button", live.paint?.median, picture.paint?.median, time, true),
    row("trip", "Round trip", "Median of 40 calls", live.trip?.median, picture.trip?.median, time, true),
    row("worst", "Worst round trip", "Of the same calls", live.trip?.worst, picture.trip?.worst, time, true),
    row("moves", "Drag moves", "Drag the card", live.moves, picture.moves, (n) => String(n), false),
  ];
}
