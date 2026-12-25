// The cast: tasks, agents, delegates and what each one does in turn. No `kubiq` import.

export type State =
  | "queued" | "starting" | "thinking" | "writing" | "tools" | "needsYou" | "idle" | "done" | "failed";

export interface Permission { tool: string; command: string; why: string }
export interface Line { who: "you" | "agent" | "tool"; text: string }

/** One thing an agent does, for `ticks` ticks. `ask` holds until the user answers. */
export interface Act {
  state: State;
  note: string;
  ticks: number;
  say?: string;
  ask?: Permission;
  /** Start the agent with this id. */
  spawn?: string;
}

export interface Seat {
  id: string;
  name: string;
  /** The agent definition, or the type of a delegate. */
  kind: string;
  harness: string;
  model: string;
  task: string | null;
  /** Who started it. */
  by: string | null;
  delegate?: boolean;
  /** The agent is not on the canvas until another one starts it. */
  later?: boolean;
  ctx: number;
  tokens: number;
  log: Line[];
  acts: Act[];
  /** What happens when the user says no. */
  refused?: Act[];
}

export interface Task {
  id: string;
  title: string;
  /** Direct, chain or coordinated. The status, for a live task. */
  shape: string;
  session: string;
  waitsOn?: string;
  /** It waits, whatever the agents say. */
  blocked?: boolean;
}

export const SESSIONS = [
  { id: "release", name: "release-0.9" },
  { id: "canvas", name: "canvas-port" },
];

export const TASKS: Task[] = [
  { id: "t-sign", title: "Sign the archive", shape: "coordinated", session: "release" },
  { id: "t-board", title: "Port the board", shape: "chain", session: "canvas" },
  { id: "t-notes", title: "Write the 0.9 notes", shape: "direct", session: "release", waitsOn: "t-sign" },
];

export const SEATS: Seat[] = [
  {
    id: "lead", name: "Lead", kind: "manager", harness: "claude-code", model: "opus", task: null, by: null,
    ctx: 38, tokens: 214_300,
    log: [
      { who: "you", text: "Ship 0.9. The archive must be signed and the board must use the canvas." },
      { who: "agent", text: "I split the work in three tasks. The notes wait for the signature." },
    ],
    acts: [
      { state: "thinking", note: "Planning the next hand-off", ticks: 4 },
      { state: "tools", note: "Read docs/backlog.md", ticks: 2 },
      { state: "writing", note: "Briefing the verifier", ticks: 2, say: "The notes need a check. I start a verifier.", spawn: "verify" },
      { state: "thinking", note: "Waiting for reports", ticks: 6 },
    ],
  },
  {
    id: "build", name: "Builder", kind: "builder", harness: "claude-code", model: "sonnet", task: "t-sign", by: "lead",
    ctx: 67, tokens: 486_900,
    log: [
      { who: "agent", text: "The archive now carries SHA256SUMS and a detached signature." },
      { who: "tool", text: "cargo test -p signer: 41 passed" },
      { who: "agent", text: "I want to push the branch so that CI can sign a real build." },
    ],
    acts: [
      {
        state: "needsYou", note: "Wants to push a branch", ticks: 1,
        ask: { tool: "Bash", command: "git push origin feat/sign-archive", why: "CI signs a real build from the pushed branch." },
      },
      { state: "tools", note: "git push origin feat/sign-archive", ticks: 3, say: "The branch is up. CI started." },
      { state: "tools", note: "gh run watch", ticks: 4 },
      { state: "writing", note: "Writing the summary", ticks: 3, say: "CI signed the build. The task is complete." },
      { state: "done", note: "Signature verified", ticks: 0 },
    ],
    refused: [
      { state: "thinking", note: "Looking for another way", ticks: 3, say: "I do not push. I sign with a local test key." },
      { state: "tools", note: "just sign --test-key", ticks: 3 },
      { state: "idle", note: "Waiting for you", ticks: 0, say: "The test signature verifies. Push when you are ready." },
    ],
  },
  {
    id: "map", name: "Map the archive code", kind: "Explore", harness: "claude-code", model: "haiku", task: "t-sign", by: "build",
    delegate: true, ctx: 21, tokens: 38_200,
    log: [{ who: "agent", text: "The writer is in package.ts. The reader checks SHA256SUMS first." }],
    acts: [{ state: "done", note: "Found package.ts and manifest.ts", ticks: 0 }],
  },
  {
    id: "tests", name: "Run the signer tests", kind: "test-runner", harness: "claude-code", model: "haiku", task: "t-sign", by: "build",
    delegate: true, ctx: 14, tokens: 12_700,
    log: [{ who: "tool", text: "cargo test -p signer --release" }],
    acts: [
      { state: "tools", note: "cargo test -p signer --release", ticks: 6 },
      { state: "writing", note: "Reporting the result", ticks: 2, say: "All 41 tests pass in release mode." },
      { state: "done", note: "41 passed", ticks: 0 },
    ],
  },
  {
    id: "ui", name: "UI worker", kind: "worker", harness: "gemini-cli", model: "gemini-2.5-pro", task: "t-board", by: "lead",
    ctx: 81, tokens: 902_400,
    log: [
      { who: "agent", text: "Lanes are canvas groups now. Drop order works." },
      { who: "tool", text: "Edit src/ui/board.ts" },
    ],
    acts: [
      { state: "writing", note: "Porting the drag trail", ticks: 3 },
      { state: "tools", note: "just ui", ticks: 3 },
      { state: "thinking", note: "Reading the build output", ticks: 2 },
    ],
  },
  {
    id: "review", name: "Reviewer", kind: "verifier", harness: "codex", model: "gpt-5-codex", task: "t-board", by: "ui",
    ctx: 9, tokens: 21_500,
    log: [{ who: "agent", text: "I wait for the worker to finish the trail." }],
    acts: [{ state: "idle", note: "Waiting for the worker", ticks: 0 }],
  },
  {
    id: "notes", name: "Writer", kind: "analyst", harness: "copilot-cli", model: "gpt-5", task: "t-notes", by: "lead",
    ctx: 33, tokens: 74_800,
    log: [{ who: "agent", text: "I draft the notes from the merged changes." }],
    acts: [
      { state: "thinking", note: "Grouping the changes", ticks: 3 },
      { state: "writing", note: "Drafting the notes", ticks: 5, say: "The draft has 3 features and 11 fixes." },
    ],
  },
  {
    id: "collect", name: "Collect merged changes", kind: "Explore", harness: "copilot-cli", model: "gpt-5-mini", task: "t-notes", by: "notes",
    delegate: true, ctx: 6, tokens: 4_100,
    log: [{ who: "tool", text: "gh pr list --state merged: HTTP 403" }],
    acts: [{ state: "failed", note: "gh: HTTP 403 on pr list", ticks: 0 }],
  },
  {
    id: "verify", name: "Verifier", kind: "verifier", harness: "opencode", model: "qwen3-coder", task: "t-notes", by: "lead",
    later: true, ctx: 4, tokens: 0,
    log: [],
    acts: [
      { state: "starting", note: "Starting the harness", ticks: 2 },
      { state: "tools", note: "git log v0.8..HEAD", ticks: 3 },
      {
        state: "needsYou", note: "Wants to delete old shots", ticks: 1,
        ask: { tool: "Bash", command: "rm -rf target/shots", why: "Old pictures can hide a changed screen." },
      },
      { state: "tools", note: "just shots", ticks: 4 },
      { state: "done", note: "Notes match the log", ticks: 0 },
    ],
    refused: [{ state: "idle", note: "Waiting for you", ticks: 0, say: "I keep the old pictures. I stop here." }],
  },
];
