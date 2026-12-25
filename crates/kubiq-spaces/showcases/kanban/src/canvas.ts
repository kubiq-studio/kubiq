// Draws the board model on the canvas: lanes, or swimlanes by epic, and one node for each card.

import { ui, type CanvasNode, type Tone } from "kubiq";
import { LANES, counts, type Board, type Card, type LaneId, type Priority } from "./board";
import { EPICS, PEOPLE } from "./data";

export const PRIORITY: Record<Priority, { name: string; tone: Tone; icon: string }> = {
  highest: { name: "Highest", tone: "danger", icon: "chevrons-up" },
  high: { name: "High", tone: "warning", icon: "chevron-up" },
  medium: { name: "Medium", tone: "info", icon: "equal" },
  low: { name: "Low", tone: "muted", icon: "chevron-down" },
};

export const epicOf = (id: string) => EPICS.find((e) => e.id === id) ?? EPICS[0];
export const personName = (id: string) => PEOPLE.find((p) => p.id === id)?.name ?? "Unassigned";

const LANE_W = 204;
const LANE_GAP = 10;
const PAD = 8;
const GAP = 8;
const CARD_H = 104;
const HEAD = 48;

export const surface = ui.canvas("lanes", { controls: true });

/** The canvas id of the place that holds cards of one lane, and of one epic with swimlanes. */
export const cellId = (lane: LaneId, epic: string | null) => (epic === null ? `lane:${lane}` : `cell:${epic}:${lane}`);

export function cellOf(id: string): { lane: LaneId; epic: string | null } | null {
  const [kind, a, b] = id.split(":");
  if (kind === "lane") return { lane: a as LaneId, epic: null };
  if (kind === "cell") return { lane: b as LaneId, epic: a! };
  return null;
}

function cardNode(c: Card, swim: boolean): CanvasNode {
  const badges: { text: string; tone?: Tone }[] = [];
  if (!swim) badges.push({ text: epicOf(c.epic).name, tone: epicOf(c.epic).tone });
  badges.push({ text: c.assignee ? personName(c.assignee) : "no owner", tone: c.assignee ? "default" : "muted" });
  if (c.subtasks) badges.push({ text: `${c.done}/${c.subtasks}`, tone: c.done === c.subtasks ? "success" : "muted" });
  return {
    id: c.key,
    group: cellId(c.lane, swim ? c.epic : null),
    title: c.key,
    text: c.title,
    icon: PRIORITY[c.priority].icon,
    tone: PRIORITY[c.priority].tone,
    badges,
    progress: c.subtasks ? c.done / c.subtasks : null,
    w: LANE_W - 2 * PAD,
    h: CARD_H,
  } as CanvasNode;
}

const x = (i: number) => i * (LANE_W + LANE_GAP);
const stack = (n: number) => (n ? n * (CARD_H + GAP) - GAP : CARD_H);

function laneHead(board: Board, i: number, id: string, h: number, accepts: boolean): void {
  const lane = LANES[i]!;
  const n = counts(board)[i]!;
  const tone: Tone = n.over ? "warning" : ({ backlog: "muted", ready: "info", doing: "accent", review: "chart-3", done: "success" } as const)[lane.id];
  surface.group({
    id, title: lane.title, x: x(i), y: 0, w: LANE_W, h, layout: "column", solid: true, pad: PAD, gap: GAP,
    locked: true, accepts, tone,
    subtitle: n.over ? `${n.over} over the limit of ${lane.limit}` : lane.limit === null ? "no limit" : `limit ${lane.limit}`,
    badges: [{ text: lane.limit === null ? String(n.count) : `${n.count} / ${lane.limit}`, tone: n.over ? "warning" : "muted" }],
  });
}

/** Bring the canvas up to date. `visible` are the cards that pass the filter, in board order. */
export function draw(board: Board, visible: Card[], swim: boolean): void {
  const groups = new Set<string>();
  if (!swim) {
    const tallest = Math.max(...LANES.map((l) => visible.filter((c) => c.lane === l.id).length), 5);
    LANES.forEach((l, i) => {
      const id = cellId(l.id, null);
      groups.add(id);
      laneHead(board, i, id, HEAD + stack(tallest) + 2 * PAD, true);
    });
  } else {
    LANES.forEach((l, i) => {
      groups.add(`head:${l.id}`);
      laneHead(board, i, `head:${l.id}`, HEAD, false);
    });
    let y = HEAD + 16;
    for (const epic of EPICS) {
      const mine = visible.filter((c) => c.epic === epic.id);
      const rows = Math.max(1, ...LANES.map((l) => mine.filter((c) => c.lane === l.id).length));
      const h = stack(rows) + 2 * PAD;
      const fence = `epic:${epic.id}`;
      groups.add(fence);
      const all = board.cards.filter((c) => c.epic === epic.id);
      surface.group({
        id: fence, title: epic.name, tone: epic.tone, accepts: false, locked: true, pad: 0,
        subtitle: `${all.filter((c) => c.lane === "done").length} of ${all.length} done`,
      });
      LANES.forEach((l, i) => {
        const id = cellId(l.id, epic.id);
        groups.add(id);
        surface.group({ id, group: fence, x: x(i), y: y + 20, w: LANE_W, h, layout: "column", solid: true, pad: PAD, gap: GAP, locked: true, tone: "muted" });
      });
      y += h + 20 + 14;
    }
  }

  const keys = new Set(visible.map((c) => c.key));
  const stale = [
    ...surface.nodes.filter((n) => !keys.has(n.id)).map((n) => n.id),
    ...surface.groups.filter((g) => !groups.has(g.id)).map((g) => g.id),
  ];
  if (stale.length) surface.remove(...stale);
  for (const c of visible) surface.node(cardNode(c, swim));
  surface.order(visible.map((c) => c.key));
}
