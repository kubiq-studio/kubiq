# The safe mode

This note says what a space cannot do, who may attack it, and where the proof is.
The attacks are tests in `tests/hostile.rs`. More tests are in `tests/safe.rs`, `tests/powers.rs`,
`tests/package.rs`, `tests/html.rs` and `tests/frames.rs`.
A test of an open gap has `#[ignore]` and the number of the gap. It fails when you run it.

## Who attacks

| Attacker | Has | Wants |
|---|---|---|
| The author of a space | Each byte of the folder or package | The files, the network, the programs and the keys of the user. The memory and time of the host. False trust in the consent card |
| A page of a space | Script in a browser page on the loopback origin | Another page or space, the network, a way to send data out |
| A foreign web page | A browser on the same machine that can reach 127.0.0.1 | The files and the bridge of a page |
| A local process | A socket to the loopback origin, and write access under a granted root | The same, and a read or write outside a granted root |

The user is not an attacker. A user who grants `sh` with any argument grants everything.
The interface and the host of Kubiq are trusted code.

## The boundary

The script runs in QuickJS. Its only way out is a set of native functions. Rust checks the arguments,
sizes and grants of each call. A page has its origin and its browser as the only ways out.

QuickJS, the SDK and the TypeScript compiler run in one worker process for each runtime. The natives
there only write frames to a pipe. The host checks each frame as data from an attacker. A fault in
the engine gives an attacker the worker, not the host.

## Guarantees

### Runtime

- Space code cannot reach a native function. A changed prototype changes only the view of the script.
- An import leads to the public modules of the SDK, the bundle or `[libs]`.
- A step stops at `limits.step_ms`. Three such steps in a row stop the instance. `Atomics.wait` is refused.
- The host ends a step that does not stop, one second of processor time later. `Close` does not wait for it.
- One instance uses half of one processor over time, and 10 s at once. This works on Linux only.
- Memory, the stack, messages, console lines, state, surfaces and pending calls have limits.
- The host cuts a text of the script before it leaves: 8 KiB a line, 50 stack frames of 512 bytes.
- The host checks the size of call arguments before it reads them: 16 MiB, and 4 MiB for `stdin` and page `data`.
- A panel title, status item, command or dialog holds 4 KiB a text.

### Manifest, scopes and consent

- No script runs before the answer to the card. A row with no answer is denied.
- A changed ask is asked again. An answer to an old card opens nothing.
- An answer counts for one source of code. An ask that names `$project` counts for one project.
- A card has 64 rows at most. Its texts hold no hidden or direction-changing characters.
- A read outside `$project`, each write and each program is a high-risk row. The card starts it at Deny.
- A scope that the user turned off takes its rows off the card. Each call under it is refused.

### Files, network and programs

- `..`, a link or an absolute path does not leave `$data`, `$bundle` or a granted root. A write never follows a link.
- On Linux, a folder that changes into a link during a call does not move the call out of the root.
- A read stops at 16 MiB.
- The host checks each hop of a request against the granted hosts. Credentials do not go to another host.
- A wildcard host never grants this machine or a private network. A number that is not a plain address is refused.
- A request that starts with `https` does not continue without it.
- The script names a manifest row, not a program, a folder or an environment. There is no shell.
- A program gets `PATH`, `HOME`, `LANG`, `LC_ALL`, `TZ`, `TMPDIR` and the variables that its row names.
- A reload, close, crash or end of the host ends each program and its process group.
- A space runs 8 programs at once.
- The clipboard is write only. A write works only in a step that an action of the user started.

**Names of variables.** The manifest accepts names that match a pattern. A list of refused names is never
complete. A name has two or more upper-case words. The last word is `HOST`, `PORT`, `REGION`, `ZONE`,
`CLUSTER`, `CONTEXT`, `PROFILE`, `NAMESPACE`, `PROJECT`, `ACCOUNT`, `TENANT` or `SUBSCRIPTION`.
`DOCKER_CERT_PATH`, `DOCKER_TLS_VERIFY` and `SSH_AUTH_SOCK` are also accepted. A first word `LD` or `DYLD`
is refused. `SSH_AUTH_SOCK` lets the program use the keys of the agent of the user, but not read them.

