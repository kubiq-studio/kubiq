# Proposal: a confined run in a linked git worktree can commit

> **Status: PROPOSAL** (2026-12-06). Nothing here is built. It is the `agent-manager` half of
> Kubiq's workspace proposal (`_docs/inbox/worktree-proposal.md`, decision W18, in the Kubiq tree):
> Kubiq starts agents in linked worktrees, and this library decides what a confined run in one may
> write. Each fork is a numbered decision **I1–I6** with a recommendation.

---

## 1. The problem

A linked worktree keeps its files in its own folder, but git keeps its data in the main repository:

```
~/src/app/                       main worktree
~/src/app/.git/                  the common dir
    objects/  refs/  logs/       shared by every worktree
    packed-refs  config  hooks/  shared by every worktree
    worktrees/feat-auth/         this worktree's admin dir: HEAD, index, logs/, commondir, gitdir
~/src/app.worktrees/feat-auth/   the linked worktree (the run's cwd)
    .git                         a FILE: "gitdir: ~/src/app/.git/worktrees/feat-auth"
```

A confined run gets read-write on its `cwd` (`read_write_grants` in `src/isolate.rs`) and nothing
outside it but the developer roots and the caller's `extra_rw`. In a linked worktree, every `git
commit` writes the index and `HEAD` in the admin dir, and objects, refs and reflogs in the common
dir. All of them are outside `cwd`, so the sandbox denies each one, and the agent cannot commit.
Even `git status` fails, because it reads the common dir and refreshes the index.

Today the caller works around it only by putting the whole common dir in `extra_rw`. That is too
wide (I3), and every embedder must find the paths itself.

## 2. The proposal

### I1 — `isolate::plan` grants a linked worktree's git data itself

**Recommended: the library detects a linked worktree at `run.cwd` and adds the grants.** It is a
fact about the folder, not about Kubiq. `am --isolate` in a worktree has the same problem, and every
harness has it. The caller still names no git path.

A new function in `src/isolate.rs`, called from `read_write_grants` and `read_only_grants`:

```rust
/// The git data a linked worktree at `cwd` writes outside it, or `None` when `cwd` is not one.
fn linked_worktree(cwd: &Path) -> Option<WorktreeGit> // { admin: PathBuf, common: PathBuf }
```

### I2 — Detection reads two files and checks they agree

No `git2`, no `git` subprocess: plain file reads, so the lean build keeps no git dependency.

1. `<cwd>/.git` is a **file** whose first line is `gitdir: <path>`. A relative path resolves
   against `cwd`. That is `admin`.
2. `<admin>/commondir` exists. Its content, resolved against `admin`, is `common`. A gitlink
   without `commondir` is a submodule (`.git/modules/<name>`), not a worktree: no grant (I6).
3. **The back-link agrees:** `<admin>/gitdir` names `<cwd>/.git` (after canonicalising both).
4. `admin` sits directly under `<common>/worktrees/`, and `common` holds `objects/` and `HEAD`.

If any check fails, the plan adds nothing and logs one warning that names the reason. Checks 3 and
4 matter for security: `.git` is a file inside the repository, so a cloned repository can contain
one that points at `~/.ssh` or any other folder. Without the checks, opening it confined would
grant that folder read-write.

### I3 — What is granted, and what stays read-only

| Path | Access | Why |
|---|---|---|
| `<common>` | **read-only** | `git status`, `log` and `diff` read `config`, `HEAD`, `packed-refs` and `info/` |
| `<admin>` | read-write | this worktree's `HEAD`, `index`, `ORIG_HEAD`, reflog, per-worktree pseudo-refs |
| `<common>/objects` | read-write | every commit, stash and fetch writes objects |
| `<common>/refs` | read-write | a commit moves `refs/heads/<branch>`, written as a loose ref through `<ref>.lock` |
| `<common>/logs` | read-write | the branch reflog |

Landlock rules add up, so a read-write rule under a read-only one makes that subtree writable. The
macOS and Windows back ends receive the same lists.

**Not granted:** `<common>/hooks/`, `<common>/config` and the common dir itself. A run that can
write a hook, or set `core.hooksPath` or `core.fsmonitor` in `config`, runs its code **outside the
sandbox** the next time the user runs git in the main worktree. This is the one line the grant must
not cross.

What that costs, inside the sandbox only:

- Anything that rewrites `packed-refs` fails: `git pack-refs`, `git gc` (auto-gc prints a warning
  and goes on), deleting a branch that exists only as a packed ref.
- Anything that writes `config` fails: `git push -u` pushes and then cannot record the upstream,
  `git branch --set-upstream-to`, `git remote add`, `git config` without `--worktree`.
- Creating a new worktree from inside the run fails (it writes `<common>/worktrees/`).

A commit, an amend, a new branch, a rebase, a merge, a stash, a fetch and a push all work.

**Accepted risk:** `objects/` and `refs/` are shared, so a run can still damage the main
repository's data by deleting objects or rewriting another branch's ref. That is data loss, not
code execution, and it is the price of a worktree whose branch the agent can commit to.

### I4 — The plan says what it granted

The grants go into `Confined::spec` like any other, so `isolate::describe` prints them, and with it
`am --print-config --isolate`. `linked_worktree` is public, so an embedder can show the same paths
before a launch without planning one. Kubiq's Folders dialog draws them as read-only rows marked
*from the workspace*.

### I5 — No switch to turn it off

The grant is derived from `cwd`, as the `cwd` grant itself is. A caller that wants less can
confine the run elsewhere. A switch would be a second way to get a confined worktree run that
cannot commit, which is the bug this proposal fixes.

### I6 — Out of scope

- **Submodules** (`.git` file without `commondir`): their git dir is `<super>/.git/modules/<name>`.
  It is the same shape of problem, and a later card can grant it with the same checks.
- **`GIT_DIR` / `GIT_COMMON_DIR` in the environment**: the plan reads the folder, not the
  environment. A caller that sets them grants the paths itself through `extra_rw`.
- **Per-worktree config** (`extensions.worktreeConfig`, `<admin>/config.worktree`): it falls under
  the `<admin>` grant already, so `git config --worktree` works when the repository has it enabled.

## 3. Tests

Unit tests in `src/isolate.rs`, beside `sandboxed_run_grants_config_dir_and_cwd_read_write`, on a
`TempDir` with a real `git worktree add`, or a hand-made layout where `git` is not installed:

1. A linked worktree as `cwd`: the read-write grants hold `admin`, `objects`, `refs` and `logs`.
   The read-only grants hold `common`. Neither holds `hooks` or `config`.
2. A normal repository and a folder with no `.git`: no grant is added.
3. A `.git` file whose `gitdir` points outside a `worktrees/` dir, or whose back-link disagrees: no
   grant, and one warning.
4. A submodule gitlink (no `commondir`): no grant.
5. A relative `gitdir:` resolves against `cwd`.

One confined smoke test on Linux, behind the existing confinement test gate: `git commit` succeeds
in a linked worktree, and a write to `<common>/hooks/pre-commit` is denied.

## 4. What changes in the shipped documents when this lands

- `_docs/cli.md`, the `--isolate` row and the grants paragraph: a linked worktree's git data.
- `_docs/architecture.md`, the `isolate.rs` line.
- Kubiq's `_docs/inbox/worktree-proposal.md` W18 then points here as built.

## 5. Decisions

| # | Decision | Recommendation |
|---|---|---|
| I1 | Who grants | `isolate::plan`, derived from `run.cwd`. The caller names no git path |
| I2 | Detection | File reads only. `gitdir:` → `commondir` → back-link agrees → `admin` under `<common>/worktrees/` |
| I3 | What | `common` read-only. `admin`, `objects`, `refs`, `logs` read-write. `hooks/`, `config` and the common dir itself never writable |
| I4 | Visibility | In `Confined::spec`, so `describe` and `am --print-config` print them. `linked_worktree` is public for embedders |
| I5 | Switch | None |
| I6 | Scope | Linked worktrees only. Submodules and `GIT_DIR` later or by the caller |
