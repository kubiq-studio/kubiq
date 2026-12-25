// The sample sprint. Invented, and the same on each run. No `kubiq` import.

import type { Board, Card, LaneId, Priority } from "./board";

export const EPICS = [
  { id: "checkout", name: "Checkout", tone: "chart-1" },
  { id: "search", name: "Search", tone: "chart-4" },
  { id: "platform", name: "Platform", tone: "chart-3" },
] as const;

export const PEOPLE = [
  { id: "ana", name: "Ana" },
  { id: "bo", name: "Bo" },
  { id: "chidi", name: "Chidi" },
  { id: "dana", name: "Dana" },
  { id: "emre", name: "Emre" },
];

type Row = [string, LaneId, string, Priority, string, number, number, string, string?];

const ROWS: Row[] = [
  ["Save a basket across devices", "backlog", "checkout", "medium", "", 4, 0, "basket"],
  ["Synonyms for product names", "backlog", "search", "low", "", 0, 0, "relevance"],
  ["Rotate the signing keys", "backlog", "platform", "high", "chidi", 3, 0, "security"],
  ["Gift cards at payment", "backlog", "checkout", "low", "", 5, 0, "payments"],
  ["Index stock per warehouse", "backlog", "search", "medium", "", 2, 0, "indexing"],
  ["Apple Pay on the basket page", "ready", "checkout", "high", "ana", 4, 0, "payments,mobile", "Sandbox merchant id is in the vault."],
  ["Show why a result ranks", "ready", "search", "medium", "dana", 3, 0, "relevance"],
  ["Alert on queue lag", "ready", "platform", "medium", "emre", 2, 0, "alerting"],
  ["Autocomplete under 80 ms", "ready", "search", "high", "bo", 3, 0, "speed"],
  ["3-D Secure retry loses the basket", "doing", "checkout", "highest", "ana", 5, 3, "bug,payments", "Happens when the bank page takes more than 5 min."],
  ["Move search to the new cluster", "doing", "search", "high", "bo", 6, 2, "migration"],
  ["Blue-green deploys for the API", "doing", "platform", "high", "emre", 4, 3, "deploy"],
  ["VAT by delivery country", "doing", "checkout", "medium", "chidi", 3, 1, "tax"],
  ["Typo tolerance for SKUs", "doing", "search", "medium", "dana", 2, 1, "relevance"],
  ["Refund flow in the back office", "review", "checkout", "high", "chidi", 4, 4, "payments"],
  ["Trace ids in every log line", "review", "platform", "medium", "emre", 3, 3, "observability"],
  ["Filters keep state on back", "review", "search", "low", "dana", 2, 2, "frontend"],
  ["One-page address form", "done", "checkout", "medium", "ana", 3, 3, "frontend"],
  ["Nightly database restore test", "done", "platform", "high", "emre", 2, 2, "backup"],
  ["Zero-result search report", "done", "search", "low", "bo", 0, 0, "analytics"],
  ["Card errors in plain words", "done", "checkout", "low", "ana", 2, 2, "content"],
];

export function seed(): Board {
  const cards: Card[] = ROWS.map(([title, lane, epic, priority, assignee, subtasks, done, labels, notes], i) => ({
    key: `ATL-${101 + i}`, title, lane, epic, priority, assignee, subtasks, done,
    labels: labels.split(","), notes: notes ?? "",
  }));
  return { cards, next: 101 + cards.length };
}
