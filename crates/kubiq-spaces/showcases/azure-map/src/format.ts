// Numbers as text. Pure: no `kubiq` import.

export const usd = (n: number): string =>
  n >= 10000 ? `$${(n / 1000).toFixed(1)}k` : n >= 100 ? `$${Math.round(n).toLocaleString("en-US")}` : `$${n.toFixed(2)}`;

export const count = (n: number): string => (n >= 10000 ? `${(n / 1000).toFixed(1)}k` : n >= 1000 ? `${(n / 1000).toFixed(2)}k` : String(Math.round(n)));

export const ms = (n: number): string => (n >= 100 ? `${Math.round(n)} ms` : `${n.toFixed(1)} ms`);

export const percent = (n: number): string => `${n >= 10 ? Math.round(n) : n.toFixed(1)} %`;
