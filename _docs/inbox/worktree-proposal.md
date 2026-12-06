---
id: inbox-workspace
title: Proposal — workspaces, a folder and a branch, for a mission, a task or nothing at all
kind: inbox
status: proposal
summary: A workspace is a folder plus a branch. Every project has one already — its main working directory, the default workspace — and may add more, each a git linked worktree, free-standing or bound to a mission or a task. The project owns the list. On the wire a workspace is addressed by a `ProjectId`-typed id, the main workspace's id being the project's own, so the rooted families (files, search, index, watch, git, panes, conversations, view state) follow the active workspace with no new field. Everything keyed to the project's data directory — tasks, missions, plans, KB, DB, trust, harness history, task sources — stays the project's, and the host and the window reach it through `project_of(id)`. §6 says, mode by mode, what follows for free and what changes. The host owns every git operation (create from a new or existing branch, adopt from `git worktree list`, remove, prune); linked worktrees live outside the project folder. A branch already checked out elsewhere is refused with git's reason and offered as a new branch or a detached head at its tip. The glossary's "workspace = one running agent" retires in favour of "agent". Merge-back is surfaced, never performed. Every fork is a numbered decision with a recommendation.
read_when: you are designing how Kubiq creates, opens or removes a workspace or git worktree, how an agent is started on a branch other than the project's checkout, how a mission or task gets an isolated working tree, or how a rail mode tells a workspace from its project
updated: 2026-12-06
depends_on: [feat-workbench, feat-workbench-git, feat-workbench-agents, feat-sessions, tech-version-control, tech-transport, tech-architecture, tech-agent-manager, inbox-mission, inbox-agent-graph-final]
---

# Proposal — workspaces

**A proposal to work on, not a settled design. Nothing here is built.** Every fork is a numbered
decision **W1–W18** with a recommendation. §10 lists them. A decision that lands takes a `Dnn` row.

**Settled with the user (2026-10-12): the concept.** A workspace is a folder plus a specific
branch. The project's main working directory is a workspace — the default one, which every project
has. Linked git worktrees are additional workspaces of the same project, free-standing or bound to a
mission or a task.

> Everything in Kubiq that roots on a folder — the explorer, search, the Git screen, a terminal, an
> agent — roots on a workspace. Everything that roots on the project's data — tasks, missions, the
> KB, databases, trust — stays the project's. A project that never adds a workspace sees no
> difference.

**Revision 2026-12-06.** The tree moved since the first draft: missions, the coordinator driver
(`D235`), harness history and Resume, trust (`D230`), project-managed storage (`D173`), Linux
confinement (`D237`) and per-project search are built. The first draft assumed that a
`ProjectId`-typed workspace id "works per id unchanged". That holds for the rooted families only.
Every store under the project's data directory is also keyed by that id, so a bare workspace id
would get an empty data directory of its own. W13 splits the two keys. §6 is new and goes through
each rail mode.

## 1. What the tree does today

| Fact | Where |
|---|---|
| Every rooted family keys on `ProjectId` + a project-relative `rel_path`. The host resolves it against the record's `path` (`Coordinator::project_root`) | `kubiq-files` skill, `crates/kubiq-host/src/files/path.rs`, `crates/kubiq-host/src/coordinator.rs` |
| A pane's and a conversation's folder is its project's. `SpawnWorkspace` and `StartConversation` name a `project_id` and an optional `rel_path`. `Coordinator::resolve_cwd` is the only place that turns them into a folder, and hands it to `RunFlags::cwd` | [`../features/sessions-and-workspaces.md`](../features/sessions-and-workspaces.md), `crates/kubiq-host/src/agent.rs` |
| A window holds several projects in `AppState::projects: HashMap<ProjectId, OpenProject>`. One `OpenProject` holds the explorer, editor, search, KB, DB, Git, work, agents, chats, board and `ViewPrefs` of one project. A project is open in one window at a time | [`../features/workbench.md`](../features/workbench.md), `crates/kubiq/src/app/mod.rs` |
| Every store reads `ProjectData::resolved(root, id)`: `<config root>/projects/<id>/`, or `<project>/.kubiq/` for a project-managed project (`StorageMode::ProjectManaged`, `D173`). Tasks, boards, missions, plans, `kb.toml`, `db.toml`, the wiki, task sources, trust and the view blob all live there | `crates/kubiq-host/src/store/project_dir.rs` |
| Search is per project since 2026-12-02: each `OpenProject` holds its own `SearchState`, and a reply lands in the project it names | `crates/kubiq/src/ui/search.rs` |
| Missions are built: a mission is a parent `TaskRecord`, the runner is `mission/runner.rs`, and `D235` adds a coordinator driver. `MissionSettings` has no workspace field. `LaunchRequest` has no target folder. The window starts each launch in the `project_id` of `MissionLaunch` | `crates/kubiq-host/src/mission/`, `crates/kubiq-proto/src/mission.rs` |
| Harness history keeps one track file per project id (`<config root>/harness-history/<id>.json`). Listing asks each harness for its sessions and keeps only those whose `cwd` is under the project's `path` | `crates/kubiq-host/src/history.rs` |
| Trust (`D230`) is per machine and per project id, in `projects/<id>/local/trust.toml`. It fingerprints the definitions and catalog MCPs found in the project's data directory | `crates/kubiq-host/src/trust.rs` |
| `WorkSession { id, name, branch, worktree: bool }` is on the wire and drawn in three places, but the host always sends `branch: ""` and `worktree: false`. The other sessions come from `work/mock.rs` | `crates/kubiq-proto/src/work.rs`, `crates/kubiq-host/src/coordinator.rs`, `crates/kubiq/src/ui/agents/{sidebar,column}.rs`, `ui/board/detail.rs` |
| `project-info` MCP returns `{id, name, path, colour}`. `whoami` already returns the agent's real `cwd` | `crates/kubiq-host/src/mcp/tools.rs` |
| The glossary's **workspace** is one running agent. The wire says so (`SpawnWorkspace`, `WorkspaceSpawned`, `CloseWorkspace`, `WorkspaceInfo`), and the id type `WorkspaceId` exists with `AgentId = WorkspaceId`. No UI string says "workspace" | [`../product/glossary.md`](../product/glossary.md), `crates/kubiq-proto/src/ids.rs` |
| The git worker opens the project's repo with `Repository::discover`, so a linked worktree opens as itself. The watch sees only files under the root, never the worktree's `HEAD` and index under `<common>/.git/worktrees/<name>/` (`G125`) | [`../tech/version-control.md`](../tech/version-control.md) §6 |
| `checkout()` runs `checkout_tree` before `set_head`. Nothing in Kubiq checks if another worktree holds the branch, and the branch list carries no "held by" flag | `crates/kubiq-host/src/git/write.rs`, `git/history.rs` |
| A drone-served project (`runs_on`) has one far root (`DroneOrigin::root`), and `project_host(id)` is keyed by project id | `crates/kubiq-proto/src/projects.rs`, `crates/kubiq/src/app/hosts.rs` |
| Kubiq writes nothing inside a project's folder but its reserved workarea (`D30`) | [`../tech/decisions.md`](../tech/decisions.md) |
| No code creates, lists or removes a worktree. `git2` 0.21 already has `Repository::worktree`, `worktrees()`, `find_worktree`, `Worktree::{validate, is_prunable, prune, lock}` | — |

