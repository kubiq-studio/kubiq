---
id: inbox-new-dashboard
title: Control dashboard implementation spec
kind: proposal
status: proposal
summary: The implementation spec for the Control screen, the first screen of the App rail group, with the questions it answers, its layout and its data.
read_when: you are building or changing the Control dashboard
updated: 2026-12-24
---
# Control dashboard — implementation spec

> **Implementation status, 2026-12-24: partially implemented.** Overview and token usage are built. Cost, number shortcuts, focus keeping and animation are absent.
> This block was checked against the code. Where the text below states another status, this block is correct.
>
> **Done**
>
> - `crates/kubiq/src/ui/stats/` draws the header, New Agent, New Mission and the Overview and Token usage tabs.
> - The overview has four tiles with sparklines and a grouped agent list with filter and search.
> - Agent rows offer Allow, Deny, Retry and Stop with a confirmation.
> - The overview also shows projects and an activity feed.
> - Token usage has 7, 14 and 30 day ranges, totals, a stacked chart, bars by model and a top table.
>
> **Missing**
>
> - No cost is shown (G163, G534).
> - `⌘1` to `⌘9` do not select agents (G532).
> - Keyboard focus is not kept on a moving row, and rows have no entrance animation (G533).
>
> **Built in a different shape**
>
> - The mode is named Dashboard in the rail.
> - The fourth token tile is Activity instead of cost.
> - Top agents rows are harness, model and subagent.
> - There are six agent states with hexagon marks, plus a Limits block and subagent rows.

**Status:** design approved for implementation
**Reference prototype:** `screens/control.html` (markup + page styles) · `demo.js` → `controlScreen` (behaviour, sample data)
**Design system:** `kubiq.css` tokens and `kubiq.js` components. Do not add literal colours or sizes outside the token block.

---

## 1. Purpose

Control is the first screen of the **App** rail group. It answers three questions:

1. **What's running right now, and does anything need me?**
2. **How do I start work?** You can start a single agent or a mission.
3. **What is this costing?** This is answered by token usage over time, per project, model and agent.

It replaces the earlier key/value table (Memory, Uptime, Open projects, Agents live, Agents this run). Every value from that table is still shown, in the indicator tiles.

## 2. Scope

| In scope | Out of scope (later) |
|---|---|
| Header with live summary, **New Mission** and **New Agent** actions | Missions list / mission detail view |
| Tabs: **Overview**, **Token usage** | The old "AI" tab — dropped, nothing replaces it for now |
| Indicator tiles, running agents list, open projects, activity feed | Per-agent overflow menu (rename, duplicate, move) |
| Inline Allow / Deny / Retry / Stop on agents | Budgets and alerts on token usage |
| New Agent and New Mission dialogs | Sorting the Top agents table |
| Token usage: range switch, totals, daily chart, by-model bars, top agents table | Export (CSV/PDF) |

## 3. Layout

```
┌ Titlebar ─────────────────────────────────────────────────────────────┐
│Rail│ Control                                [New Mission] [New Agent]│
│    │ 7 working · 10 live across 3 projects · 2 need you              │
│    │ ─ Overview ─┬─ Token usage ─────────────────────────────────────│
│    │ ┌ Agents live ┬ Needs attention ┬ Open projects ┬ Host ┐        │
│    │ └─────────────┴─────────────────┴───────────────┴──────┘        │
│    │ ┌ Running agents  [All|Needs you|Working|Idle] [filter] ┐ ┌Open │
│    │ │ ● kubiq-studio                                     3  │ │proj.│
│    │ │  row …                                                │ ├─────┤
│    │ │ ● swingo-web                                       4  │ │Acti-│
│    │ │  row …                                                │ │vity │
│    │ └───────────────────────────────────────────────────────┘ └─────┘
└ Status bar: branch · mode · "7 working · 2 waiting · 1 idle" ────────┘
```

- The content area scrolls (`.ctl`). Max width is 1280px, centred, with 24px padding (`--k-s6`) and 24px gaps between blocks.
- The main grid is `minmax(0,1fr) 340px`. The right column stacks **Open projects** above **Activity**.
- The shell (titlebar, rail, status bar) is the standard `K.shell({ mode: 'control', … })`. The rail item **Control** links to this screen.

