// Where the cards go: the tidy arrangement. Positions only, no `kubiq` import.

import type { Agent } from "./sim";

export const CARD = { w: 264, h: 112, gapY: 36, pad: 22, gapX: 28 };
export const SUB = { w: 244, h: 104, drop: 16, gap: 12, indent: 20 };

export interface At { x: number; y: number }

/** The row of agents with no task on top, then one column for each task, in task order. */
export function tidy(agents: Agent[], tasks: { id: string }[]): Map<string, At> {
  const places = new Map<string, At>();
  const column = CARD.w + 2 * CARD.pad + CARD.gapX;
  const held = tasks.filter((t) => agents.some((a) => a.task === t.id));
  const width = Math.max(1, held.length) * column - CARD.gapX;
  const loose = agents.filter((a) => a.task === null && !a.delegate);
  const row = loose.length * (CARD.w + CARD.gapX) - CARD.gapX;
  loose.forEach((a, i) => places.set(a.id, { x: (width - row) / 2 + i * (CARD.w + CARD.gapX), y: 0 }));
  const top = loose.length ? CARD.h + 100 : 0;
  held.forEach((task, i) => {
    const x = i * column + CARD.pad;
    let y = top;
    for (const a of agents.filter((a) => a.task === task.id && !a.delegate)) {
      places.set(a.id, { x, y });
      y += CARD.h;
      agents.filter((d) => d.delegate && d.by === a.id).forEach((d, n) => {
        y += n ? SUB.gap : SUB.drop;
        places.set(d.id, { x: x + SUB.indent, y });
        y += SUB.h;
      });
      y += CARD.gapY;
    }
  });
  return places;
}

/** The place for a card that came after the last arrangement: under the last one of its task. */
export function place(agent: Agent, agents: Agent[], places: Map<string, At>): At {
  const height = (a: Agent) => (a.delegate ? SUB.h : CARD.h);
  const mates = agents.filter((a) => a.id !== agent.id && a.task === agent.task && places.has(a.id));
  if (!mates.length) return tidy(agents, [...new Set(agents.map((a) => a.task))].filter(Boolean).map((id) => ({ id: id! }))).get(agent.id) ?? { x: 0, y: 0 };
  const lowest = mates.reduce((a, b) => (places.get(a.id)!.y + height(a) > places.get(b.id)!.y + height(b) ? a : b));
  const above = places.get(lowest.id)!;
  const x = above.x - (lowest.delegate ? SUB.indent : 0) + (agent.delegate ? SUB.indent : 0);
  return { x, y: above.y + height(lowest) + (agent.delegate ? SUB.gap : CARD.gapY) };
}