## 2. The concept

A **workspace** is one folder with one branch checked out, belonging to one project. Its explorer,
search, Git screen, terminals and agents all root in that folder. **Worktree** is only the git
mechanism behind a non-main workspace.

| Workspace | Folder | Created by | Bound to | Typical branch |
|---|---|---|---|---|
| **Main** (default, implicit) | the project's own path | adding the project | nothing | whatever is checked out there |
| Free-standing | a linked worktree | the user, from a workspace dropdown (W17) | nothing | anything the user types or picks |
| Task | a linked worktree | the user from a board card, or the mission runner | one `TaskId` | `kubiq/<task-key>-<slug>` |
| Mission | a linked worktree | the mission's settings, at Start mission | the mission's parent `TaskId` | `kubiq/<mission-slug>` |

The main workspace's branch is read from git, never stored. A `Checkout` on the main workspace's Git
screen changes the main workspace's branch.

### W1 — The project owns its workspaces; a workspace is addressed by a `ProjectId`-typed id

**Recommended: `ProjectRecord.workspaces: Vec<WorkspaceRecord>` for the linked ones, the main one
implicit, and every workspace addressed by an id of the `ProjectId` type — the main workspace's
being the project's own.**

```rust
pub struct WorkspaceRecord {
    pub id: ProjectId,              // minted by the host; the root id the rooted messages carry
    pub name: String,               // display; also git's worktree name
    pub path: String,               // host-resolved, like ProjectRecord::path — a label to the UI
    pub branch: Option<String>,     // None = detached HEAD (W5)
    pub base: Option<String>,       // the ref it was branched from, for ahead/behind and hand-off
    pub origin: WorkspaceOrigin,    // Created (Kubiq ran `worktree add`) | Adopted
    pub binding: Option<WorkspaceBinding>, // Mission(TaskId) | Task(TaskId)
}
```

| Option | What it costs | Verdict |
|---|---|---|
| **List on the project, addressed by a `ProjectId`-typed workspace id** | One additive catalogue field (no version bump). The rooted families, `OpenProject`, `ViewPrefs`, `Missing`/Locate work per id unchanged. The data families need W13 | **Chosen** |
| `ProjectId` + workspace id pair on every rooted message, main = `None` | `messages.rs` names `project_id` ~320 times. Every file, search, git, watch, spawn and conversation message grows a field, and `OpenProject` grows a second `OpenProject` inside it | Rejected |
| Each worktree a top-level project record with a parent link | Same engine, but a workspace looks like a project in the picker, the rail and All Teams, and the main checkout is the odd one out | Rejected — contradicts "the main directory is a workspace" |
| Extend Kubiq's session | A pane's cwd is deliberately its project's, not its session's. Sessions are still mocks | Rejected |

Out of scope: no sandbox, home or remote field on a workspace. They can attach to the record later
without a change of shape.

### W13 — Two keys: the root id and the project id (new)

**Recommended: the catalogue gives every id two readings, and each family uses the one it means.**

