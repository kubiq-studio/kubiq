# The safe mode

This note says what a space cannot do, who may attack it, and where the proof is.
The attacks are tests in `tests/hostile.rs`. More tests are in `tests/safe.rs`, `tests/powers.rs`,
`tests/package.rs`, `tests/html.rs` and `tests/frames.rs`. The powers of API 0.5 are in `tests/picks.rs`,
`tests/secrets.rs`, `tests/shell_tools.rs` and `tests/agents.rs`. The confirms, the stores and the browser
also have tests in `kubiq-host`.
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

The check of a space compiles its modules in QuickJS too, in a worker of its own with the same lock
(`src/runtime/compile.rs`). It runs none of them. The answer to the host is a short text and a place for each file.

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
- A row with a high risk starts at Deny. When the user answered a card of this code before, each new or changed
  row starts at Deny too. So a changed row cannot pass as an old one.
- A row that gives data names the places where the data can go: 5 at most, and the number of the others.
- A manifest cannot have the name `Kubiq`, in any case of the letters. So no title can say that a dialog of the
  space is one of the application.
- A changed ask is asked again. An answer to an old card opens nothing.
- An answer counts for one source of code. An ask that names `$project` counts for one project.
- A card has 64 rows at most. Its texts hold no hidden or direction-changing characters.
- No text of the author in an ask holds a backtick. A text of the author or of a script stands in a labelled
  field of its own, so nobody takes it for text of Kubiq.
- A read outside `$project`, each write and each program is a high-risk row.
- A scope that the user turned off takes its rows off the card. Each call under it is refused.

### Files, network and programs

- No write of a space reaches a `.kubiq` folder, by its name or through a link, also not in a selected
  folder. A rename or a delete of a folder that holds one is refused.
- `..`, a link or an absolute path does not leave `$data`, `$bundle`, `$picked` or a granted root. A write never
  follows a link.
- On Linux, a folder that changes into a link during a call does not move the call out of the root.
- A read stops at 16 MiB.
- The host checks each hop of a request against the granted hosts. Credentials do not go to another host.
- A wildcard host never grants this machine or a private network. A number that is not a plain address is refused.
- A request that starts with `https` does not continue without it.
- The script names a manifest row, not a program, a folder or an environment.
- A line of `[[permissions.shell]]` comes from the manifest, and the card shows it whole. A parameter is a
  variable of the shell, never a part of the text. Each value matches its whole expression. Each parameter
  must be in the line.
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
- `"read"` cannot write. No call of `tasks` deletes.
- A prompt goes only to an agent that the user selected or that the space started. The host writes a first
  line that names the space.
- The text of an agent that the space did not start never reaches it. No thought and no tool result does.
- A change carries the name of the space. A space makes 20 changes at once and 2 each second.
- A space gets 10 events a second at most for one list.
- Paths and threads do not reach a space. The only account that does is the one of a connection that the
  user selected.

### The dialogs of Kubiq

- The script, or a call that needs an answer, opens a dialog of Kubiq. The script does not see the list and
  cannot answer it. An agent that drives the space cannot answer it either.
- The host takes only an entry of the list that it sent. One dialog is open at a time. A dialog that a call
  needs waits in a line of 8.
- All that a script shows is under the dialogs of Kubiq: its dialogs, toasts and menu. They wait while a
  permission dialog or the card is open. A window has one of these in front. The one of another space waits.
- The yes button takes no click for half a second from the first frame that shows the dialog. The same holds
  for the button and each **Allow** of the card.
- A dialog of the script (`ui.confirm`, `ui.prompt`) has the header `Message from <Name>`, and only its buttons
  close it. After 3 cancels in a row in one minute, the next ones fail for one minute with `denied` (`dialog`).
  This count is not the one of the dialogs of Kubiq.
- After a cancel, the same dialog does not open by itself for 30 seconds. 3 cancels in a row in one minute
  stop all dialogs of the space for one minute.
- A selection holds until the space closes. With **Remember** it is kept, for one source of code, one project
  and one ask. The host reads it at each check, so a removal holds at the next call. An agent, a tab and a
  file are never kept.
- A selected file is under `$picked`. The path on the disk does not reach the space. A selected file opens
  that file alone.

### Connections and secrets

- The credential of a connection never reaches the script. The host adds it, and only for the origin and
  the base path of the API. This holds at each redirect, 5 at most.
- With `paths`, one pattern must match the path as it is written and in each decoded form.
- `sudo` of GitLab is refused, in a query, in a body and at a redirect.
- `access = "read"` sends `GET` and `HEAD` only. A header that carries a credential is refused.
- A connection with the sign-in of a command line tool is refused.
- No call reads a secret. A secret goes into a header value of `http.fetch`, to a host of the secret, over
  `https` or to a local address of the manifest, at each hop.
- A secret goes into the body only with `body = true`, which is a High row on the card.
- The host takes a credential out of an answer that echoes it.
- Each secret value that went out is taken out of every later answer of `http.fetch` and `connections.fetch`,
  until the space closes. An open space sends 32 different values at most.

### Sign-in

- `oidc.authorize` shows a dialog of Kubiq each time, and no yes is remembered. The browser of the system
  opens only after that yes.
- The sign-in page is on a host of the row, over `https`, or over `http` for a local address that the row names.
- The endpoint listens on the loopback address of this machine, and only while one sign-in runs. It opens
  before the dialog, so a port that is not free is an error before the user signs in.