### Responsive

| Width | Change |
|---|---|
| ≤ 1024px | Main grid → 1 column; right column becomes 2 columns side by side |
| ≤ 768px | Tiles 4 → 2 per row; right column → 1 column; agent rows hide the stats column and shortcut badges; search takes a full row. Inner padding 16px |
| 375px | No horizontal scroll. The Top agents table scrolls inside its own wrapper |

## 4. Header

- `h1` "Control" (title × 1.5, weight 600, `--k-text-strong`).
- **Pulse line** (`#pulse`), derived from live state:
  - Format: `<working> working · <live> live across <openProjects> projects · <n> need(s) you`. If no agent is waiting or failed, the last part reads `nothing needs you`.
  - The "need you" part uses `--k-warning`. Its text carries the meaning, so colour is not the only cue.
- **Actions**, right-aligned:
  - **New Mission:** a secondary button (`.k-btn`) with icon `mode-tasks` and shortcut ⇧⌘M (Ctrl on Win/Linux).
  - **New Agent:** the single **primary** button on the screen (`.k-btn--primary`), with icon `plus` and shortcut ⇧⌘N.
  - Both are 32px tall and show their shortcut as a `.k-kbd` badge. Set `aria-keyshortcuts`.
- Never place two primary buttons in the same viewport. Dialog confirm buttons are the only other primaries.

## 5. Tabs

- A `.k-tabs` tablist (`data-k-tabs`) with **Overview** (icon `mode-control`) and **Token usage** (icon `pane-thinking`).
- `kubiq.js` handles selection, ← → keys and panel `hidden` toggling, and emits `k:tab`.
- **Token usage** renders on first show and re-renders while it is visible. Don't poll the token data while that tab is hidden.
- The selected tab gets a 2px accent underline (`--k-accent-edge`, `--k-accent`).

## 6. Overview tab

### 6.1 Indicator tiles

There are four tiles in one bordered strip, separated by hairlines. Each tile has a caps label, a numeral, and supporting text below it. Numerals use `clamp(22px, 2.2vw, 28px)` with tabular figures and `nowrap`.

| Tile | Numeral | Supporting content |
|---|---|---|
| **Agents live** | live count + "of N this run" | `k-state` running "x working", idle "y idle"; sparkline of working count (last ~20 samples) |
| **Needs attention** | waiting + failed | "x permissions", "y failed"; **Show them** link → sets filter *Needs you*. When > 0 the tile gets a 2px warning top edge and a warning numeral. At 0 it shows "All clear" |
| **Open projects** | count + "N in window" | project colour dots + comma list (truncated) |
| **Host** | — | `dl`: Memory, Uptime, Spawned (mono values, right-aligned) |

The sparkline is an inline SVG (`role="img"`, with an `aria-label` that includes the current value). It uses a `--k-success` 1.5px line, a `--k-success-soft` fill, and no axes.

### 6.2 Running agents

**Header:** title + count, a segmented filter **All / Needs you / Working / Idle**, and a search field that matches name and task text, case-insensitively.

**Grouping and order:**
- Rows are grouped by project, in the order of open projects. Each group header shows the project dot, name and count.
- Within a group, rows are ordered **waiting → error → starting → running → idle**.

**Row anatomy:**

```
[harness icon] Name  model                  ● Working        ⌘2  [Allow][Deny] [■]
current task / last tool call (mono code)   18m · 58.1k
```

| Part | Spec |
|---|---|
| Main link | `<a class="ctl-open">` wraps name and task; its accessible name is "Open {name}, {state}". It opens the agent in Agents mode (§8) |
| Task | Single line, truncated (`.od-truncate`). Inline `code` uses mono. Full text is reachable by opening the agent |
| State | `R.state()`: running = filled green dot "Working"; waiting = amber square "Needs you"; idle = hollow grey "Idle"; error = red diamond "Failed"; starting = idle style, "Starting…". The text label is always visible |
| Stats | Elapsed since start, plus tokens used in this run (`58.1k`). Mono, meta size |
| Shortcut | `⌘1`–`⌘9` for the first nine live agents in display order |
| Actions | waiting → **Allow** (primary) + **Deny**; error → **Retry**; always → **Stop** (icon button, `action-stop`) |
| Emphasis | waiting rows get a `--k-warning-soft` background and a 2px warning left edge; error rows get a 2px danger left edge |
| New rows | Fade/slide in over `--k-dur`, disabled under `prefers-reduced-motion` |