### Kubiq itself

- With no row, or a no of the user, there is no call and no event of projects, tasks or agents.
- `"current"` opens only the project of the window. Another project gives the same refusal if it exists or not.
- `"read"` cannot write. No call deletes, sends a prompt or reads a conversation.
- A change carries the name of the space. A space makes 20 changes at once and 2 each second.
- A space gets 10 events a second at most for one list.
- Paths, accounts and threads do not reach a space.

### Package

- Each file has a hash. An extra file, a path that leaves, a link and a zip bomb are refused.
- A package is exactly the archive that `pack` writes.
- A signature covers one set of files, one id and one version.
- Another key, or no signature, finds no data and no saved answer.
- An older signed version starts only after a yes.
- `pack` refuses a folder that holds a private key.
- The host checks the sha256 of a library on each load.

See [package-format.md](package-format.md).

### Pages

- A request without the token of the page gets nothing. A foreign `Host`, `Origin` or `Sec-Fetch-Site` is refused.
- A page loads its own top folder, `vendor/` and `assets/` only.
- The only inline script that runs is the import map.
- The policy grants only the `[web]` origins that the user allowed.
- A page cannot navigate away, reach another page or local port, or send a packet through WebRTC.

See [html.md](html.md).

## The worker process

The worker locks itself before it reads one byte of a space. Its first frame says what holds.
On Linux the lock fails closed. It needs no new privileges, resource limits and a system call filter.
Without one of them the worker runs no space, and the reason names the missing part.
The filter allows a list of calls. No call on the list takes a path, opens a socket or starts a process.
Landlock is a second wall where the kernel has it.

| | Linux | macOS | Windows |
|---|---|---|---|
| Files | No call that takes a path | No new open file | Open |
| Network | No socket | No new socket | Open |
| New processes | Refused | Limited | Open |
| Memory limit | Yes | No data limit | No |
| Step ended by processor time | Yes | No | No |

Only Linux was run. On macOS a worker that an attacker controls can remove, rename and change files.
On Windows it can do all that the user can do.
On each system it can do all that the grants of its space allow.

`WorkerMode::Thread` (`spaces-cli run --in-process`) has no lock. Use it for a debugger only.

## Open gaps

| Gap | Risk | What happens |
|---|---|---|
| 15 | Medium | The worker lock is complete on Linux only. macOS and Windows also have no processor share |
| 5 | Medium | Behind a proxy a public name can lead to a private address. The card says so |
| 12 | Medium | A lost or stolen key has no way back |
| 19 | Medium | A live page has less protection than a picture page. See below |
| 18 | Low | A space with `tasks = "write"` writes text that an agent reads and may follow |
| 6 | Low | A child in a new session outlives the timeout of its program |
| 16 | Low | A controlled worker can still attack the kernel through an allowed call |
| 17 | Low | `check` and `pack` run the compiler in the process that calls them |
| 10 | Low | Other systems than Linux check a path and then open it, so a changed folder can move the call |
| 13 | Low | A program runs in the project folder, and its row does not name it |
| 14 | Low | A child of a program can outlive a killed host |

**Gap 19.** A live page runs in the web view of the system. An interface must open it with
`web_view::open_guarded` (`crates/kubiq/src/ui/web_view.rs`). The view has a store in memory, one
allowed address, no new window, no download, no camera or microphone and no WebRTC. It has these gaps:

- A name lookup can carry a few bytes out.
- On Windows two live pages share their cookies.
- The host does not measure or limit the page.
- No live page was run on macOS or Windows.

## The size of a surface

The interface thread draws what a space sends. `src/limits.rs` holds the caps.

- The host clamps the numbers of a canvas and cuts its texts (`limits::tidy`).
- The host refuses a write path of more than 32 steps (`limits::message_ok`).
- The interface must check each surface after a batch (`limits::canvas_ok`). A surface over a cap shows a message.

`guide/reference/limits.md` has the sizes for an author.

## Not tried

- Fuzzing of QuickJS, `oxc`, `zip`, `tiny_http` and Chromium.
- The worker on macOS and Windows.
- A system call filter on other machine types than x86-64, or with another C library than glibc.
- DNS rebinding against `http.fetch` with a real name server.