| Reading | Host | Window | Used by |
|---|---|---|---|
| **Root** — the folder | `Projects::root(id) -> (project, path)`, which replaces the `record.path` read in `project_root` and `resolve_cwd` | the active workspace id | files, search, index, watch, git, panes, conversations, view state, `Missing` |
| **Project** — the data | `Projects::project_of(id) -> ProjectId`, applied once inside `ProjectData::resolved` | `AppState::project_of(id)`, read from the catalogue snapshot | tasks, boards, missions, plans, KB, DB, trust, harness-history tracks, task sources, settings, `project-info` |

The host normalises in one place: `ProjectData::resolved` takes any id and resolves the owner's data
directory. So a stray workspace id on a data message still reaches the right store. The window keeps
project-scoped state once per project and rooted state once per workspace:

- `OpenProject` stays the per-root state (explorer, editor, search, Git, panes, chats, `ViewPrefs`).
- The project-scoped state it holds today — `work`, `board`, `kb`, `db`, `agents` — moves to one
  `ProjectShared` per `ProjectId`, which every open workspace of that project reads.
- Data messages carry `project_of(active)`. Rooted messages carry the active id.

A project with no linked workspace has `root(id) == project_of(id) == id`, so its traffic does not
change.

### W2 — "Workspace" is the user's word; the old meaning becomes "agent"

**Recommended:** the glossary's *Workspace — one running instance of one agent* retires, and that
meaning is called **agent** (its terminal view stays **pane**), which is what the interface already
says everywhere. "Workspace" then means only this proposal's folder plus branch, in UI, docs and new
code. The wire's `SpawnWorkspace`, `WorkspaceSpawned`, `CloseWorkspace`, `WorkspaceInfo` and the id
type `WorkspaceId` keep their names until a separate mechanical rename card (to `AgentId` and
`SpawnAgentPane`-style names). New types in this proposal avoid the clash: `WorkspaceRecord`,
`WorkspaceRow`, and `*Workspace` verbs on the workspace family only. No new `WorkspaceId` type is
added. The glossary edit lands with the first phase, not with this proposal.

## 3. Lifecycle

### W3 — Creating a workspace has three entries

