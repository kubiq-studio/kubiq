---
id: tech-operations
title: Operations
kind: tech
status: current
summary: Prerequisites, the complete command reference, what a first build costs, the checks a change has to pass before it lands, and the runbook for a tool an agent cannot run.
read_when: you are setting the project up, running or testing it, adding a command, or an agent reports that it cannot run a tool
updated: 2026-12-30
verified: 2026-12-30
code_anchors: [Justfile, _tools/ux-shots.py, crates/kubiq/src/app/tour.rs, crates/kubiq-host/Cargo.toml, crates/kubiq-host/src/environment.rs, crates/agent-manager/src/isolate.rs, crates/agent-manager/src/io/structured.rs, _tools/docs.py, _tools/dump.py, _tools/icns.py, _tools/webassets.py, _tools/canvas-walls.mjs, _tools/drone.py, _tools/helpbundle.py, _tools/licenses.py, _tools/Info.plist, _devops/scripts/bundle-version.sh, _devops/scripts/bundle-version.ps1, _devops/scripts/uv-run.sh, _devops/scripts/uv-run.ps1, crates/kubiq-app/src/lib.rs, crates/kubiq-app/src/handoff.rs, crates/kubiq-host/src/remote.rs, crates/kubiq-app/build.rs, crates/kubiq-app/res/kubiq-app.rc, .github/workflows/create-release.yml, .github/workflows/release-macos.yml, .github/workflows/release-windows.yml, .github/workflows/release-linux.yml, .github/workflows/postgres-live.yml, _devops/scripts/channel-manifest.py, _devops/windows/kubiq.iss]
depends_on: [tech-structure]
review_cycle: monthly
---

# Operations

## Prerequisites

