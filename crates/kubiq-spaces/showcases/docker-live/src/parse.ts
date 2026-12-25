// From the text of the `docker` program to the model. No `kubiq` import.

import { DockerProblem, type Container, type Health, type Image, type LogLine, type State, type Usage, type Why } from "./model";

/** `--format json` writes one object on each line. Docker before version 23 writes the word `json`. */
export function rows(text: string): Array<Record<string, string>> {
  return text.split("\n").map((l) => l.trim()).filter(Boolean).map((line) => {
    if (line === "json") throw new DockerProblem("old", "This Docker does not know `--format json`.");
    try {
      return JSON.parse(line);
    } catch {
      throw new DockerProblem("failed", `Docker wrote a line that is not JSON: ${line.slice(0, 120)}`);
    }
  });
}

const UNITS: Record<string, number> = {
  B: 1, kB: 1e3, KB: 1e3, MB: 1e6, GB: 1e9, TB: 1e12, KiB: 1024, MiB: 1024 ** 2, GiB: 1024 ** 3, TiB: 1024 ** 4,
};
/** `7.66GiB` or `1.2kB`. Docker writes `--` for a container that has just stopped. */
export function size(text: string | undefined): number {
  const m = /^([\d.]+)\s*([kKMGT]?i?B)$/.exec((text ?? "").trim());
  return m ? Number(m[1]) * (UNITS[m[2]!] ?? 1) : 0;
}
const pair = (text = ""): [number, number] => { const [a, b] = text.split(" / "); return [size(a), size(b)]; };
const number = (text = ""): number => Number.parseFloat(text) || 0;

/** `a=b,c=d`. A value can hold a comma, so a part with no `=` belongs to the one before it. */
export function labels(text = ""): Record<string, string> {
  const out: Record<string, string> = {};
  let last = "";
  for (const part of text.split(",")) {
    const cut = part.indexOf("=");
    if (cut > 0) { last = part.slice(0, cut); out[last] = part.slice(cut + 1); } else if (last) out[last] += `,${part}`;
  }
  return out;
}

/** `0.0.0.0:80->80/tcp, [::]:80->80/tcp` gives one `80 → 80/tcp`. */
export function ports(text = ""): string[] {
  const all = text.split(", ").filter(Boolean).map((p) => {
    const m = /^(?:.*:)?([\d-]+)->(.+)$/.exec(p);
    return m ? `${m[1]} → ${m[2]}` : p;
  });
  return [...new Set(all)];
}

export function container(r: Record<string, string>): Container {
  const status = r.Status ?? "";
  const tag = labels(r.Labels);
  const health = /\((healthy|unhealthy|health: starting)\)/.exec(status)?.[1];
  const list = (text = "") => text.split(",").map((s) => s.trim()).filter(Boolean);
  return {
    id: r.ID ?? "",
    name: (r.Names ?? "").split(",")[0]!,
    image: r.Image ?? "",
    command: (r.Command ?? "").replace(/^"|"$/g, ""),
    state: (r.State || (status.startsWith("Up") ? "running" : "exited")) as State,
    health: (health === "health: starting" ? "starting" : health ?? null) as Health,
    status,
    exitCode: status.startsWith("Exited") ? number(status.slice(8)) : null,
    ports: ports(r.Ports),
    project: tag["com.docker.compose.project"] ?? null,
    service: tag["com.docker.compose.service"] ?? null,
    networks: list(r.Networks), mounts: list(r.Mounts),
    created: (r.CreatedAt ?? "").slice(0, 16),
  };
}

export const image = (r: Record<string, string>): Image => ({
  id: (r.ID ?? "").replace("sha256:", "").slice(0, 12), repository: r.Repository ?? "", tag: r.Tag ?? "",
  size: size(r.Size), created: (r.CreatedAt ?? "").slice(0, 16), since: r.CreatedSince ?? "",
});

export function usage(r: Record<string, string>): Usage {
  const [memory, memoryLimit] = pair(r.MemUsage), [netIn, netOut] = pair(r.NetIO), [diskRead, diskWrite] = pair(r.BlockIO);
  return { id: r.ID || r.Container || "", cpu: number(r.CPUPerc), memory, memoryLimit, netIn, netOut, diskRead, diskWrite, pids: number(r.PIDs) };
}

/** Docker writes UTC. The log shows the time of this machine. */
function clock(stamp: string): string {
  const at = new Date(`${stamp.slice(0, 19)}Z`);
  if (Number.isNaN(at.getTime())) return stamp.slice(11, 19);
  return [at.getHours(), at.getMinutes(), at.getSeconds()].map((n) => String(n).padStart(2, "0")).join(":");
}

const LEVEL = /\b(error|err|fatal|panic|warn|warning|info|notice|log|debug)\b/i;
/** One line of `docker logs --timestamps`. */
export function logLine(line: string): LogLine {
  const cut = line.indexOf(" ");
  const stamp = cut > 0 ? line.slice(0, cut) : line;
  // The colour codes of a terminal mean nothing here.
  const text = (cut > 0 ? line.slice(cut + 1) : "").replace(/\x1b\[[0-9;]*m/g, "").trimEnd();
  const word = LEVEL.exec(text.slice(0, 90))?.[1]?.toLowerCase();
  const level = !word ? undefined
    : /^(err|fatal|panic)/.test(word) ? "error" as const
    : word.startsWith("warn") ? "warn" as const
    : word === "debug" ? "debug" as const : "info" as const;
  return { stamp, time: clock(stamp), level, text };
}

/** What went wrong, from the words of Docker. Its exit code is 1 for everything. */
export function problem(text: string): DockerProblem {
  const why: Why =
    /permission denied/i.test(text) ? "refused"
    : /cannot connect to the docker daemon|is the docker daemon running|failed to connect to the docker api|error during connect/i.test(text) ? "stopped"
    : "failed";
  return new DockerProblem(why, text.trim().split("\n")[0] || "Docker gave no reason.");
}
