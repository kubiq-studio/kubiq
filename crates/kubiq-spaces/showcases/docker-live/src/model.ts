// What the interface draws, whatever the source is. No `kubiq` import.

export type State = "running" | "exited" | "created" | "paused" | "restarting" | "removing" | "dead";
export type Health = "healthy" | "unhealthy" | "starting" | null;

export interface Container {
  id: string; name: string; image: string; command: string;
  state: State; health: Health;
  /** The text of Docker: `Up 3 hours (healthy)`. */
  status: string;
  exitCode: number | null;
  ports: string[];
  project: string | null; service: string | null;
  networks: string[]; mounts: string[];
  created: string;
}

export interface Image { id: string; repository: string; tag: string; size: number; created: string; since: string }

export interface Usage {
  id: string;
  /** CPU in percent of one core. Memory, network and disk in bytes, from the start of the container. */
  cpu: number; memory: number; memoryLimit: number;
  netIn: number; netOut: number; diskRead: number; diskWrite: number; pids: number;
}

/** `stamp` has the full time. It puts the lines of the two streams in one order. */
export interface LogLine { stamp: string; time: string; level?: "debug" | "info" | "warn" | "error"; text: string }
export type Verb = "start" | "stop" | "restart";

/** The real Docker or the sample. */
export interface Source {
  readonly kind: "docker" | "sample";
  /** `Docker 28.3.0, linux/amd64`. Throws a `DockerProblem`. */
  open(): Promise<string>;
  containers(): Promise<Container[]>;
  images(): Promise<Image[]>;
  usage(): Promise<Usage[]>;
  /**
   * The last lines of a log, then each new one, until `stop` is called or the container ends.
   * `done` rejects with a `DockerProblem`.
   */
  follow(id: string, lines: number, more: (lines: LogLine[]) => void): { stop(): void; done: Promise<void> };
  act(verb: Verb, id: string): Promise<void>;
}

export type Why = "missing" | "stopped" | "refused" | "denied" | "old" | "failed";
export class DockerProblem extends Error {
  constructor(readonly why: Why, message: string) { super(message); }
}

/** `3.4 GB`, as Docker writes sizes of images: powers of 1000. */
export function bytes(n: number, digits = 1): string {
  const units = ["B", "kB", "MB", "GB", "TB"];
  let i = 0;
  while (n >= 1000 && i < units.length - 1) { n /= 1000; i += 1; }
  return `${i === 0 ? Math.round(n) : n >= 100 ? Math.round(n) : +n.toFixed(digits)} ${units[i]}`;
}
