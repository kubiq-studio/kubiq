// How a number or a time reads. Pure.

/** `0d 02:05`, `6d 05h` or `41d`. The days lead. */
export function age(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  const two = (n: number) => String(n).padStart(2, "0");
  const days = Math.floor(s / 86400);
  const hours = Math.floor((s % 86400) / 3600);
  if (days >= 10) return `${days}d`;
  if (days >= 1) return `${days}d ${two(hours)}h`;
  return `0d ${two(hours)}:${two(Math.floor((s % 3600) / 60))}`;
}

export function cpu(millis: number): string {
  return millis >= 1000 ? `${(millis / 1000).toFixed(2)} cores` : `${Math.round(millis)}m`;
}

export function mem(mib: number): string {
  return mib >= 1024 ? `${(mib / 1024).toFixed(1)} GiB` : `${Math.round(mib)} MiB`;
}

export const percent = (part: number, whole: number) => (whole > 0 ? Math.round((part / whole) * 100) : 0);

/** How long ago, short: `12s`, `4m`, `2h`. */
export function since(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  return s < 60 ? `${s}s` : s < 3600 ? `${Math.floor(s / 60)}m` : `${Math.floor(s / 3600)}h`;
}
