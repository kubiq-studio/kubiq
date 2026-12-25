// A simulated order platform. Each number is a function of time, so two runs are the same. Pure.

export type Health = "success" | "warning" | "danger";
export interface Service { id: string; team: string; icon: string; x: number; y: number; ms: number; pods: number; about: string }
export interface Link { id: string; from: string; to: string; rate: number }

/** `x` is the column and `y` the row, for the board and for the page. */
export const SERVICES: Service[] = [
  { id: "web", team: "Shop", icon: "globe", x: 0, y: 0, ms: 42, pods: 6, about: "The shop in the browser" },
  { id: "mobile", team: "Shop", icon: "smartphone", x: 0, y: 2, ms: 38, pods: 4, about: "The interface for the phone apps" },
  { id: "gateway", team: "Platform", icon: "waypoints", x: 1, y: 1, ms: 9, pods: 8, about: "One door for all requests" },
  { id: "orders", team: "Orders", icon: "shopping-cart", x: 2, y: 0, ms: 64, pods: 10, about: "Takes and keeps each order" },
  { id: "catalog", team: "Shop", icon: "library", x: 2, y: 2, ms: 21, pods: 5, about: "Products, prices and stock" },
  { id: "billing", team: "Orders", icon: "credit-card", x: 3, y: 0, ms: 118, pods: 4, about: "Charges cards through the bank" },
  { id: "events", team: "Platform", icon: "radio", x: 3, y: 1, ms: 5, pods: 3, about: "The queue between the services" },
  { id: "search", team: "Shop", icon: "search", x: 3, y: 2, ms: 33, pods: 6, about: "Finds products by words" },
  { id: "ledger", team: "Finance", icon: "database", x: 4, y: 0, ms: 12, pods: 2, about: "Each amount, kept for ten years" },
  { id: "mailer", team: "Platform", icon: "mail", x: 4, y: 1, ms: 210, pods: 2, about: "Sends receipts and news" },
];
export const LINKS: Link[] = [
  ["web", "gateway", 620], ["mobile", "gateway", 410], ["gateway", "orders", 230], ["gateway", "catalog", 760], ["catalog", "search", 340],
  ["orders", "billing", 180], ["orders", "events", 230], ["billing", "ledger", 176], ["events", "mailer", 190],
].map(([from, to, rate]) => ({ id: `${from}-${to}`, from: String(from), to: String(to), rate: Number(rate) }));
export const TEAMS = [...new Set(SERVICES.map((s) => s.team))];
export const byId = (id: string): Service => SERVICES.find((s) => s.id === id)!;

function noise(key: string, t: number): number {
  let h = 2166136261;
  for (const c of key) h = Math.imul(h ^ c.charCodeAt(0), 16777619);
  return Math.sin(t / 7 + (h % 97)) * 0.6 + Math.sin(t / 2.3 + (h % 31)) * 0.4;
}
/** The bank is slow from second 20 to second 60 of each 90. */
const slow = (t: number): number => Math.max(0, Math.min(1, ((t % 90) - 14) / 8, (66 - (t % 90)) / 8));

export interface Now { rate: number; ms: number; /** Not rounded, for a line. */ exact: number; errors: number; health: Health }

export function rateOf(link: Link, t: number, load: number): number {
  return Math.round(link.rate * load * (1 + 0.09 * noise(link.id, t)));
}
export function at(id: string, t: number, load: number): Now {
  const s = byId(id);
  const inbound = LINKS.filter((l) => l.to === id);
  const rate = (inbound.length ? inbound : LINKS.filter((l) => l.from === id)).reduce((n, l) => n + rateOf(l, t, load), 0);
  const hit = id === "billing" ? slow(t) : id === "orders" ? slow(t) * 0.4 : 0;
  const crowd = Math.max(0, load - 1.4) * (id === "gateway" ? 2.4 : 1.2);
  const exact = s.ms * (1 + 0.1 * noise(`${id}ms`, t) + hit * 3.4 + crowd);
  const ms = Math.round(exact);
  const errors = Math.max(0, Math.round((0.12 + 0.08 * noise(`${id}e`, t) + hit * 4.2 + crowd * 1.1) * 100) / 100);
  return { rate, ms, exact, errors, health: errors > 3 ? "danger" : errors > 1 || ms > s.ms * 2 ? "warning" : "success" };
}
export const history = (id: string, t: number, load: number, n = 24): number[] => Array.from({ length: n }, (_, i) => at(id, t - n + 1 + i, load).exact);

export const START = 14 * 3600 + 5 * 60;
export function clock(t: number): string {
  const s = START + t;
  return [Math.floor(s / 3600) % 24, Math.floor(s / 60) % 60, s % 60].map((n) => String(n).padStart(2, "0")).join(":");
}
export const WORD: Record<Health, string> = { success: "Healthy", warning: "Slow", danger: "Failing" };
export const worst = (list: Health[]): Health => (list.includes("danger") ? "danger" : list.includes("warning") ? "warning" : "success");