**Empty states:**
- No live agents: icon, "No agents running", and a **New Agent** primary button.
- Filter or search has no matches: "No matching agents" and a **Show all** button that clears the search and the filter.

### 6.3 Open projects

There is one block per open project:
- Colour dot, name, and a state: "x need you" (waiting), or "n agents" (running or idle).
- Meta line: `⎇ branch · n changed files | clean · n live`.
- Quick links to **IDE**, **Git** and **Agents**. In the app, these switch mode with that project selected.

### 6.4 Activity feed

- Newest first, showing up to 7 items (keep 20 in memory).
- Each item has a tone-coloured icon, a sentence with inline `code`, and a relative time (`now`, `9m`, `1h 5m`).
- The list is `aria-live="polite"` with `aria-relevant="additions"`.

| Event | Icon | Tone |
|---|---|---|
| Agent started / picked up work / ready | `plus` / `pane-writing` | info / success |
| Permission requested | `pane-awaiting` | warning |
| Task finished, commit made, allowed | `git-added` | success |
| Run failed, agent stopped | `action-stop` | danger |
| Denied | `close` | warning |
| Retrying | `runner-kubiq` | info |
| Mission created | `mode-tasks` | info |

## 7. Token usage tab

The tab has a **range switch** at the top right (7d / 14d / 30d, default 14d) and a note at the top left: "Last N days · {start} – today".

### 7.1 Totals (tiles)

| Tile | Value | Supporting |
|---|---|---|
| **Tokens** | total for the range | `▲/▼ x% vs previous N days` — up = `--k-warning`, down = `--k-success`, 0 = neutral "same as the previous period" |
| **Today** | today's tokens | "x% above/below the daily average (avg)" |
| **Mix** | input % | "x% output · y% cache reads" |
| **Est. cost** | $ total | "$ a day" + note that it's an estimate |

### 7.2 Tokens per day, by project — stacked column chart

- An SVG with a fixed viewBox (640×220), `width:100%`, `height:auto`. Single y-axis only.
- **Stack order, bottom to top: swingo-web, kubiq-studio, CSP-devops.** The amber and green project colours fail the colour-blind separation check when they are adjacent (ΔE 2.3). This order keeps purple between them and passes (ΔE ≥ 25 in both themes). If you add more projects to the stack, re-run the palette check and keep identity colour = project colour.
- Segment colour is the project's `--k-project-*`. Light and dark themes use their own values from `kubiq.css`.
- Segments are separated by a 2px surface-coloured gap (`stroke: var(--k-base)`). Gridlines use `--k-border`, and axis labels use micro mono in `--k-text-muted`.
- Y ticks are 0.5M or 1M steps, rounded up to the next step.
- X labels:
  - every day for 7d, every 2nd day for 14d, every 5th day for 30d.
  - The last label is always "Today".
- **Legend** in the section header: swatch + project name, in top-to-bottom stack order.
- **Hover and focus:**
  - Each day column is a `<g tabindex="0" role="img">` with a full-height hit area. The `aria-label` gives the date, the total and every project's value.
  - Hovering or focusing a column highlights its hit area and shows a tooltip with the date, the total and per-project values.
  - The tooltip is positioned inside the chart bounds and has `pointer-events: none`.
- Today's column includes live usage, so it grows as running agents consume tokens.

### 7.3 By model

- A horizontal bar list with one `--k-accent` bar per model. Each row shows the model name and "tokens · share%".
- Bar length is relative to the largest model.
- Models with no billing (local) are labelled "local".

### 7.4 Top agents (table)

- `.k-grid` with columns: Agent, Project (dot + name), Model, Input, Output, Cache reads, **Total** (bold), Est. cost. Numbers are right-aligned.
- Local models show `—` for cost. The caption states that costs are estimates.
- The table is the accessible, data-level view of the chart. Keep it even if the chart changes.

## 8. Dialogs

