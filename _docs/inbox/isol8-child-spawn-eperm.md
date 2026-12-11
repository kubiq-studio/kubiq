---
id: inbox-isol8-child-spawn-eperm
title: isol8 — a confined agent cannot start cmd or PowerShell on Windows
kind: note
status: proposal
summary: On one Windows machine a confined harness fails to start `cmd.exe` and `powershell.exe` with an `EPERM` from `uv_spawn`. The isol8 hook kills a child when it cannot inject its DLL and reports only `ERROR_ACCESS_DENIED`, so the real cause is hidden. This note gives the evidence, the likely causes and three changes for mdnmdn/isol8.
read_when: you raise this issue against isol8, you see `EPERM ... uv_spawn` from a confined pane on Windows, or you decide whether to move the isol8 pin
updated: 2026-12-11
depends_on: [inbox-isol8-upstream, tech-agent-manager]
---

# isol8 — a confined agent cannot start cmd or PowerShell on Windows

Pin: **isol8 v0.4.0**, `rev = 14a87bd50e8062442859fd4ee85cdd94f99b5de5`
(`crates/agent-manager/Cargo.toml`). Status: **not reproduced**. The analysis below comes from
the code. A Windows run must confirm it.

## Symptom

In the Windows build, an agent in an isolated pane cannot run a shell command. The harness
reports:

```
EPERM: operation not permitted, uv_spawn cmd.exe
```

PowerShell fails in the same way. The message format is Bun's, so the harness is probably the
native `claude.exe`. A Node harness gives the same error code.

## What produces the error

isol8 on Windows uses no restricted token, no AppContainer and no ACL grant. It only injects a
hook DLL that intercepts file calls and process creation.

1. The backend starts the harness with `CreateProcessW(... CREATE_SUSPENDED ...)` and the normal
   user token. Then it injects `isol8-winhook.dll` (`isol8-core/src/backends/windows.rs:97-118`).
2. In the harness, the hook intercepts `kernelbase!CreateProcessInternalW`
   (`isol8-winhook/src/winhook.rs:248-262`). For each child, `create_process_internal_w_detour`
   (`winhook.rs:373-431`) calls the real function. Windows creates the child without error.
3. Then `confine_created_process` (`winhook.rs:358-370`) calls `inject_hook_dll`
   (`winhook.rs:271-355`). If the injection fails, the hook kills the child, sets
   `ERROR_ACCESS_DENIED` and returns `FALSE`.
4. libuv maps `ERROR_ACCESS_DENIED` to `UV_EPERM` (`libuv src/win/error.c`). The harness shows
   `EPERM ... uv_spawn`.

So the error does not come from Windows. It comes from the hook, and it hides which injection
step failed.

These causes are excluded:

- **Job objects.** Kubiq's job objects set only kill-on-close
  (`crates/agent-manager/src/isolate.rs:1219-1238`). libuv never asks for
  `CREATE_BREAKAWAY_FROM_JOB`.
- **Path grants.** Process creation does not go through the file calls that the hook filters.

## Likely causes of the injection failure

Any of these makes `LoadLibraryW` return 0 in the child, or makes `CreateRemoteThread` fail. The
order is from most likely to least likely.

1. **Security software blocks the injection.** The harness calls
   `CreateRemoteThread(LoadLibraryW)` into `cmd.exe` or `powershell.exe` with a DLL from
   `%LOCALAPPDATA%\isol8\`. Defender attack surface reduction rules and exploit protection often
   block this pattern. The first hop, from Kubiq into the harness, succeeds. A rule that applies
   only to system shells agrees with that.
2. **`DllMain` fails in the child.** `load_policy` (`winhook.rs:188-198`) reads
   `ISOL8_PATH_POLICY` from the child's environment. If the harness starts the shell with a
   filtered or new environment, the variable is missing and the hook rejects the child. The
   `ISOL8_PATH_POLICY_FILE` fallback exists (`isol8-path-policy/src/lib.rs:45`), but the backend
   never sets it.
3. **Rare cases.** An ARM64 host that runs an x64 harness gives the wrong architecture or the
   wrong `LoadLibraryW` address. Also, the thread exit code is a truncated `HMODULE`
   (`winhook.rs:338-346`). A DLL load address with low 32 bits equal to 0 reads as a failure.

## Evidence against a general fault

On the test machine in [`isol8-upstream.md`](isol8-upstream.md) §5, `confined_shell_probe` ran
`cmd /c` and `powershell` confined without errors. It also ran `node -> execSync`, which reaches
`cmd.exe` at the second hop. [`windows-pwh-variables.md`](windows-pwh-variables.md) shows a
confined PowerShell, started by Claude Code, that had `ISOL8_PATH_POLICY`. So the mechanism works
in general. This failure depends on the machine or the harness.

## Checks on the failing machine

1. Turn `isolate_agents` off and try again. If `cmd` and PowerShell then work, isol8 is the
   cause. If they still fail, look at the ConPTY spawn of the pane and the kill-on-close job.
2. Run the probe with a payload that the interface wrote:
   `cargo run -p agent-manager --example confined_shell_probe -- _data/config/isol8/confine/<pid>-<n>.json`.
   Look at the `node -> git bash` case. Also run the payload with
   `claude.exe -p "run cmd /c echo hi"`.
3. In Windows Security, look at Protection history and at the attack surface reduction events
   for a blocked action on `cmd.exe` or `powershell.exe`. Look at the Exploit protection settings
   for these two programs.
4. In a confined shell that works, such as Git Bash, examine whether `ISOL8_PATH_POLICY` is set.
5. Examine `PROCESSOR_ARCHITECTURE`, and whether `claude.exe` runs under emulation.

## Proposed changes in isol8

1. **Report the real failure.** In `confine_created_process`, record the step that failed
   (`OpenProcess`, `VirtualAllocEx`, `WriteProcessMemory`, `CreateRemoteThread`, `LoadLibraryW`
   or a `DllMain` that returns `FALSE`) and its `GetLastError` value. Write it to the denial log.
   [`isol8-upstream.md`](isol8-upstream.md) §2 is a prerequisite, because that log is never
   written today.
2. **Send the policy to the child in two ways.** In `launch_with_hook`, write the policy to a file
   and set `ISOL8_PATH_POLICY_FILE` as well as the inline variable. A harness that builds a new
   environment for its child then does not remove the policy.
3. **Decide what happens when the injection fails.** The current behaviour fails closed with a
   misleading error. One option keeps that behaviour but gives a clear message. Another option
   lets known system images run without the hook. The second option is a security decision for
   isol8, not for Kubiq.

## What it costs Kubiq

On an affected machine, a confined agent has no shell. The only workaround is to set
`isolate_agents` off for the whole machine. There is no setting for one pane.

## Related docs

- [`isol8-upstream.md`](isol8-upstream.md) — the other isol8 findings, §2 (denial log) and §5 (fork hang)
- [`windows-pwh-variables.md`](windows-pwh-variables.md) — the environment of a confined PowerShell
- [`tech/agent-manager.md`](../tech/agent-manager.md) — how confined launches work in Kubiq