| Entry | Git operation (host, `git2`, git worker thread) | Refused when |
|---|---|---|
| **New branch** from a base (default: the main workspace's current branch) | `branch(name, base_commit)` then `worktree(name, path, reference)` | branch exists; path exists and is not empty |
| **Existing branch** | `worktree(name, path, reference)` | branch checked out in another workspace — see W5 |
| **Adopt** a worktree from `git worktree list` | none — a record is written with `origin: Adopted` | already a workspace |

Adopt is how worktrees made by hand or by another tool (Claude Code's `.claude/worktrees/`) become
workspaces. Every workspace dropdown lists every worktree git knows about, and an unadopted row offers **Open**.
Creation opens the new workspace in the asking window.

### W4 — Where linked worktrees live

**Recommended default: beside the repository, `<repo-parent>/<repo-name>.worktrees/<slug>`.**
`<slug>` is the branch with `/` turned into `-`. One host setting (`workspace_root`: `Sibling` |
`ConfigRoot` | `Custom(template)`) with a per-project override.

- Outside the project folder: `D30` holds and the nested walk never sees it.
- Visible and conventional: an IDE, a shell or `git worktree list` finds it where a user looks.
- `ConfigRoot` (`<config root>/worktrees/<ProjectId>/<slug>`) serves a read-only parent folder.
  `trust::warn_if_root_inside` already warns about a project under the config root, and must not
  warn for this one.
- A worktree outside the project path is outside harness history's prefix match. W15 covers that.

### W5 — A branch already checked out elsewhere

Git refuses to check out one branch in two worktrees, because two indexes that move one ref corrupt
each other's view of it. The common case: the user wants a workspace "on `main`" while the main
workspace is on `main`.

**Recommended: refuse, say why in one line, and offer two ways forward in the same dialog:**

1. **New branch from its tip** (default, focused): `<branch>-<slug>` prefilled, base = that branch.
2. **Detached at its tip**: a workspace with `branch: None`, labelled `⎇ main@a1b2c3d (detached)`,
   for reading, running or reviewing. The chip turns to the warning colour and the Git screen offers
   *Create branch here*, so the work is not orphaned.

If another *linked* workspace holds the branch, a third row offers **Switch to it**. Kubiq never
passes git's force flag.

The same rule applies to the Git screen's **Checkout** in any workspace. Today `checkout()` writes
the tree first and moves `HEAD` second, so a refusal at `set_head` would leave the files changed.
The check (`git_branch_is_checked_out` through `Repository::worktrees()`) runs before `checkout_tree`.

### W6 — Close, remove, forget, prune

| Action | Effect | Guard |
|---|---|---|
| **Close** | Drops the workspace from the window, as closing a project does | Existing "terminals running" question |
| **Remove** | `git worktree remove`, then drops the record, its view state and its index | Refused while any pane or conversation runs in it. Uncommitted changes → confirm naming the count. `Adopted` → the confirm says Kubiq did not create it |
| **Forget** | Drops the record only. Folder and branch stay (default for an adopted one) | none — it deletes nothing |
| **Prune** | `Worktree::prune` for every worktree git reports prunable | A workspace whose folder vanished goes `Missing` first, with Locate / Forget, as a project does |

The main workspace has none of these. It goes when the project is forgotten, and forgetting a
project removes the records of its linked workspaces (never their folders).

**Branch on remove: keep by default.** The dialog offers *Delete branch if merged into `<base>`*
(checked when merged) and never force-deletes an unmerged branch without a second explicit tick. A
workspace bound to an open task or mission asks once more.

### Merge-back is a hand-off, not a tool

When a bound task reaches `in review`, a mission reaches Review, or the user asks, Kubiq shows one
row: `feat/x · 4 ahead, 1 behind main · clean`. Its actions already exist: **Open in Git** (the main
workspace's Git screen with the branch selected in refs, where `Merge` lives), **Copy branch name**,
**Push**, and the project's web link for a pull request. No merge UI. The row also warns when the
branch changed `.kubiq/` (W14).

## 4. UI frame

### W17 — The selector lives in the modes that root on a folder

**Recommended: each mode that roots on a folder has its own control for the workspace, and every
control sets the same thing — the window's active workspace for that project.** The IDE and the Git
screen therefore never show two different folders. Agents does not select. It lists every workspace
of the project under its own parent.

| Mode | Control |
|---|---|
| **IDE** | The **explorer panel header's `EXPLORER` label becomes the workspace dropdown** `⎇ main ▾`. The label repeats the tab's own title, so the dropdown takes its slot and the five buttons to its right do not move. A folder that is not a git repository keeps the label |
| **Git** | The **Repositories section** of the refs panel, which already selects between repositories, lists each repository's worktrees under it |
| **Agents** | No selector. The sidebar draws a **workspace heading** for each workspace that has agents (§6) |
| Status bar | The branch item (`main 2M 1S 1U`, bottom right) reads `⎇ feat/auth` off the main workspace. A click opens the same menu as the IDE dropdown |
| Project menu (titlebar) | The project switcher's menu lists the project's workspaces under its row |

**Checked against headless captures of the window (2026-12-06, dark and light).** The captures fix
four placements:

- **The explorer header has no free width.** At the default panel width it holds the label, the
  tree/list switch and four icon buttons. A dropdown beside them would push the buttons into
  overflow. The label slot is the one place that costs nothing.
- **The titlebar holds no branch today, and it is full.** The branch lives in the status bar. A
  titlebar chip would be a second place for the same fact, so the status bar's branch item carries
  the workspace instead. The project menu is the titlebar's only change.
- **Git already has two branch surfaces**, the toolbar's branch pill (`main`, which opens checkout)
  and the Local branches tree. The worktree rows go into the Repositories section, not the pill, so
  "switch folder" and "switch branch" never share one control.
- **The agents sidebar is narrow, and names already elide** (`planne…`, `au…`). A tree level
  between the heading and the sessions would cost another indent step, so the workspace parent is
  a heading and does not indent its sessions (§6).

Every dropdown lists the main workspace first, then the linked ones (bound ones carry the mission or
task title, faint), then git's unadopted worktrees under *Not opened*, then **New workspace…** and
**Prune…**. Picking a row points the window at that workspace. That is a lookup, so the other
workspace's terminals keep running.

A per-mode selection (IDE on main, Git on a worktree) was weighed and rejected: the explorer and the
Git screen of one project show the same folder today, and a split would need a second active id in
`OpenProject` for one gain.

| Surface | Change |
|---|---|
| Rail project badges | One per **project**, not per workspace. On a non-main workspace the badge gets a small branch mark. Tooltip `project · branch` |
| Project picker, All projects | A project row expands to its workspaces. The row's click opens the main one |
| Pane and chat tab | Dock tabs are already elided (`auth-tests: ref-`), so the tab gets no chip: the branch goes in its tooltip. The pane's and the chat's own header row shows `⎇ feat/auth` when not on the main workspace, as the agent column's meta line already does |
| New workspace dialog | Branch: new (name + base) / existing (local and remote branches) / adopt. W5's refusal inline. Location preview read-only. Bind to: none / task / mission |
| Mode tiles (project settings > General > Modes) | Per project: `hidden_modes` and `opted_in_modes` are read from the project's view blob, never a workspace's, so a mode switched on for the project shows in every workspace |

Two windows on two workspaces of one project are the side-by-side case. A workspace is open in one
window at a time. Project-scoped state (W13) then lives in both windows, and each takes the host's
broadcasts as two windows on two projects do today.

## 5. Agents

**Spawning into a workspace is spawning with its id.** `SpawnWorkspace` and `StartConversation`
already carry `project_id`. The active workspace's id is the whole change. `resolve_cwd` reads
`root(id)` and hands that path to `RunFlags::cwd`. The one change in `agent-manager` is W18's git
grant for a confined run.

### W18 — The New agent form picks or creates the workspace (new)

**Recommended: a `Workspace` row in the New agent form, right after the target row, and the host
creates a new workspace before it launches.**

| Choice in the row | What the start does |
|---|---|
| `⎇ main` or a linked workspace (default: the window's active one) | `StartConversation` carries that workspace's id. Nothing else changes |
| **New workspace…** | An inline line opens under the row: branch (prefilled `kubiq/<agent-name-slug>`), base (default: the active workspace's branch), and W5's refusal and offers inline. `StartConversation` carries `workspace: Some(NewWorkspace { branch: BranchSpec, binding })`. The host runs W3's creation first, then launches in the new root. A refusal comes back as `WorkspaceError` to the form, which stays open |
| Raised from a board card's **Assign to an agent** | Default is the task's bound workspace if it has one, else **New workspace for this task**, bound to the task (W7's `PerTask` path, by hand) |

One creation path serves the form and the mission runner (W7): the host creates, then launches, so a
start never runs in a half-made folder.

**Isolation follows the workspace, not the form.** For a confined run:

- The workspace folder is the run's `cwd`. isol8's override layer already grants `cwd` read-write
  (`crates/agent-manager/src/isolate.rs`), so nothing is added for it.
- A definition's project-relative grant (`extra_rw_of`) resolves against the **workspace** root, not
  the main one. A grant such as `target/` then means this checkout's build folder.
- The git data a linked worktree writes outside its folder is granted by **`agent-manager`'s
  `isolate::plan`**, not by Kubiq. When `cwd/.git` is a gitlink file, the plan reads its `gitdir:`
  and the `commondir` beside it (plain file reads, no `git2`) and adds read-write grants on:
  `<gitdir>` (that worktree's `HEAD`, index and logs), `<common>/objects/`, `<common>/refs/` and
  `<common>/logs/`. Every harness and the `am` CLI get it, and Kubiq names no git path.
- **Not granted:** `<common>/hooks/`, `<common>/config` and `<common>/` itself. They stay
  read-only, because a confined agent that writes a hook or `core.hooksPath` runs code unconfined
  the next time the user runs git in the main workspace. The cost: `packed-refs` and `config`
  writes fail inside the sandbox (`git gc`, `git push -u`'s upstream). A commit, a branch create
  or a rebase works.
- The library half — detection, the back-link check that stops a crafted `.git` file from
  granting an arbitrary folder, the exact grant table and the tests — is its own proposal:
  [`crates/agent-manager/_docs/inbox/worktree-isolation.md`](../../crates/agent-manager/_docs/inbox/worktree-isolation.md).
- The Folders dialog lists these grants as read-only rows, *from the workspace*, so the user sees
  what the run may write without being able to drop it.

### W7 — Missions and tasks provision workspaces

`MissionSettings` gains `workspace: Main | PerMission | PerTask` (default `Main`; the dialog
suggests `PerMission`).

- `PerMission`: at **Start mission** the host creates `kubiq/<mission-slug>` from the main
  workspace's branch, bound to the mission. The planner, every worker and the coordinator (`D235`)
  launch there.
- `PerTask`: each worker gets its own workspace branched from the mission's branch (or the base),
  bound to its task. A reviewer launches in the task it reviews. Useful only with `parallel > 1`.
  Merging task branches back is the hand-off row on each task.
- `LaunchRequest` gains `root: Option<ProjectId>`, chosen by the host. The window starts the
  conversation in that root, and `MissionLaunch` keeps its `project_id` for routing. Creation happens
  host-side before the launch. A failure is a `LaunchFailed` comment like any other, and under the
  coordinator driver a line in its inbox.
- A task-bound workspace is never reused for another task while it has uncommitted changes.

A board card's **Create workspace** is the `PerTask` path started by hand.

### W8 — `WorkSession` tells the truth

The host fills `WorkSession` for a live conversation from the workspace it runs in: `name` = the
workspace's, `branch` = its branch (or `HEAD`'s name on main), `worktree` = not the main workspace.
`WorkAgent.branch` gets the same branch. No proto change.

### W12 — Agent MCP

- **`project-info`** (in every worker's set) adds to `project_info`: `workspace` (name), `branch`,
  `base`, `main` (bool), `bound_to`. `id` stays the project's. `whoami.cwd` already gives the folder.
- **Later**: `list_workspaces` for anyone with `project-info`, and
  `create_workspace(branch, base?, bind_task?)` only for a definition granted `may_create_workspace`
  (`agents-definitions`, default off). It returns the id and never spawns. Spawning stays the
  runner's or the window's, as the mission MCP has no `spawn_agent`.

### W15 — Harness history lists per root, tracks per project (new)

A harness keys its own conversation store by `cwd`. A worktree outside the project path is not under
the project's prefix, so its conversations are invisible to the Resume tab today.

**Recommended:** the track file stays per project (`harness-history/<project_of(id)>.json`, with
`TrackRow::cwd` already in each row). `ListHarnessHistory` lists for every workspace root of the
project and tags each entry with its root id. The Resume tab shows the active workspace's entries
first and the others under the workspace name. A resume starts in the root the entry names, so a
conversation never resumes in a folder it did not run in.

### W16 — Trust and confinement in a linked workspace (new)

- **Trust.** Definitions and catalog MCPs come from the project's data directory (W13), so trust is
  looked up by `project_of(id)` and nothing new is asked when a workspace opens. A project-managed
  project's `.kubiq/` copy inside a worktree is not read (W14), so a branch that edits a definition
  does not change what Kubiq launches until it is merged into the main workspace, where `D230` asks
  again.
- **Confinement (`D237`).** A confined harness in a linked workspace commits into
  `<common>/.git/`, outside its folder. Without a grant, every commit fails. W18 has the grant,
  computed by `agent-manager`, and what stays read-only.

## 6. Mode by mode

What each rail mode keys on after W13, what follows for free, and what changes.

| Mode | Group | Scope after this proposal | Follows for free | Changes |
|---|---|---|---|---|
| **IDE** | project | Workspace | Explorer, editor, file picker, search (already per id), index, watch, workarea: all per root id | The explorer header gains the workspace dropdown (W17). Index and watch run once per open workspace (cost, §9). Open files and bookmarks are per workspace, in that workspace's view blob |
| **Git** | project | Workspace | `ensure_repo` by `(id, repo_rel)`. `discover` opens the linked worktree with its own `HEAD` and index | The Repositories section becomes the worktree selector (W17): each repository row has its worktrees under it, indented one step as the Local branches tree indents, `⎇ branch` with the same dot, `!` and `↑↓` a repository row has. A repository row with worktrees under it also names its own branch, faint, because it then stands for the main workspace. The section is drawn also for a project with one repository once it has a linked worktree. Picking a worktree row selects that workspace. The toolbar's branch pill stays the checkout control. W9: watch the worktree's admin dir. W5's guard before `Checkout`. In the Local branches tree a branch held by another workspace gets the worktree glyph before its right-hand count, with the workspace in the tooltip, because a leaf such as `auth` under `feat` has no width for text. Its Checkout offers **Switch to it**. Nested repos (`managed_repos`) are per project and reopen inside each workspace's folder |
| **DB** | project | Project | — | Connections (`db.toml`), agent settings and sealed passwords are read through `project_of(id)`. The seal's associated data stays `<project id>:<conn id>`, so nothing is re-sealed. A relative SQLite path resolves against the **main** workspace. Open SQL tabs and drafts stay per workspace (view blob) |
| **KB** | project | Project | — | `kb.toml`, the wiki and internal clones are read through `project_of(id)`. A relative `Folder` source resolves against the main workspace, so the KB reads the same documents in every workspace. A branch's edited docs are seen in IDE mode, not KB mode |
| **Agents** | project | Project, grouped by workspace | Columns start in the active root (§5) | The sidebar (the agents explorer) gains a **workspace parent**, drawn as a heading in the `MISSIONS` heading's style: `⎇ feat/auth`, the bound task or mission title faint after it, a count, and a fold chevron. Its session groups sit under it **without a further indent**, each with its own coloured bar as today, because the sidebar already elides agent names. Once any linked workspace has agents, the main workspace's groups get a `⎇ main` heading too, first, so every group has one parent. A project with no linked workspace draws no heading. The session header's `WORKTREE` tag (drawn today from mock data) goes, since the heading says it. A click on the heading's label selects the workspace. The Missions section is unchanged; a mission row shows its workspace's branch. Columns show the branch chip (W8). **New agent** has a Workspace row: the active workspace by default, any other, or a new one (W18). Resume follows W15 |
| **Teams** | project | Project | — | `teams_owner` maps an agent to `project_of(root)`, so one project draws one fence. A card on a linked workspace shows the branch chip. A start from the canvas asks for a workspace only when the project has more than one |
| **Tasks** | project | Project | Board, tasks, plans unchanged (data dir via `project_of`) | Card and detail gain **Create workspace** / **Open workspace**. The `(worktree)` mark becomes the branch name. The binding lives on the `WorkspaceRecord`, never on the task (§7) |
| **Tasks › missions** | project | Project | Runner, prompts, coordinator inbox unchanged | W7: `MissionSettings::workspace`, `LaunchRequest::root`, the mission panel's workspace chip and the Review hand-off row |
| **Contributed project modes** (Delivery, Azure DevOps) | project | Project | Their state (task-source binding, link table) is in the project's data dir, read through `project_of` | A `When` predicate or screen that compares `app.project` with a per-window owner compares `project_of(app.project)` instead. The `Contributions` seam exposes `project_of`. A work-item → branch → workspace link is a later card. No task-source record carries a branch today |
| **All Teams** | app | Window span | — | As Teams: fences and project chips per project, branch chip per card. A workspace never draws as a project of its own |
| **Control** | app | Host | Everything | Host stats count panes and conversations. Nothing per project |
| **Sink** | app | — | Everything | One fixture page for the workspace dropdown, the Agents workspace parent and the new-workspace dialog |

**Remote projects.** A drone-served project (`runs_on`) has one far root and no local folder. W3 is
refused there in the first phases, with the reason in the dialog. A later card gives
`WorkspaceRecord` a far path and lets the drone run the git operation.

### W14 — Project-managed storage reads the main workspace's `.kubiq/` only (new)

A project-managed project (`D173`) commits the shared half of its data under `<project>/.kubiq/`. A
linked worktree checks out its own copy, at its own branch.

**Recommended:** Kubiq reads and writes the project's data only in the **main** workspace's
`.kubiq/` (W13 resolves it there). A workspace's `.kubiq/` is ordinary branch content: the IDE shows
it and git versions it, but no store reads it. The hand-off row warns when the branch changed files
under `.kubiq/`, because a merge then changes tasks, definitions or KB sources. `SetProjectStorage`
stays refused while any workspace of the project runs a pane or a conversation.

## 7. Architecture

| Concern | Owner |
|---|---|
| `worktree add / list / remove / prune`, branch create/delete, ahead/behind, change count, held-by check | a new `worktree` module in `crates/kubiq-host/src/git/`, on the git worker thread |
| The records, `root()`, `project_of()`, location policy, reconciliation with git on load | `crates/kubiq-host/src/projects.rs` |
| Data-dir normalisation | `ProjectData::resolved` in `crates/kubiq-host/src/store/project_dir.rs` |
| Wire types and messages | `crates/kubiq-proto/src/projects.rs` (`WorkspaceRecord`), `messages.rs`, `mission.rs` (`LaunchRequest::root`) |
| Switcher, chips, dialogs, picker rows, `ProjectShared` | `crates/kubiq` |
| Harness launch | `crates/agent-manager` — handed a folder, as now. `isolate::plan` grants a linked worktree's git data (W18) |

The UI holds ids and display strings (branch, name, the path as a label, as projects already do). It
never opens, composes or passes a path.

### W9 — The git worker reads a linked worktree properly (closes `G125`'s worktree half)

A linked worktree's `HEAD`, index and reflog live in `<common>/.git/worktrees/<name>/`, outside its
folder. The git worker already opens it correctly through `discover`. The watch adds a
non-recursive watch on that admin dir, and on the common dir's `refs/`, so a commit made by an agent
refreshes the Git screen of every workspace of the project.

### Messages (sketch, not final)

| Message | Direction | Carries |
|---|---|---|
| `ListWorkspaces { project_id }` | UI → host | any workspace id of the project |
| `Workspaces { project_id, rows: Vec<WorkspaceRow> }` | host → asker | `id?` (None = unadopted), `name`, `branch?`, `head`, `main`, `locked`, `prunable`, `changes: Option<u32>`, `ahead_behind: Option<(u32, u32)>`, `kubiq_changed: bool` |
| `CreateWorkspace { project_id, branch: BranchSpec, binding? }` | UI → host | `BranchSpec::New { name, base }` \| `Existing { name }` \| `Detached { at }` |
| `AdoptWorkspace { project_id, name }` | UI → host | — |
| `RemoveWorkspace { project_id, branch: BranchDelete, discard_changes: bool }` | UI → host | `Keep` \| `IfMerged` \| `Force` |
| `PruneWorkspaces { project_id }` | UI → host | — |
| `StartConversation { …, workspace: Option<NewWorkspace> }` | UI → host | additive field (W18): `NewWorkspace { branch: BranchSpec, binding? }`. The host creates the workspace, then starts in it |
| `WorkspaceCreated { project_id, workspace: ProjectId }` | host → asker | then the catalogue snapshot broadcasts the record |
| `WorkspaceError { project_id, error }` | host → asker | `BranchExists`, `CheckedOutIn(name)`, `PathOccupied`, `Uncommitted(u32)`, `Live`, `Remote`, `Git(String)` |

All carry `project_id`, so they route like the project family. A binding change rides
`UpdateProject`.

### Persistence

The linked workspaces live on their project's catalogue record (`projects.toml`), additive. Per
workspace under `<config root>/projects/<workspace id>/local/`: the view blob, the index and the
workarea — nothing else, and Remove or Forget deletes the folder. The binding is **not** written on
the task: the task finds its workspace by asking the catalogue, one owner. Git is the authority on
the worktree. On load the host reconciles each record with `git worktree list` and marks a vanished
one `Missing`.

## 8. Phases

| # | Slice | Delivers |
|---|---|---|
| **1 (MVP)** | Free-standing workspaces | `WorkspaceRecord`, W13 (`root()`, `project_of()`, `ProjectData::resolved` normalisation, `ProjectShared` in the window), list / create / adopt / remove, W5's refusal and the Checkout guard, IDE dropdown, Git worktree rows, status bar item and the dialog (W17), Agents sidebar workspace parent, picker rows, W4 location, W8 truthful `WorkSession`, W9 watch, W14, the New agent Workspace row over existing workspaces and `agent-manager`'s worktree git grant (W18), the glossary edit. IDE, Git, terminals and agents follow; DB, KB, Tasks and Teams keep working through `project_of` |
| 2 | Identification and safety | Pane/tab branch chip, rail badge mark, Agents grouping, Teams branch chips, change and live guards, branch-delete policy, Prune, `project_info` fields, W15 Resume across workspaces, the New agent form's **New workspace…** (W18) |
| 3 | Tasks | Board card Create/Open workspace, task binding, merge-back row |
| 4 | Missions | `MissionSettings::workspace: PerMission`, `LaunchRequest::root`, mission panel chip and Review hand-off |
| 5 | Parallel and agent-driven | `PerTask`, `list_workspaces` / `create_workspace` behind `may_create_workspace` |
| later | Remote and task sources | Workspaces on drone-served projects; work item → branch → workspace |

Separate, mechanical, any time: the `SpawnWorkspace` / `WorkspaceId` family rename (W2).

## 9. Costs and hazards

- **Disk and build time.** Each linked workspace is a full checkout with its own `target/` or
  `node_modules/`. Its first build is cold. The remove dialog shows the folder's size (phase 2).
- **Index and watch per workspace.** The project's `index_level` applies to each, and the index is
  rebuilt whole on open (`G154`). Ten open workspaces are ten indexes and ten watch threads.
- **Hooks and submodules.** `git2`'s `worktree add` runs no checkout hooks and initialises no
  submodules. The dialog says so. Kubiq does not fix it.
- **Project-scoped state moves.** W13's `ProjectShared` touches every reader of `OpenProject::work`,
  `board`, `kb`, `db` and `agents`. It is the largest piece of phase 1, and it is mechanical.
- **`.kubiq/` on a branch.** W14 keeps Kubiq off a workspace's copy, but a merge can still change a
  project-managed project's tasks. The hand-off row warns and does not block.

## 10. Decisions

| # | Decision | Recommendation |
|---|---|---|
| W1 | Model and address | The project owns its workspaces (main implicit, linked ones on the record). Each is addressed by a `ProjectId`-typed id, main's = the project's, so rooted messages are unchanged |
| W2 | Naming | "Workspace" = folder + branch. The glossary's running-agent meaning becomes "agent". The `SpawnWorkspace` / `WorkspaceId` family is renamed by a separate mechanical card |
| W3 | Creation entries | New branch from base, existing branch, adopt from `git worktree list`. Open in the asking window |
| W4 | Default location | `<repo-parent>/<repo-name>.worktrees/<branch-slug>`. `Sibling` / `ConfigRoot` / `Custom` with per-project override |
| W5 | Branch checked out elsewhere | Refuse with git's reason. Offer a new branch from its tip (default) or a detached head at its tip, switch-to if a linked workspace holds it. The same guard runs before the Git screen's Checkout. Never force |
| W6 | Remove and branches | Remove refused while live, confirm on changes. Keep branch by default, delete-if-merged offered, force only with a second tick |
| W7 | Mission/task provisioning | `MissionSettings::workspace` = `Main` / `PerMission` / `PerTask`, default `Main`, dialog suggests `PerMission`. `LaunchRequest::root` names the folder. `PerTask` in phase 5 |
| W8 | `WorkSession` | Filled from the agent's workspace — no proto change |
| W9 | Git overview / watch | `discover` already opens it. Watch the admin dir and the common `refs/`. Closes `G125`'s worktree half |
| W10 | Shared vs per-workspace state | Per project: tasks, missions, plans, KB, DB, trust, settings, mode tiles, harness tracks, task sources. Per workspace: explorer, open files, search, panes, Git screen, view blob, index, watch, `Missing` |
| W11 | Git engine | `git2` on the git worker, no `git` subprocess |
| W12 | Agent MCP | `project_info` gains workspace facts in phase 2. `create_workspace` only behind `may_create_workspace` (default off), never spawns |
| W13 | Root id vs project id | `root(id)` for folders, `project_of(id)` for data, normalised once in `ProjectData::resolved`. The window splits `OpenProject` (per root) from `ProjectShared` (per project) |
| W14 | Project-managed `.kubiq/` | Only the main workspace's `.kubiq/` is read. A workspace's copy is branch content. The hand-off row warns when a branch changed it |
| W15 | Harness history | Tracks per project. Listing per root, entries tagged with their workspace. A resume starts in the root it ran in |
| W16 | Trust and confinement | Trust by `project_of`, nothing new asked. A confined harness in a linked workspace gets read-write on the common git dir it commits into |
| W17 | Where the selector lives | IDE: the explorer header's label becomes the dropdown. Git: worktrees under each repository in the Repositories section, the branch pill unchanged. Agents: a workspace heading over its sessions, no extra indent, no selector. Status bar: the branch item carries the workspace. Titlebar: only the project menu lists workspaces. One active workspace per window and project. Checked against headless captures |
| W18 | New agent and isolation | A Workspace row in the New agent form: an existing workspace or **New workspace…**, which the host creates before it launches. A confined run gets the worktree's git data read-write from `agent-manager`'s `isolate::plan` (gitdir, `objects/`, `refs/`, `logs/`); `hooks/` and `config` stay read-only. Definition-relative grants resolve against the workspace root |

## Related docs

- [`../features/workbench.md`](../features/workbench.md) — the window's projects, the rail and its modes, the picker, the titlebar and the status bar the workspace joins.
- [`../features/workbench-git.md`](../features/workbench-git.md) and [`../tech/version-control.md`](../tech/version-control.md) — the git worker, the nested walk and `G125`.
- [`../features/workbench-db.md`](../features/workbench-db.md) — connections and sealed passwords W13 reads per project.
- [`../features/sessions-and-workspaces.md`](../features/sessions-and-workspaces.md) — why a pane's cwd is its project's, and the old meaning of "workspace" W2 retires.
- [`../product/glossary.md`](../product/glossary.md) — the definition W2 changes.
- [`../features/workbench-agents.md`](../features/workbench-agents.md) — the sidebar and columns that already draw branch and worktree.
- [`../tech/transport-contract.md`](../tech/transport-contract.md) — where the new family and `WorkSession` land.
- [`./mission-proposal.md`](./mission-proposal.md) — the mission this provisions workspaces for.
- [`./agents-definitions.md`](./agents-definitions.md) — the `may_create_workspace` grant W12 uses.
- [`./isolation-proposal.md`](./isolation-proposal.md) — the confinement W16 grants the common git dir in.
- [`../../crates/agent-manager/_docs/inbox/worktree-isolation.md`](../../crates/agent-manager/_docs/inbox/worktree-isolation.md) — the library's half of W18: what a confined run in a linked worktree may write.
- [`./backlog/agent-graph-final.md`](./backlog/agent-graph-final.md) — the earlier workspace sketch this replaces.
