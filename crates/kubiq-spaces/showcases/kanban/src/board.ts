// The board model: cards, moves, edits, filter and history. No `kubiq` import.

export type LaneId = "backlog" | "ready" | "doing" | "review" | "done";
export type Priority = "highest" | "high" | "medium" | "low";

export const LANES: ReadonlyArray<{ id: LaneId; title: string; limit: number | null }> = [
  { id: "backlog", title: "Backlog", limit: null },
  { id: "ready", title: "Ready", limit: 5 },
  { id: "doing", title: "In progress", limit: 4 },
  { id: "review", title: "Review", limit: 3 },
  { id: "done", title: "Done", limit: null },
];

export interface Card {
  key: string;
  title: string;
  lane: LaneId;
  epic: string;
  priority: Priority;
  assignee: string;
  labels: string[];
  subtasks: number;
  done: number;
  notes: string;
}

/** The order of `cards` is the order inside each lane. */
export interface Board { cards: Card[]; next: number }

export interface Step { board: Board; label: string }
export interface History { present: Board; past: Step[]; future: Step[] }

const DEPTH = 30;

export const start = (board: Board): History => ({ present: board, past: [], future: [] });

export function commit(h: History, next: Board, label: string): History {
  if (next === h.present) return h;
  return { present: next, past: [...h.past, { board: h.present, label }].slice(-DEPTH), future: [] };
}

export function undo(h: History): History {
  const step = h.past.at(-1);
  if (!step) return h;
  return {
    present: step.board,
    past: h.past.slice(0, -1),
    future: [...h.future, { board: h.present, label: step.label }],
  };
}

export function redo(h: History): History {
  const step = h.future.at(-1);
  if (!step) return h;
  return {
    present: step.board,
    past: [...h.past, { board: h.present, label: step.label }],
    future: h.future.slice(0, -1),
  };
}

/**
 * Put a card in a lane (and an epic), before the card `before`. With no `before` it goes to the
 * end. Returns the same board when nothing changes.
 */
export function move(board: Board, key: string, lane: LaneId, epic: string, before: string | null): Board {
  const card = board.cards.find((c) => c.key === key);
  if (!card) return board;
  const rest = board.cards.filter((c) => c.key !== key);
  const at = before === null ? -1 : rest.findIndex((c) => c.key === before);
  rest.splice(at < 0 ? rest.length : at, 0, { ...card, lane, epic });
  const same = card.lane === lane && card.epic === epic && cellOrder(board.cards, card) === cellOrder(rest, card);
  return same ? board : { ...board, cards: rest };
}

const cellOrder = (cards: Card[], of: Card): string =>
  cards.filter((c) => c.lane === of.lane).map((c) => c.key).join(" ");

export function update(board: Board, key: string, patch: Partial<Omit<Card, "key">>): Board {
  const card = board.cards.find((c) => c.key === key);
  if (!card) return board;
  const next = { ...card, ...patch };
  next.done = Math.max(0, Math.min(next.done, next.subtasks));
  if (JSON.stringify(next) === JSON.stringify(card)) return board;
  // A card that changes lane goes to the end of the new lane.
  if (next.lane !== card.lane) {
    return { ...board, cards: [...board.cards.filter((c) => c.key !== key), next] };
  }
  return { ...board, cards: board.cards.map((c) => (c.key === key ? next : c)) };
}

export function add(board: Board, title: string, epic: string): { board: Board; key: string } {
  const key = `ATL-${board.next}`;
  const card: Card = { key, title, lane: "backlog", epic, priority: "medium", assignee: "", labels: [], subtasks: 0, done: 0, notes: "" };
  return { key, board: { cards: [card, ...board.cards], next: board.next + 1 } };
}

export function remove(board: Board, key: string): Board {
  if (!board.cards.some((c) => c.key === key)) return board;
  return { ...board, cards: board.cards.filter((c) => c.key !== key) };
}

export interface Filter { text: string; assignee: string; priority: string }

export function matches(card: Card, f: Filter, epicName: string): boolean {
  if (f.assignee !== "all" && card.assignee !== f.assignee) return false;
  if (f.priority !== "all" && card.priority !== f.priority) return false;
  const q = f.text.trim().toLowerCase();
  if (!q) return true;
  return [card.key, card.title, epicName, ...card.labels].some((s) => s.toLowerCase().includes(q));
}

export interface LaneCount { id: LaneId; count: number; limit: number | null; over: number }

export function counts(board: Board): LaneCount[] {
  return LANES.map((l) => {
    const count = board.cards.filter((c) => c.lane === l.id).length;
    return { id: l.id, count, limit: l.limit, over: l.limit === null ? 0 : Math.max(0, count - l.limit) };
  });
}
