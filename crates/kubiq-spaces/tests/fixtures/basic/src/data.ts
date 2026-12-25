export interface Item { id: string; label: string }

export function rows(n: number): Item[] {
  return Array.from({ length: n }, (_, i) => ({ id: `r${i}`, label: `Row ${i}` }));
}