| Tool | For | Notes |
|---|---|---|
| Rust toolchain | Everything | Edition 2024, so a recent stable |
| [`just`](https://just.systems) | Every command below | The Justfile is the command surface |
| [`uv`](https://docs.astral.sh/uv/) | The `_tools/` scripts | Each script declares its own dependencies inline; no environment to create. A build does not need it (below) |
| A C toolchain and system graphics libraries | GPUI | Xcode command line tools on macOS; on Linux, the X11 and Wayland development packages |

GPUI is the `gpui` crate from crates.io, compiled from the patched copies in `vendor/`. The first build
compiles Zed's rendering stack, which takes a long time and a lot of disk. Later builds are
incremental.

**A build runs without `uv`.** The build, run and bundle recipes use it for three things: the help content,
the licence list and the macOS icon. When `uv` is not on `PATH`, each one prints `skipped:` and the
build continues. `just uv=off <recipe>`, or `KUBIQ_UV=off` in the environment, skips them with `uv`
installed. The result has the last `target/help/help.bundle`, or no help content, the committed
`assets/third-party.json`, and the last or no macOS icon. When `uv` runs and a script fails, the build
fails. `_devops/scripts/uv-run.sh` and its PowerShell port `uv-run.ps1` do this.

## The command surface

**This document owns the command list.** `just` with no arguments prints it. A command that exists
only in someone's shell history does not exist.

### Running

| Command | Does |
|---|---|
| `just dev` | Run Kubiq |
| `just verbose` | Run Kubiq with `RUST_LOG=debug`, which collects every subsystem at debug |
| `just build` | Release build of the whole workspace |
| `just dev-fast` | Run Kubiq on GPUI Fast with NSH views (`D340`, `D341`). It turns the defaults off and names them again with `nsh` in place of `gpui-pre`. `just nsh=off dev-fast` leaves the NSH views out |
| `just build-fast` | Release build of `kubiq-app` on GPUI Fast with NSH views. `just nsh=off build-fast` leaves them out. It writes `target/release/kubiq`, the same file as `just build` writes. It does not build the workspace, because the defaults of the other members name stock GPUI |
| `kubiq --serve` | Run a headless host listening for a remote UI on `0.0.0.0:7420` — no window |
| `kubiq --serve=<addr>` | Same, on a chosen address — a bare port, an `ip:port`, or an ip on the default port |
| `kubiq --bind <addr>` | The address to listen on, on its own or refining a `--serve` value |
| `kubiq --port <n>` | The port to listen on, likewise |
| `kubiq mcp-tool [<server>[.<tool>] ['<json>']]` | List, show or call the Kubiq tools of a run. Only an agent whose definition names `kubiq-cli` can use it, from its own shell (`D333`) |

**A served run opens no window.** It is the machine's host, not a copy of the interface. It keeps
its terminal, logs to standard error like `just dev`, and runs until stopped. It takes no part in
the one-application-per-root handoff, because handing its arguments to a window elsewhere would
leave nothing listening. A headless host and a local window can share a machine, though not a
config root.

**The handoff runs on every platform.** A second plain launch of the same executable under the same
config root hands its paths to the running application and exits (`crates/kubiq-app/src/handoff.rs`).
On Unix the door is a `kubiq-<hash>.sock` socket in the config root. On Windows it is a loopback
port on `127.0.0.1`, named with a random token in `kubiq-<hash>.port` beside where the socket would
be. A launch counts its paths delivered only when the owner acknowledges them. A file left by a
crash names a port nobody answers on, and the next launch replaces it and becomes the application.

**On Windows a plain launch leaves its console behind — and destroys it, not just hides it.** `kubiq`
with no serve flag detaches through `detach_console` in `crates/kubiq-app/src/lib.rs`, so a launch
from Explorer or a shortcut is a window and nothing else. A double-click gives the process a console
it alone is attached to, which `GetConsoleProcessList` confirms before anything else happens,
because afterwards there is nothing left to ask; freeing a console this process is alone in destroys
the object while its three standard handles still name it, and every child spawned afterwards with
inherited stdio then asks the kernel to hand a destroyed console to a new process, which is refused
as `STATUS_NOT_SUPPORTED` — `os error 50`, "the request is not supported", at the call site. The
confine shim a conversation starts (`crates/agent-manager/src/io/structured.rs`'s `spawn_piped`) is
the spawn that reaches it, because it is the one that inherits standard error rather than piping it.
So `detach_console` points all three standard handles at `NUL` afterwards — opened with
`CreateFileW`, installed with `SetStdHandle`, deliberately never closed — a device that is always
openable, reads empty and swallows what is written to it. **A shared console is untouched**: a
launch from a terminal has more than one process attached, so freeing it leaves the terminal's own
console valid, and standard error there stays the log writer's one report — which is also why the
failure only ever showed from a double-clicked launch, never from a terminal one, and looked like the
confine shim's fault rather than the boot's. Every `--serve` spelling stays attached, with the
banner on stdout and the log writer on standard error. A bootstrap failure in a detached run raises a
dialog (`gui_fatal`) rather than writing to a console that is gone. Other platforms are untouched.
See `D141`.

**The same detachment means every console-subsystem child Kubiq spawns headlessly would otherwise
get a console of its own — a freestanding window flashing up beside the interface, or staying up
for as long as the child runs — because a child with no console to inherit gets Windows to create
one.** A harness's own `--version`/model/thinking probe, the DPAPI calls behind credential storage,
the search fallback, `ssh`/`scp` and `taskkill` in `crates/kubiq/src/app/ssh_connect.rs`, the `cmd
/C start` shim `open_url` uses, and the confine shim a structured bridge spawns
(`crates/agent-manager/src/io/structured.rs`'s `spawn_piped`) all ask Windows for `CREATE_NO_WINDOW`
instead, every one of them, rather than leaving this to a process-by-process fix. `spawn_piped`'s
spawn failure also names the program, its arguments and the working directory, because the
operating system's own message for that shape of failure — `os error 50`, seen above — names none of
them. See `agent-manager.md` for the confine shim's own case, where the same flag decides which
console the confined harness inherits.

`--serve` binds every interface, which is the point of the bare flag; `--serve=127.0.0.1:7420` is
how a tunnel-only setup is spelled. `--serve`'s own value is always attached with `=`, never a
separate argument — `argv_paths` skips a `-`-prefixed token without knowing the next one belongs to
it, so a separated value would be read as a project path. `--bind` and `--port` take either
spelling, because `argv_paths` consumes them by name, and each wins over the matching half of a
`--serve` value: `--serve --port 9000` is the short way to say `--serve=0.0.0.0:9000`. Either of
them alone also asks for a server — nothing else in Kubiq has a port to set. A bad value or a bind
failure prints an error and exits 2 rather than leaving something that looks like it worked and is
not listening. On success a banner goes to stdout, not through `tracing`, so no log filter can hide
it: the bind address, a generated token, and a `http://<ip>:<port>?token=<token>` string to paste
into a remote UI.

**Whoever holds that token gets a terminal on this machine, and the connection is not encrypted.**
There is no TLS and no other authentication — tunnel the connection (an SSH tunnel or similar) if
the network is not trusted. `crates/kubiq-host/src/remote.rs` is the listener;
[`architecture.md`](./architecture.md) covers the rule it follows, and [`../backlog.md`](../backlog.md)
(`G168`) covers what it lacks. A peer has ten seconds to finish its handshake and unlimited time
afterwards, so a port scan or a stalled dial costs one connection thread for ten seconds rather than
for the life of the process, and an attached window that says nothing all afternoon is left alone.

`RUST_LOG` decides what the log collector keeps, and the collector feeds both the log console and a
writer on standard error — so `just dev` in a terminal reports without the console being open. With
`RUST_LOG` unset, Kubiq's own modules and the harness library are collected down to debug and
everything else only when it complains. What the console does with the records is
[`../features/logs.md`](../features/logs.md).

### The harness library

| Command | Does |
|---|---|
| `just am <args>` | Run the `am` CLI — `just am claude --print-config` provisions a run and prints what it would launch, without launching it |
| `just host` | Build the host and prove no drawing crate reaches its dependency tree |
| `just ui` | Build the interface and prove it never names the host, and never names a size of its own — a literal `text_size(px(N))` or a literal icon size (`with_size(px(N))`, `Size::Size(px(N))`) outside `theme.rs` fails it, and so does a database driver crate (`rusqlite`, `mysql`, `tiberius`, `sqlx-core`) or an HTTP client (`ureq`) anywhere in `-p kubiq`'s dependency tree (`D199`) |
| `just ui-fast` | Type-check the interface and its tests, then the application, on GPUI Fast, without and with NSH views (`D340`, `D341`) |
| `just core` | Build the library the way Kubiq consumes it, with default features off. **This is the check that matters** — it fails the moment a CLI or terminal type leaks into the core |
| `just relay` | Build `kubiq-host` with `--no-default-features` — the lean core a headless drone links: `pty`, `files`, `browse`, `watch`, `search`, `projects`, `health`, `config`, `store` minus the usage meter, `host_meta`, `links`, `environment` — and prove none of `git`, `index`, `harness`, `listener` or `desktop` reached its tree by grepping `cargo tree` for the crates each one gates: `git2`, `tantivy`, `rusqlite`, `agent-manager`, `isol8`, `notify-rust`, `trash`, `ureq`, `rustls`, `tiny_http`, `gpui` |

### The drone

The binary `just relay`'s lean core exists for. [`../features/drone.md`](../features/drone.md) is
the capability; these three recipes are how its provenance is produced and checked.

| Command | Does |
|---|---|
| `just drone-build [TRIPLE]` | Cross-build `kubiq-drone --release` for one triple, or — with no argument — for each of the seven it knows that `rustup target list --installed` names, printing `rustup target add …` for the rest rather than failing on them |
| `just drone-manifest` | Hash every `target/<triple>/release/kubiq-drone` that exists into the generated `crates/kubiq-proto/src/drone/manifest.rs` — sha256 and length per entry. A triple with no build is skipped with a warning and left out: a partial manifest is the honest state, not a failed run |
| `just drone-manifest-verify` | Re-read that generated file and re-hash each binary it names, reporting drift. The generated file is the only source of truth; the script keeps no state of its own |

Nothing here fetches anything: a drone binary is built locally, so `_tools/drone.py` is `hashlib`
and the filesystem. **Hash-pinned, not signed** — the drone binaries have no signing key.
`release-drone.yml` publishes them beside the application, and the committed manifest names none of
them (`G261`). An empty manifest makes `ssh_connect::ensure_drone` refuse every triple with a
sentence naming `just drone-build`.

### Checks

| Command | Does |
|---|---|
| `just apple` | Prove the on-device model backend is macOS-only: `foundation-models` is in `kubiq-app`'s tree for a Darwin triple and in neither a Linux nor a Windows one. Resolution answers it, so it runs anywhere without either toolchain installed |
| `just check` | Type-check the workspace, tests and examples included |
| `just headless` | Check `kubiq-app` with no default features and prove no `gpui` crate reaches its tree. Not part of `verify` |
| `just smoke` | `_tools/toolchain-smoke.sh`: can a confined agent build? Run it unconfined and then under `am run <harness> --isolate`, and compare |
| `just assist` | Type-check `kubiq-app` with `assist-apple` on — the on-device backend `check` skips |
| `just clippy` | Lint, warnings as errors |
| `just fmt` | Format |
| `just test` | Test the workspace with stdin closed |
| `just test-fast` | Test `crates/kubiq` on GPUI Fast with NSH views (feature `nsh-test`), and the compile of a view in `crates/kubiq-spaces`, with stdin closed |
| `just pg-matrix [args]` | `_devops/scripts/pg-matrix.sh`: the live PostgreSQL suite against each major version (default 13 to 18), one Docker container for each. Prints a table of version, server, extensions and result, and fails if a version fails. `--keep`, `--no-base`, `--cmd '…'`. "The live PostgreSQL suite" below has the detail |
| `just slots-check` | Every extension container or item id in the base is a `const SlotId` in `crates/kubiq/src/ext/ids.rs` (`D178`) — a string literal anywhere else in `crates/kubiq/src` fails the check |
| `just settings-lint` | `_tools/settings-lint.sh`: fails on a hit under `crates/kubiq/src/ui/` in the settings files — a dimmed button (`.opacity(0.4)` or `.opacity(0.5)`), `px(52.)`, a `field(..)` with a literal `false` focus, `confirm_modal(` or `modal(`, an id (`(A7)`, `Gnn`, `Dnn`) in a user-facing string, a `Settings › <label>` pointer that names no nav label, and `framed_active` outside `ui/sink/` |
| `just verify` | `check`, `clippy`, `test`, `host`, `relay`, `ui`, `ui-fast`, `apple`, `docs-lint`, `help-check`, `slots-check`, `settings-lint` — what a change has to pass |
| `just shots [args]` | Photograph the real window on a machine with no display. Runs the `#[ignore]`d `crates/kubiq/tests/capture.rs` and writes PNGs to `target/shots/` (or `$KUBIQ_SHOTS`), dark and light, at scale 2 |
| `just mermaid-sheet` | Draw the Mermaid corpus (`crates/kubiq/tests/assets/mermaid/`) in light and dark for a person to review. Runs the `#[ignore]`d `mermaid_sheet` test of `crates/kubiq/tests/diagrams.rs`. Writes PNG and SVG files and `index.html` to `target/mermaid-sheet/` (or `$KUBIQ_MERMAID_SHEET`) |
| `just ux-shots [args]` | UX review: the tour (`app/tour.rs`) on the real binary and host, against `target/ux-root` seeded from `_tools/ux/fixture/`, once per `--size`, narrowed by `--only`. Writes `target/ux-shots/<w>x<h>/*.png` and `index.html`. Headless on Linux (`xvfb-run`, lavapipe), a window on macOS and Windows. The tour also opens settings drill-in pages and states: `settings-tools-edit`, `project-tools-edit`, `settings-agent-definitions-edit`, `settings-mcp-servers-edit`, `settings-skills-add`, `settings-policies-edit`, `settings-policies-import`, `settings-connectors-certificates`, `settings-connectors-apps`, `settings-connectors-apps-new`, `settings-harnesses-registry`, `settings-harnesses-registry-checked`, `settings-harnesses-add`, `settings-harnesses-edit`, `settings-remote-ssh-edit`, `settings-nav-bottom`, `settings-delete-confirm`, `project-general-dirty`, `project-kb-edit`, `project-db-edit`, `project-providers-page` and `project-create-tools`. `_tools/ux/README.md` is the how-to |

**Never run a stock binary and a GPUI Fast binary at the same time on one config root.** They are
two hosts on one root. A Fast build captures no window (`G684`).

**A build names exactly one engine** (`D340`): `gpui-pre`, which is a default, or `gpui-fast`. So a
command on GPUI Fast starts with `--no-default-features` and then names the other defaults. A
command that names `ui` after `--no-default-features` names an engine too. The crate root refuses
both engines and refuses none.

**`just shots` is the screenshot loop for a headless Linux machine** — a cloud container, a CI runner,
a Linux agent sandbox. The test draws the app's own `Root` over an `AppState` with GPUI's
`HeadlessAppContext` through wgpu, and feeds it host messages through a fake bus. Before it runs,
`_tools/headless-shots.sh` installs Mesa's software Vulkan driver (`mesa-vulkan-drivers`, lavapipe)
when none is present and it runs as root with `apt-get`, and prints the install command otherwise.
It also links `libX11-xcb.so` into `target/headless-libs/` when only `libX11-xcb.so.1` exists,
because GPUI links `-lX11-xcb`. The first run compiles GPUI. A later run takes about 20 seconds. To
photograph another state, add its host messages to `seed` and a `shot` or `crop` call to `capture`.
The connectors, the project providers and the Tasks mode over them have their own scenes, in
`agent_family_capture` (agents that work with other agents), `tests/capture/providers.rs` (`providers_capture`) and `tests/capture/work.rs` (`work_capture`).
The two looks of an NSH view are in `tests/capture/nsh.rs` (`nsh_capture`). It needs GPUI Fast, so its header has
the command, and `just shots` does not run it.
It is tested on Linux only.

### Screenshots on macOS

`just shots` fails on macOS with "No usable headless GPU adapter found". Run the real app instead.
Run the steps from a normal terminal. An agent sandbox blocks Metal ("unable to access a compatible
graphics device"), so neither the headless capture nor a real window works there.

1. `just build` at the workspace root, then `CFG=$(mktemp -d)`. **Never use `_data/config`**: two hosts on one root corrupt `projects.toml`.
   A build inside an agent sandbox fails in `foundation-models`, because SwiftPM's own sandbox cannot nest.
   Put a `swift` wrapper first in `PATH` that turns `swift build` into `swift build --disable-sandbox`.
2. `KUBIQ_CONFIG_DIR=$CFG target/debug/kubiq <path> &` then `PID=$!`. A positional path opens like a Finder open.
3. Get the window id with `swift` and `CGWindowListCopyWindowInfo(.optionOnScreenOnly, 0)`. Take the layer-0 window whose `kCGWindowOwnerPID` is `$PID`. Poll until it exists.
4. `screencapture -x -o -l <id> target/shots/<name>.png`, then read the PNG. It needs the Screen Recording permission, or it shows only the desktop.
5. `kill $PID`. Never `pkill kubiq`: it can stop the user's own instance.

`just test` closes stdin deliberately. The passthrough tests and the application's tests spawn real
pseudo-terminals, and an interactive stdin makes them hang rather than fail. They need no display.

`crates/kubiq-db`'s tests run in `just test` against SQLite files. The MySQL and SQL Server tests
that need a server are `#[ignore]`d and read `DBX_TEST_MYSQL_URL` and `DBX_TEST_MSSQL_URL`. Run them
with `cargo test -p kubiq-db --features drivers -- --ignored`. Each creates and drops its own objects.

**The live PostgreSQL suite** (`crates/kubiq-db/src/driver/postgres/live.rs`, the driver's
`live_server`, the host's `postgres_advanced_mode_end_to_end`) runs only when `DBX_TEST_PG_URL`
names a superuser. Unset, each test passes at once. Its objects are named `kubiq_live_*`, and a run
drops what an earlier run left. The tablespace part needs `DBX_TEST_PG_TABLESPACE_DIR`, an empty
directory the server's user owns, and the prepared-transaction part needs
`max_prepared_transactions` above 0. Without them, those parts are skipped. The `postgres-live`
workflow runs the suite on the `postgres:13` to `postgres:18` images.

`just pg-matrix` runs the same suite on a local machine with Docker, one container for each major
version. `_devops/docker/pg-test/` builds the image: the official `postgres:<major>` image with
`hypopg` and `pg_cron` from the PGDG repository, `pg_cron` and `pg_stat_statements` preloaded,
`cron.database_name = 'postgres'`, `max_prepared_transactions = 10` and an empty tablespace
directory. When the repository has no package for a version, or cannot be reached, the image has no
such extension and the tests that need it skip that part. The script exports `DBX_TEST_PG_URL` and
`DBX_TEST_PG_TABLESPACE_DIR`, runs the two `cargo test` lines below, then each `--cmd` command, and
removes the container. `PG_IMAGE` replaces the image name `postgres`, for example with a registry
mirror when Docker Hub limits the pulls.

On Ubuntu, without Docker:

```bash
apt-get install -y postgresql postgresql-contrib
echo "max_prepared_transactions = 10" > /etc/postgresql/16/main/conf.d/kubiq.conf && pg_ctlcluster 16 main restart
su postgres -c "psql -c \"ALTER USER postgres PASSWORD 'pw'\""
mkdir -p /var/lib/postgresql/kubiq_ts && chown postgres:postgres /var/lib/postgresql/kubiq_ts
export DBX_TEST_PG_URL='postgres://postgres:pw@127.0.0.1:5432/postgres?sslmode=disable' DBX_TEST_PG_TABLESPACE_DIR=/var/lib/postgresql/kubiq_ts
cargo test -p kubiq-db --features drivers --lib postgres && cargo test -p kubiq-host --lib postgres_advanced_mode_end_to_end
```

`assist-apple` is off in `kubiq-app`'s `default`, so `check`, `clippy`, `test` and `verify` build the
host's stub assist backend and never touch `foundation-models` or its Swift bridge. `just assist`
type-checks the on-device backend outside `verify`, because it costs a Swift toolchain, the macOS 26
SDK and a minute of `swiftc`. `just dev`, `just verbose`, `just build` and the `bundle` recipes name the feature, so a running or
bundled Kubiq has the real backend.

### Packaging

| Command | Does |
|---|---|
| `just icns` | Build `target/AppIcon.icns` from the logo in `assets/` — the ten representations an `.iconset` needs, assembled by `iconutil` |
| `just bundle` | Assemble `target/Kubiq.app`: release build of the binary, `AppIcon.icns`, and `_tools/Info.plist`. macOS-only, unsigned, for a local `.app` |
| `just bundle-fast` | The same release on GPUI Fast with NSH views (`D340`, `D341`). `just nsh=off bundle-fast` leaves them out. macOS: `target/Kubiq Fast.app`. Windows: `target/kubiq-fast-windows-x86_64/`, PowerShell only. It does not replace the output of `just bundle` or `just bundle-win`. It needs this repository only |
| `just bundle-win` | Assemble `target/kubiq-windows-x86_64/`: the release build's `kubiq.exe`, with `res/AppIcon.ico` embedded as its icon, `help.bundle` and `WebView2Loader.dll`. Windows-only, PowerShell |
| `just bundle-linux` | Assemble `target/kubiq-linux-x86_64/`: the release build's `kubiq`, `help.bundle` beside it, and `kubiq.png` from `assets/logo-white-on-blue.png`. Linux-only |

`just bundle` requires macOS and Xcode's command line tools for `iconutil`. The bundle is unsigned
and carries no hardened-runtime entitlements, so it launches locally but is not ready to distribute.

`just bundle-win` is the Windows counterpart — no icon-assembly step, because the icon is not a side
file: `crates/kubiq-app/build.rs` links `res/AppIcon.ico` into the executable through
`res/kubiq-app.rc`, using `windres` on the GNU toolchain and `rc.exe` on MSVC, and the `cfg(windows)`
gate keeps it out of macOS builds. `AppIcon.ico` is generated from `assets/logo-white-on-blue.png`
at 16 through 256 pixels. The recipe also copies `help.bundle` and `WebView2Loader.dll` beside the
executable.

On Windows the Justfile runs recipes and backticks in PowerShell (`set windows-shell`), so it needs
no POSIX shell. A Windows recipe carries the `[windows]` attribute and PowerShell syntax. The
recipes `dev`, `dev-fast`, `build`, `build-fast`, `bundle-win` and `bundle-fast` run there. The
version comes from `_devops/scripts/bundle-version.ps1`, the PowerShell port of
`bundle-version.sh`.

`.github/workflows/create-release.yml` is the one release entry point; the three platform workflows
and the drone workflow are `workflow_call` only. A run computes a channel, builds each selected
platform and the drones, uploads workflow artifacts, and one `publish` job creates a single GitHub release carrying every platform built and
the signed update manifest. The release is created if at least one requested platform succeeded, with a warning naming each
that did not; it is skipped only when every requested one failed. An unrequested platform is
skipped. Nothing is ever
deleted, moved or force-pushed: every nightly is a new prerelease under a new tag.

| Channel | Trigger | Tag | Version | Release |
|---|---|---|---|---|
| stable | tag `vX.Y.Z` | `vX.Y.Z` | `X.Y.Z` | normal |
| beta | tag `vX.Y.Z-<pre>` | same | without the `v` | prerelease |
| nightly | a manual run only | `nightly-YYYYMMDD-HHMM` | `<kubiq-app version>-nightly.YYYYMMDDHHMM` | prerelease "Nightly …" |

A manual `workflow_dispatch` takes one checkbox each for `macos`, `windows`, `linux` and `drone`, all
on by default, at least one required — and `channel` (default `nightly`); a tag push builds all four.
`stable` and `beta` must run on a matching tag ref or the `meta` job fails. The version reaches the build as
`KUBIQ_VERSION`, with `KUBIQ_CHANNEL` and `KUBIQ_UPDATE_PUBKEY` (the `UPDATE_PUBLIC_KEY` variable) read by
the app through `option_env!`; `just bundle` stamps `CFBundleShortVersionString` (the `X.Y.Z` core) and
`CFBundleVersion` (the full string) into the `Info.plist` copy. The macOS floor is 14.0 in two
places that must agree: `LSMinimumSystemVersion` in `_tools/Info.plist`, and
`MACOSX_DEPLOYMENT_TARGET` under `[env]` in `.cargo/config.toml` (here and at the Studio root), so
the compiled code targets what the bundle declares — wry's `mac-proxy` needs macOS 14 symbols.

| Platform | Artifacts | Built by |
|---|---|---|
| macOS | `Kubiq-macos-arm64.zip` (what the updater downloads), `Kubiq-macos-arm64.dmg` (signed and notarized like the app) | `release-macos.yml` |
| Windows | `Kubiq-windows-x86_64.zip`, `Kubiq-Setup-x86_64.exe` — per-user Inno Setup installer, silent with `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CURRENTUSER` | `release-windows.yml`, `_devops/windows/kubiq.iss` |
| Linux | `Kubiq-linux-x86_64.tar.gz` — the `bundle-linux` folder, built on `ubuntu-22.04` for the oldest glibc a runner offers | `release-linux.yml` |
| Drones | `Kubiq-drone-<triple>.tar.gz`, or `.zip` for Windows, for five triples: `x86_64` and `aarch64` Linux (GNU), `aarch64` and `x86_64` macOS, `x86_64` Windows (MSVC) | `release-drone.yml` |
| Release | `SHA256SUMS` over all of the above | `create-release.yml` |

`publish` then writes `<channel>.json` with `_devops/scripts/channel-manifest.py` (a platform key,
`macos-aarch64` or `windows-x86_64`, is present only if built; each carries `url`, `sha256`, `size`;
Linux has no key, because `platform_key` offers it no updates, so a Linux-only run skips the manifest),
signs it with `minisign -S`, and uploads both it and `<channel>.json.minisig` to the fixed `channels`
release (created on first use, replaced with `--clobber`). Without `UPDATE_SIGNING_KEY` the release
still ships and the manifest is skipped with a warning.

| Secret / variable | Used for |
|---|---|
| `MACOS_CERT_P12`, `MACOS_CERT_PASSWORD`, `MACOS_SIGN_IDENTITY` | Signing the `.app` and `.dmg` |
| `APPLE_ID`, `APPLE_TEAM_ID`, `APPLE_APP_PASSWORD` | Notarizing and stapling |
| `UPDATE_SIGNING_KEY`, `UPDATE_SIGNING_PASSWORD` | The minisign secret key file's contents, and its password |
| variable `UPDATE_PUBLIC_KEY` | The minisign public key line, baked into the build |

Make the update key pair with `minisign -G -p kubiq.pub -s kubiq.key`.

The macOS workflow signs the `.app` after `help.bundle` is in `Contents/Resources`, in one of three
modes picked by the secrets set. `MACOS_CERT_P12` (a `.p12`, base64), `MACOS_CERT_PASSWORD` and
`MACOS_SIGN_IDENTITY` (the certificate's common name) sign it with the hardened runtime; adding
`APPLE_ID`, `APPLE_TEAM_ID` and `APPLE_APP_PASSWORD` — which needs a Developer ID Application
certificate — also notarizes, staples and checks it with `spctl`, and a rejected submission fails
the job. A self-signed code-signing certificate gives the "unidentified developer" prompt (Privacy
& Security → Open Anyway); no certificate gives an ad-hoc signed bundle, never a "damaged" one.
Make a self-signed one with `openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=Kubiq"
-addext keyUsage=critical,digitalSignature -addext extendedKeyUsage=critical,codeSigning -keyout
k.pem -out c.pem`, then `openssl pkcs12 -export -legacy -inkey k.pem -in c.pem -out kubiq.p12` and
`base64 -i kubiq.p12`; the identity is then `Kubiq`.

### Documentation

| Command | Does |
|---|---|
| `just docs-lint [paths]` | The mechanical checks over `_docs/` |
| `just docs-touched [paths]` | Which documents your change owes an update. No arguments reads the working diff |
| `just docs-index` | Regenerate the catalogue in the index and the tree in the code map |
| `just docs-check` | Fail if a generated block is stale, without writing |
| `just docs-drift` | Documents whose anchored files moved after they were last verified |
| `just docs-graph` | The `depends_on` graph: roots, isolated documents, over-connected hubs |
| `just diagram <source>` | Render one diagram source to PNG. with `.claude/excalidraw.py` |

What the check ids mean, and what to do about each, is in `_docs/_meta/librarian.md`.

### Harness protocols

| Command | Does |
|---|---|
| `just codex-schema-diff [--write]` | Regenerate the installed `codex app-server`'s schema and diff its method set against `crates/agent-manager/tests/fixtures/codex-app-server/methods.txt`; `--write` replaces the snapshot once `io/codex.rs` has been checked against it |

### Icons

| Command | Does |
|---|---|
| `just icons-check` | The mechanical rules of the icon set: registry, spec and ink |
| `just icons-gen` | Write `crates/kubiq/src/ui/kit/icons.rs` from the registry |
| `just icons-sheet [args]` | A review sheet for named icons or a category |
| `just icons-adopt [args]` | Copy a shipped icon into the tree as one of ours |
| `just icons-variants [args]` | Compare the competing takes in `assets/icons/variants/` |
| `just icons-audit [args]` | The whole set, one contact sheet per category |
| `just icons-dupes` | Icons that look like each other |

### Developer analysis

| Command | Does |
|---|---|
| `just teamsim [args]` | `_tools/teamsim/teamsim.py`: render the arrangements of the Teams graph as PNG files |
| `just tape-subagents [args]` | When each subagent in a tape spawned and stopped, and what it cost |
| `just tape-subagents-json [args]` | The same analysis, as JSON |

### Web assets

| Command | Does |
|---|---|
| `just web-assets [args]` | Re-snapshot the Excalidraw mirror from jsDelivr and rewrite the host's hash manifest |
| `just web-assets-verify` | Re-fetch every file in that manifest and report CDN drift |
| `just web-assets-drawio [args]` | Re-snapshot the draw.io mirror and rewrite its own hash manifest |
| `just web-assets-verify-drawio` | The drift check, against the draw.io manifest |
| `just web-assets-canvas [args]` | Rewrite the manifest of the four canvas packs from the npm tarballs |
| `just web-assets-verify-canvas` | The drift check, against the manifest of the packs |
| `just canvas-walls [args]` | Attack a canvas stage in the installed Playwright Chromium, and fail on a leak (`D295`). `just canvas-walls ""` prints an address to open in another browser |

The snapshots are taken when the pinned version of a tenant changes, never at runtime, and downloads
land in a scratch directory outside the tree. Excalidraw's manifest is generated by walking its
`dist/prod` off jsDelivr; draw.io's has no npm package to walk — its webapp is mirrored from the
`jgraph/drawio` GitHub repository's tree at a tag, because jsDelivr refuses to list a package that
large, and its own hashes are taken at snapshot rather than read from the source, since GitHub
publishes none either. The hashes of the canvas packs come from the npm tarballs, after each
tarball matched the integrity value of the registry. So a pack lists no file that jsDelivr makes itself.
`_tools/webassets.py snapshot --tenant {excalidraw,drawio,canvas}` is the one script behind these six recipes; `verify` reads whichever manifest `--out` names and needs no
tenant of its own. `web-assets-verify` and `web-assets-verify-drawio` are the cheap check for the one
event worth failing on: the upstream source changing a file at the pinned version or hash underneath
the manifest the repository is committed to.

### Help content

| Command | Does |
|---|---|
| `just help-check` | Validate `help/` — frontmatter, unique ids, links, images, context keys, nav reachability |
| `just help-icons` | Export every drawn icon (or the named ones) as a tinted 28px PNG into `help/img/ui/` — `_tools/icons.py export` |
| `just help-bundle` | Validate, then write `target/help/help.bundle` |
| `just help-clean` | Remove `target/help/` |

`_tools/helpbundle.py` is the one script behind all three, and it is the whole build: no `build.rs`
and no `cargo` step knows help exists (`D146`). `help-check` is part of `just verify` and passes
trivially when there is no `help/` tree, so a clone that has never built the content still verifies.
`help-bundle` writes one `KUBQBND1` archive — the same format the vendor bundles use — carrying every
page, every image and a derived `catalog.json`. `dev`, `dev-fast`, `verbose`, `build`,
`build-fast`, `bundle`, `bundle-fast`, `bundle-win` and `bundle-linux` all depend on `help-bundle`, so
the archive is rebuilt before any of them runs. The `bundle` recipes then copy `target/help/help.bundle` beside the binary. The recipe is the
dependency, not a separate step. A tree with no `help/` content still builds and opens a help panel
that says so.

`--out-dir DIR` overrides the default `target/help`. A workspace that builds this tree into a
`target/` one level up passes its own.

### Third-party licences

| Command | Does |
|---|---|
| `just licenses` | Regenerate `assets/third-party.json` from `Cargo.lock` |
| `just licenses-check` | Fail if the committed file is stale, naming the packages added, removed or changed |

`_tools/licenses.py` is the one script behind both. It reads `cargo metadata --locked` (offline first,
online when a crate has to be fetched), keeps every package reachable from a workspace member through
normal and build edges on any target — dev-only edges are skipped — and drops the workspace's own
crates; a vendored third-party crate such as `vendor/gpui-terminal` stays. Per package it writes the
SPDX expression, one `spdx.org` link per licence id, a link to the licence file (docs.rs for
crates.io, the GitHub blob for a git dependency), the first real `Copyright` line in that file, the
repository, homepage and authors. The output is sorted and carries no timestamp, so an unchanged
`Cargo.lock` regenerates to a zero diff. The file is committed and the interface embeds it with
`include_bytes!` for the About modal's Open source tab. `build`, `build-fast`, `bundle`, `bundle-win` and
`bundle-fast` depend on `licenses`, so building regenerates it; `licenses-check` is the cheap staleness test and is not part
of `just verify`. The web-panel vendor mirrors are not listed. The bundle of a canvas pack holds the licence
text of each of its libraries.

### Reading the tree

| Command | Does |
|---|---|
| `just dump <target>…` | Print every file the targets name, each under a header saying where it came from. A target is a path, a glob, a directory, or `path:start-end` |
| `just dump-list <target>…` | What those targets hold and what printing them would cost — a file, its line count and its size — without printing any of it |
| `just dump-outline <target>…` | The declaration lines and the module header only, for a suffix `_tools/dump.py` knows: Rust, Python, JavaScript, TypeScript, TOML, Markdown |

It reads a corner of the tree in one command. Every run stops at `--max-total` lines (6000 by
default) and says what it did not print. `--max-lines` caps each file, `--grep RE` keeps only the
files whose text matches, `-x PAT` drops paths, and `--plain` drops the line numbers. Build output,
`vendor/`, `.git/`, `_data/` and any file with a NUL byte are skipped unless `--all` says otherwise.
It never writes.

### Housekeeping

`just clean` removes build output, `just update` updates dependencies, `just audit` checks them for
advisories.

## Before a change lands

1. `just verify` passes.
2. `just docs-touched` names no document you left unverified.
3. Anything unresolved has a line in [`../backlog.md`](../backlog.md).

A green build with stale documentation is the failure this library exists to prevent.

## Adding a command

Add the recipe to the Justfile with a one-line comment above it. `just --list` prints that comment
as the help text. Add its row to the table above in the same commit. A recipe always fronts a script
under `_tools/`.

## Environment

Kubiq resolves one config root, and everything it remembers between runs lives under it — the
project catalogue, per-project view state, and the caches. The order is `--config-root`, then
`KUBIQ_CONFIG_DIR`, then the nearest `kubiq.toml` walking up from the working directory, then
`~/.config/kubiq`. A `kubiq.toml` is a bootstrap file and says one thing, `config_root`; this
repository commits one pointing at `_data/config`, which is ignored by git, so running from a
checkout never touches the catalogue a user works with all day. A malformed one is an error, not a fallback. The status bar says when the root is not the default.

At the start of a run, before any thread starts, Kubiq raises the soft limit on open files to 10240 on Unix. It never lowers a higher limit and never changes the hard limit. It also caps libgit2 at 64 open pack files. A harness inherits the raised soft limit.

These variables affect a run:

| Variable | Effect |
|---|---|
| `RUST_LOG` | Log filter, through `tracing-subscriber`. `just verbose` sets it to `debug` |
| `CARGO_TARGET_DIR` | Redirects build output, useful when disk is tight |
| `KUBIQ_CONFIG_DIR` | The config root, below `--config-root` and above a `kubiq.toml` |
| `KUBIQ_VERSION` | The bundle version baked into the binary. Set it to pin a build to a known string; left unset, the Justfile computes one |
| `KUBIQ_TOUR` | A directory. The first window walks every screen and writes `<nn>-<name>.png` there (`app/tour.rs`). It needs a GPU device |
| `KUBIQ_TOUR_QUIT`, `KUBIQ_TOUR_ONLY`, `KUBIQ_TOUR_SIZE` | Shape a tour: `1` quits when it ends, comma-separated substrings a step's name must contain (files keep their full-tour number), and a `<w>x<h>` window size in logical pixels |

The Justfile exports `KUBIQ_VERSION` from `_devops/scripts/bundle-version.sh`, so every cargo
invocation carries it into `option_env!("KUBIQ_VERSION")` (the `version` module in
[`architecture.md`](./architecture.md) reads it). The script's precedence: `KUBIQ_VERSION` from the
environment, verbatim; else the `v` git tag on a clean, tagged `HEAD`; else, with no git,
`dev-<cargo version>-<UTC timestamp>`; else `dev-<UTC timestamp>-<8-char git hash>`.

Harness configuration is the embedded library's business, including every environment variable it
sets for a run. Those live with that crate — see [`agent-manager.md`](./agent-manager.md).

## When an agent cannot run a tool

An agent that reports `cargo: operation not permitted`, `python: operation not permitted` or an `ls`
that cannot list a directory the user can list rarely has a broken installation. The confinement
policy answers a question nobody told it about: the shipped layers grant a toolchain's **default**
location, and this machine put it somewhere else. The runbook below takes about two minutes and ends
in a line in `environment.toml`.

### Read the failure first

The wording says which half of the problem it is, and they have opposite fixes.

| What the agent saw | What it means | Where the fix is |
|---|---|---|
| `operation not permitted`, from the shell or from `ls` | The policy denied the path. The binary is there and the run cannot reach it | `environment.toml`, below |
| `command not found` | Nothing was denied — the name is not on the run's `PATH` | `PATH` in `environment.toml`, or `agent_commands` in Settings for a harness binary |
| `cannot find GOROOT`, `DOTNET_CLI_HOME not set`, `.. is not a directory` | The tool ran and could not find its own root. A variable is missing, not a grant | The `[env]` table |
| On Windows, `dotnet restore` fails with `Value cannot be null. (Parameter 'path1')`, or `dotnet build` hangs with every MSBuild node idle | A session variable isol8 does not pass (`ProgramData`, `SystemDrive`, …), or MSBuild's `\\.\pipe\MSBuild<pid>` pipes denied | `WINDOWS_ENV_PASS` and the generated `toolchains/dotnet` layer in `crates/agent-manager/src/isolate.rs`; restart Kubiq |
| The harness hangs on its splash screen, with no error | A denied lookup the harness blocks on, not a path | `DEV_LAYERS` in `crates/agent-manager/src/isolate.rs` |
| A confined `swift` or `xcodebuild` is denied | isol8's `integrations/xcode` layer is in `BROKEN_LAYERS`, so the SDK and toolchain paths are named by hand | `APPLE_SDK_RO_ROOTS` / `APPLE_RW_HOME_ROOTS` in `crates/agent-manager/src/isolate.rs` |
| `framework 'FoundationModels' not found`, or `unable to load standard library`, from a build pulling in `foundation-models` (`assist-apple`) — `just dev`, `just verbose`, `just build`, `just bundle`, `just bundle-win`, `just apple` or `just assist` | The Swift/clang module cache or SwiftPM's home symlinks are denied, so `swiftc` cannot load the SDK's frameworks | `~/.cache/clang` and `~/.swiftpm` are in `APPLE_RW_HOME_ROOTS`; re-restart Kubiq |
| `swift build` fails with `sandbox-exec: sandbox_apply: Operation not permitted` even with the SDK granted | SwiftPM shells out to `sandbox-exec` itself when it recompiles a manifest, and a sandbox cannot nest | `swift build --disable-sandbox`, or warm the SwiftPM manifest cache with an unconfined build first |

Confirm the run is confined first: `env | grep ISOL8_SANDBOXED` in the pane prints
`ISOL8_SANDBOXED=1`. Kubiq also logs `confined` for the spawn.

### Ask the tool what it needs, outside the pane

**A sandbox cannot nest, so nothing inside a confined pane can test a policy.** Every command in
this step belongs in an ordinary terminal, in a login shell — which is also the environment that
still has the variables a GUI launch of Kubiq lost.

```
which -a cargo                 # every path the name resolves through
readlink -f "$(which cargo)"   # a shim's real target: isol8 does not follow it for you
env | grep -E 'CARGO_HOME|RUSTUP_HOME|PYENV_ROOT|GO(ROOT|PATH|MODCACHE)|JAVA_HOME|SDKMAN_DIR'
```

Three answers matter: where the binary is, where the tool **writes** (a registry, a module cache, a
package store) and which variable names that root. Every absolute directory on the run's `PATH`
carries a read-only grant, so what a build writes to is what has to be named.

### Name it in `environment.toml`

`<config root>/environment.toml`, the machine's own description —
[`agent-manager.md`](./agent-manager.md) owns the format, and this is the decision it turns on:

- **The tool has a standard variable** — `CARGO_HOME`, `RUSTUP_HOME`, `GOROOT`, `GOPATH`,
  `GOMODCACHE`, `PYENV_ROOT`, `MISE_DATA_DIR`, `NPM_CONFIG_PREFIX`, `JAVA_HOME`, `DOTNET_ROOT`,
  `PUB_CACHE` and their siblings in `TOOLCHAIN_ROOT_VARS`. Put it in `[env]` with an **absolute**
  path. That is one line for both halves of the answer: the run gets the variable, and the isolate
  stage grants what it names, writable or not according to that table.
- **It has none** — a Flutter SDK, a vendored toolchain, a shared cache on another volume. Add a
  `[[grants]]` block with `write = true` only when the tool genuinely writes there. Flutter does,
  into its own `bin/cache`; an SDK tree usually does not.

Then restart Kubiq: it reads the file once, at startup. A grant on a path that does not exist yet is
inert, not an error, so a cache root can be granted before its first use.

### When it is still denied

Reach for the policy itself rather than for another grant.

```
isol8 @diag -- cargo --version                    # what a denial was, in isol8's own words
isol8 --show-policies -- cargo --version | less   # the merged layer stack and every rendered grant
```

Two failures look like a missing grant and are not. A **shim pointing outside** a granted tree needs
its target granted too — isol8 grants a subtree, it does not follow a symlink out of one. A **layer
in `BROKEN_LAYERS`** takes the whole policy down rather than its own feature, so a run that stopped
starting at all after a layer was added is that, and `crates/agent-manager/src/isolate.rs` documents
each one.

Turning isolation off in Settings is a diagnosis, not a fix. The answer is still a line in
`environment.toml`, and leaving it off gives every agent the whole machine.

## Related docs

- [`project-structure.md`](./project-structure.md) — what each folder and crate is
- [`agent-manager.md`](./agent-manager.md) — the library's own commands and configuration
- `_docs/_meta/authoring.md` — the documentation duty `docs-touched` enforces