Both dialogs follow these rules:
- Use a native `<dialog>` built with `R.dialog`, opened with `K.openDialog(id, opener)`.
- Focus moves to the first field. Escape or Cancel closes the dialog, and focus returns to the opener.
- ⌘/Ctrl+Enter submits.

### 8.1 New Agent (`#spawnDialog`)

**Fields:**

| Field | Control | Default |
|---|---|---|
| Project | select of window projects | current project |
| Agent | select of saved agents (`PRESETS`: this project + global) | first preset |
| Model | `default` / opus / sonnet / haiku | default (= preset's model) |
| Mode | Default / Accept edits / Plan / Bypass permissions | Default |
| First prompt | textarea, optional | empty |

**On Start agent:**
- The agent is created in status `starting` and appears at the top of its project group. If the current filter would hide it, the filter switches to All.
- Focus moves to the new row's link.
- The feed logs "`name` started in project".
- When the backend reports the agent ready, the status changes:
  - with a prompt → `running`;
  - without a prompt → `idle` ("Ready — waiting for a first message").
- If the chosen project isn't in Open projects, it is added.

### 8.2 New Mission (`#missionDialog`)

**Fields:**

| Field | Control | Rules |
|---|---|---|
| Mission name | text input | **Required.** Validate on blur and on submit. Error text: "Give the mission a name so it can appear in Missions." Set `aria-invalid`. Clear the error when the dialog closes |
| Project | select | current project |
| Goal | textarea | optional; shared context for every agent on the mission |
| Lead agent | select: "None — add agents later" + saved agents | None |

**On Create mission:**
- The feed logs "Mission `name` created in project".
- With a lead agent: start it as in §8.1, with the task "Mission {name}: {goal}". The feed also logs "`agent` leads mission `name`".
- Without a lead agent: show the toast "Mission `name` created — add agents from Missions in the Agents mode".

### 8.3 Stop agent (`#stopDialog`)

- The dialog reads "Stop **name**? Its current tool run is cancelled. The conversation is kept, so you can resume it later from the Agents mode."
- Buttons: Cancel (quiet) and **Stop agent** (danger).
- On confirm: the agent leaves the live list and the feed logs it.
- Focus moves to the row now at the same position, or to New Agent if the list is empty.

## 9. Keyboard

| Keys | Action |
|---|---|
| ⇧⌘N / Ctrl+Shift+N | New Agent |
| ⇧⌘M / Ctrl+Shift+M | New Mission |
| ⌘1–⌘9 / Ctrl+1–9 | Open live agent 1–9 (display order) |
| ← → on tabs | Switch Overview / Token usage |
| Tab | Header actions → tabs → tiles links → filter → search → rows (link, actions) → projects → feed |
| ⌘/Ctrl+Enter in a dialog | Submit |

- Global shortcuts are ignored while any dialog is open.
- Every interactive element has a visible focus ring (`--k-focus`, 2px).
- In the Tauri app, register ⌘1–9 at the window level so they don't collide with the webview's defaults.

## 10. Live updates and focus stability

- The screen re-renders from a single state object on every event. Never patch DOM text in place.
- **Preserve focus across re-renders.** Before rendering, record the focused row id and action (`data-id`, `data-act`). After rendering, refocus the same control, or that row's link, or New Agent as a fallback.
- Don't re-render the list on every token tick. Update the stats on a throttle (about 1 render per 2–3s) so hover and focus don't jitter.
- Elapsed times and feed relative times refresh on the same tick.

## 11. Data contract (backend → UI)

These are suggested shapes. `demo.js` fakes all of them.

```ts
type AgentStatus = 'starting' | 'running' | 'waiting' | 'idle' | 'error' | 'stopped';

interface LiveAgent {
  id: string;
  name: string;
  projectId: string;
  missionId?: string;
  harness: 'Claude Code' | 'Codex' | 'Gemini CLI' | 'opencode' | string;
  model: string;
  status: AgentStatus;
  task: string;               // current step / last tool call; may contain `code`
  pending?: { kind: 'permission'; command: string }; // when status = waiting
  startedAt: number;          // epoch ms
  tokens: { input: number; output: number; cacheRead: number }; // this run
}
```

Projects and host statistics:

```ts
interface OpenProject { id: string; name: string; color: string; branch: string; dirtyFiles: number; }

interface HostStats { memoryBytes: number; startedAt: number; spawnedThisRun: number; }
```

Activity and token history:

```ts
interface ActivityEvent {
  at: number;
  kind: 'started' | 'ready' | 'permission' | 'finished' | 'commit' | 'failed'
      | 'stopped' | 'allowed' | 'denied' | 'retry' | 'mission-created';
  agentId?: string; projectId?: string; missionId?: string;
  text: string;               // pre-formatted sentence, inline `code` allowed
}

interface TokenDay {
  date: string;               // YYYY-MM-DD, local
  byProject: Record<string, { input: number; output: number; cacheRead: number }>;
  byModel: Record<string, number>;
}

interface TokenAgentRow {
  agentName: string; projectId: string; model: string;
  input: number; output: number; cacheRead: number;
  estCostUsd: number | null;  // null for local models
}
```

**Events to subscribe to** (Tauri `listen`): `agent://changed`, `agent://removed`, `activity://event`, `host://stats`. Token history comes from a query: `tokens_usage({ days: 2 * range })`. The doubled range is needed to compute the "vs previous period" delta.

**Commands** (Tauri `invoke`): `agent_spawn`, `agent_stop`, `agent_permission({ id, allow })`, `agent_retry`, `mission_create`.

**Cost:** compute server-side from a per-model price table that the user can edit, and label it "Est." everywhere. The prototype uses sample rates only.

## 12. Mapping from prototype to real code

| Prototype (`demo.js` → `controlScreen`) | Replace with |
|---|---|
| `agents`, `OPEN`, `feed` arrays | Store fed by the events in §11 |
| `setInterval` simulation (3s) | Event subscriptions; keep a 1s clock for relative times only |
| `days` seeded history, `MODELS`, `TOP` | `tokens_usage` query results |
| `syncToday` adds live run tokens to today | Backend already includes them, so remove this |
| `ref` → `agents.html?agent=…` deep link | Mode switch to Agents with the agent focused (`ctl.focus(id)`) |
| Toasts saying "isn't wired in this demo" | Real navigation / actions |

Keep `kubiq.css` and `kubiq.js` unchanged. The page-scoped `.ctl-*` styles in `control.html` can move into `kubiq.css` as a `Control` section.

## 13. Accessibility checklist

- [ ] Status never depends on colour alone: dot shape plus text label everywhere.
- [ ] The only primary button in the header is New Agent. New Mission is secondary.
- [ ] Body text ≥ 4.5:1 and graphics ≥ 3:1, in both themes. Check light and dark separately.
- [ ] Every chart day is keyboard-reachable with a full `aria-label`. The table gives the same data.
- [ ] Dialogs return focus to their opener. Stop returns focus to the next row.
- [ ] `prefers-reduced-motion` disables row and feed entrance animations.
- [ ] Feed announcements are polite, not assertive.

## 14. Acceptance criteria

1. Open Control with mixed agent states. The pulse line, tiles, list, projects and status bar show the same counts.
2. An agent requests permission. Within one update its row moves to the top of its group in amber with Allow/Deny, Needs attention increments, and a feed entry appears.
3. **Allow** sets the agent to Working, and **Deny** sets it to Idle. Focus stays on that row.
4. **Stop** asks for confirmation. On confirm the row disappears and focus moves to the next row.
5. ⇧⌘N opens New Agent. Starting an agent with a prompt shows it as Starting…, then Working, with focus on its row.
6. ⇧⌘M opens New Mission. Submitting with an empty name shows the inline error and doesn't close the dialog. With a lead agent, that agent appears and two feed entries are logged.
7. ⌘3 opens the third live agent in display order.
8. In Token usage, switching 7d / 14d / 30d updates the tiles, chart, models and table together. The delta compares with the previous period of the same length.
9. Every chart column shows its tooltip on hover and on keyboard focus.
10. At 375px there is no horizontal page scroll and all primary actions are visible.

## 15. Open questions

- **Missions in the list:** should Running agents be groupable by mission as well as by project?
- **Cost source:** should prices be per model or per provider? Who maintains the price table?
- **Shortcut conflicts:** ⌘1–9 may conflict with existing workbench mode switching. Confirm the final binding.
- **Host tile:** add CPU and per-agent memory once the backend exposes them?