- It takes one answer: a `GET` with the path of the row and the state of this sign-in. It refuses another
  request, and also a parameter that is there twice.
- The host makes the state, the nonce and the PKCE pair. `url` and `params` cannot set `state`, `nonce`,
  `redirect_uri`, `response_type`, `response_mode`, `client_id`, `scope`, `request`, `request_uri` or the
  challenge.
- The script does not get the address of the sign-in page, so it does not get the state. An agent does not get
  the address and cannot answer the dialog.
- The script gets the code, the verifier and then the tokens. It can act at the service as far as the sign-in
  allows, and it can send the tokens to each place that its other rows allow. The card says so, with a high
  risk.
- Kubiq does not check the ID token. The script compares the `nonce` claim.
- Another program on this machine can take a fixed port first. Then the sign-in does not start.

### Functions and events for agents

- The host keeps the list of functions and events. It holds only what the user allowed: `channel:functions` and
  `channel:events` are two rows with a high risk, and the scope `channel` is over both. The worker cannot add
  to it.
- A call reaches the script only for a function of that list. An event leaves only when it is in the list.
- A call is no action of the user. The function has the permissions of the space and no more. A call that needs
  a dialog of Kubiq still opens it, and the agent cannot answer it.
- Each call has exactly one answer. The host gives it when the script does not run, stops, loads again or
  closes, and when 150 s are over. An answer counts only from the runtime that got the call.
- The scope says which agents reach the space. A change of `scope` ends the runtime in use before the new one
  loads, and both rows of `channel` need a new answer.
- The host checks each size and the rate of the events again, after the worker (`src/channel.rs`). It takes the
  addresses of the pages of the space out of each answer and event.
- `about`, results, errors and events are text of the space. An agent reads them and can follow them. The
  arguments are text of an agent. The script must check them, because the host checks only their size.

### Agents and tools

- An agent of a space runs in a named permission mode. A harness with no mode that asks is refused. A
  definition that skips permissions, or that the user does not trust, is refused.
- A start with a harness and no definition takes nothing from the definition `default` of the user. The dialog
  names the MCP servers that each agent has, and what a definition allows without a question.
- `agents.start` gives one fixed error when the requested agent cannot start. The log of Kubiq has the reason,
  so a script learns nothing of the machine.
- The script cannot choose a mode, an account or a system prompt. A definition of the user can name a mode
  that edits with no question, such as `acceptEdits` or `workspace-write`.
- A headless agent gets a no to each permission request, and its questions are closed.
- Each start of an agent has a dialog with the whole prompt. It offers no mode that skips permissions. The
  script cannot add an MCP server that it did not ask for in the call.
- A space never gives an agent `kubiq-spaces`, `kubiq-mission`, `kubiq-discovery` or `kubiq-canvas-page`.
- A tool runs the handler that an agent reaches, with the access rules of agents. The manifest names each
  tool. Some servers and tools are refused to each space.
- The paths, test ids, attachments and links that a tool gets are checked. `repo_root` of Archify is refused.
- A step that runs code or changes a database or a store runs only after a yes to its whole text. No yes is
  remembered. A changed cell, kernel, runbook step or definition of a connection does not run.
- A database and a store are the selected ones only, also for a read. A connection with a database binds a
  space to it. The script gets no address and no account.
- SQLite refuses `ATTACH`, `VACUUM INTO` and `database_list` for a space.
- An upload sends a private copy that is made before the dialog.
- The browser works only in tabs that the space opened or the user selected, on sites that the user allowed
  one by one. The page checks its origin in the same script that acts. Loopback addresses, user names in an
  address and screenshots are refused.
- A space keeps 8 plans (8 MiB) in a project and removes only its own ones.
- The git of Archify fetches nothing, uses no transport and starts no command of a repository.
- A space runs 4 own agents at once, starts 20 in an hour and sends 20 texts in a minute. A failed or
  cancelled start counts too. These counts start again when Kubiq does.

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
| 20 | Medium | The scrub finds an honest echo only. A cut value or an unusual encoding passes. A short value can be guessed with a server that echoes. The memory of sent values is empty when the space opens again. A page with `[web].connect` or a program can read a value that a service kept |
| 21 | Medium | A key that a service puts into a normal answer reaches the script |
| 23 | Medium | An agent that drives a space over MCP can use what the user allowed the space. With `agents.start` it starts agents with it |
| 24 | Low | In a chat that the space started, the answers to the user's own texts also reach the space |
| 26 | Medium | The browser of a space has not run in WKWebView or WebView2 |
| 27 | Medium | A statement can start triggers and functions of the server, or name another database that the account can read. Only the rights of the account limit it |
| 28 | Medium | A confirm does not show the files that a cell or a step loads, or the program file of the kernel |
| 29 | Low | A public name that resolves to `127.0.0.1` passes the loopback check of the browser. The user must still allow the site |
| 25 | Low | A renewal of a token can make a call of a connection last longer than its time limit |
| 6 | Low | A child in a new session outlives the timeout of its program |
| 16 | Low | A controlled worker can still attack the kernel through an allowed call |
| 17 | Low | `check` and `pack` run the TypeScript compiler in the process that calls them |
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
- Confirmed writes on a real PostgreSQL, SQL Server, MySQL, MongoDB, Cosmos, S3, Azure Blob or SFTP server.
