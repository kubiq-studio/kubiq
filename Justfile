# Kubiq — every command anyone runs. Reference: _docs/tech/operations.md

# On Windows, recipes and backticks run in PowerShell, not sh. A Windows recipe carries the
# `[windows]` attribute and PowerShell syntax.
set windows-shell := ["powershell", "-NoLogo", "-NoProfile", "-Command"]

# The bundle version baked into the footer — env override, else derived from git.
# See _devops/scripts/bundle-version.sh and its PowerShell port bundle-version.ps1.
export KUBIQ_VERSION := if os_family() == "windows" { `powershell -NoLogo -NoProfile -ExecutionPolicy Bypass -File _devops/scripts/bundle-version.ps1` } else { `_devops/scripts/bundle-version.sh` }

# The NSH views of a space in the Fast recipes (D341): `on`, or `off` for GPUI Fast alone.
# `just nsh=off build-fast`. Stock GPUI has no NSH, so the other recipes do not read it.
nsh := "on"
fast := if nsh == "on" { "nsh" } else if nsh == "off" { "gpui-fast" } else { error("nsh must be 'on' or 'off'") }

# The scripts that a build can do without run through `uv`: the help content, the licence list and the
# macOS icon. `auto` skips them when `uv` is not on PATH, and `off` always skips them: `just uv=off build`.
# The environment carries the value to a nested `just` and to the scripts.
uv := env("KUBIQ_UV", "auto")
export KUBIQ_UV := if uv =~ '^(auto|off)$' { uv } else { error("uv must be 'auto' or 'off'") }
uv_run := if os_family() == "windows" { "powershell -NoLogo -NoProfile -ExecutionPolicy Bypass -File _devops/scripts/uv-run.ps1" } else { "_devops/scripts/uv-run.sh" }

# List the recipes
default:
    @just --list

# ── the application ────────────────────────────────────────────────

# Run Kubiq
dev: help-bundle
    cargo run -p kubiq-app --features assist-apple

# Run Kubiq on GPUI Fast, with NSH views unless `nsh=off` (D340, D341). Never beside a stock Kubiq on the same config root.
# The engines are exclusive: the defaults go off, and come back with `nsh` or `gpui-fast` for `gpui-pre`. `nsh` names GPUI Fast
dev-fast: help-bundle
    cargo run -p kubiq-app --no-default-features --features {{fast}},assist-apple,quickjs,html-figures,elk

# Run Kubiq with debug logging
verbose: help-bundle
    RUST_LOG=debug cargo run -p kubiq-app --features assist-apple

# Build the whole workspace for release
build: help-bundle licenses
    cargo build --workspace --release --features kubiq-app/assist-apple

# Build the application for release on GPUI Fast, with NSH views unless `nsh=off` (D340, D341). Only `kubiq-app`: the workspace's defaults
# name stock GPUI, and the engines are exclusive
build-fast: help-bundle licenses
    cargo build -p kubiq-app --release --no-default-features --features {{fast}},assist-apple,quickjs,html-figures,elk

# Build the macOS application icon from the logo in assets/
icns:
    uv run _tools/icns.py

# Assemble Kubiq.app in target/ — icon, binary, Info.plist
bundle: help-bundle licenses && (_mac-app "target/Kubiq.app")
    cargo build -p kubiq-app --release --features assist-apple

# Assemble "Kubiq Fast.app" in target/ — GPUI Fast, with NSH views unless `nsh=off` (D340, D341). Never beside a stock Kubiq
[macos]
bundle-fast: build-fast (_mac-app "target/Kubiq Fast.app")

# Put target/release/kubiq in a macOS .app
_mac-app app:
    {{uv_run}} "the application icon" _tools/icns.py
    rm -rf "{{app}}"
    mkdir -p "{{app}}/Contents/MacOS" "{{app}}/Contents/Resources"
    cp target/release/kubiq "{{app}}/Contents/MacOS/kubiq"
    [ ! -f target/AppIcon.icns ] || cp target/AppIcon.icns "{{app}}/Contents/Resources/AppIcon.icns"
    cp _tools/Info.plist "{{app}}/Contents/Info.plist"
    # Stamp the version: short = X.Y.Z core (kept as-is for dev-… builds), build = the full string
    v="{{KUBIQ_VERSION}}"; v="${v#v}"; core="${v%%[-+]*}"; \
        case "$v" in dev-*) ;; *) /usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $core" "{{app}}/Contents/Info.plist";; esac; \
        /usr/libexec/PlistBuddy -c "Set :CFBundleVersion $v" "{{app}}/Contents/Info.plist"
    # The help bundle ships inside the .app, where `help::resolve` looks first after the override
    [ ! -f target/help/help.bundle ] || cp target/help/help.bundle "{{app}}/Contents/Resources/help.bundle"
    @echo "Done at $(date)"

# Assemble the Windows release in target/kubiq-windows-x86_64/ — the .exe, help.bundle and WebView2Loader.dll
[windows]
bundle-win: help-bundle licenses && (_win-dir "target/kubiq-windows-x86_64")
    cargo build -p kubiq-app --release --features assist-apple

# Assemble target/kubiq-fast-windows-x86_64/ — GPUI Fast, with NSH views unless `nsh=off` (D340, D341). Never beside a stock Kubiq
[windows]
bundle-fast: build-fast (_win-dir "target/kubiq-fast-windows-x86_64")

# PowerShell recipe. The webview2-com-sys build script downloads the DLL into its OUT_DIR, and
# Windows looks for it next to the executable at launch.
# Remove-Item is guarded with Test-Path: `-Command` exits 1 after a silenced non-terminating error.
# The DLL is found with -Recurse -Filter, because a wildcard path is unreliable under `-Command`.
#
# Put target/release/kubiq.exe in a Windows release directory
[windows]
_win-dir dir:
    if (Test-Path {{dir}}) { Remove-Item -Recurse -Force {{dir}} }
    New-Item -ItemType Directory -Force {{dir}} | Out-Null
    Copy-Item target/release/kubiq.exe {{dir}}/kubiq.exe
    if (Test-Path target/help/help.bundle) { Copy-Item target/help/help.bundle {{dir}}/help.bundle }
    Get-ChildItem target/release/build -Recurse -Filter WebView2Loader.dll | Where-Object { $_.FullName -match 'x64' } | Select-Object -First 1 | Copy-Item -Destination {{dir}}/

# Assemble the Linux release in target/kubiq-linux-x86_64/ — the binary, help.bundle beside it
bundle-linux: help-bundle
    cargo build -p kubiq-app --release --features assist-apple
    rm -rf target/kubiq-linux-x86_64
    mkdir -p target/kubiq-linux-x86_64
    cp target/release/kubiq target/kubiq-linux-x86_64/kubiq
    [ ! -f target/help/help.bundle ] || cp target/help/help.bundle target/kubiq-linux-x86_64/help.bundle
    cp assets/logo-white-on-blue.png target/kubiq-linux-x86_64/kubiq.png

# ── the harness library ────────────────────────────────────────────

# Run the `am` CLI: `just am claude --print-config`
am *ARGS:
    cargo run -p agent-manager -- {{ARGS}}

# Build agent-manager's core the way an embedder consumes it
core:
    cargo build -p agent-manager --no-default-features

# ── the boundary ───────────────────────────────────────────────────

# The host draws nothing: no GPUI crate may reach its dependency tree
host:
    cargo build -p kubiq-host --all-targets
    @! cargo tree -p kubiq-host -e no-dev --prefix none | grep -q '^gpui' \
        || { echo "the host draws: a gpui crate is in its tree"; exit 1; }

# The lean host a drone links: no version control, no index, no harness library, no listener and
# nothing that talks to a desktop. What is left is a machine's terminal, its files and its facts.
relay:
    cargo build -p kubiq-host --no-default-features --all-targets
    @! cargo tree -p kubiq-host --no-default-features -e normal,build --prefix none \
        | awk '{print $1}' | sort -u \
        | grep -qxE 'git2|tantivy|rusqlite|agent-manager|isol8|notify-rust|trash|ureq|rustls|tiny_http|gpui' \
        || { echo "the lean host is not lean: a gated crate reached its tree"; exit 1; }

# The interface names the protocol and never the host, and never a type size of its own
ui:
    cargo build -p kubiq --all-targets
    @! cargo tree -p kubiq -e no-dev --prefix none | grep -q '^kubiq-host' \
        || { echo "the interface names the host"; exit 1; }
    # The interface opens no connection: `kubiq-db`'s `drivers` and `kubiq-http`'s `client` features
    # are the host's alone, so no engine crate and no HTTP client may reach `-p kubiq`'s tree.
    @! cargo tree -p kubiq -e no-dev --prefix none | awk '{print $1}' \
        | grep -qxE 'rusqlite|mysql|tiberius|sqlx-core|ureq' \
        || { echo "the interface links a database driver or an HTTP client"; exit 1; }
    # `theme.rs` is the one file allowed to name a size. `text_size(px(font))`, where the size is
    # computed from the project's zoom, is legitimate — hence the digit.
    @! grep -rqE 'text_size\(px\([0-9]' crates/kubiq/src \
        || { echo "a literal type size outside theme.rs — use theme::font(Family, Role)"; exit 1; }
    # The same rule for icons. The component library's `Size` enum is discrete and does not follow
    # the UI scale, so an icon drawn at a size of its own is `Size::Size(theme::icon_*())`.
    @! grep -rqE '(with_size\(px\(|Size::Size\(px\()[0-9]' crates/kubiq/src \
        || { echo "a literal icon size outside theme.rs — use theme::icon_sm/icon_md/icon_lg"; exit 1; }

# The interface and the application also compile on GPUI Fast (D340). The first line checks the tests
# too. The others check the branches that exist only without the test platform, without and with NSH.
ui-fast:
    cargo check -p kubiq --no-default-features --features html-figures,nsh-test --all-targets
    cargo check -p kubiq-app --no-default-features --features gpui-fast,quickjs,html-figures,elk
    cargo check -p kubiq-app --no-default-features --features nsh,quickjs,html-figures,elk

# ── checks ─────────────────────────────────────────────────────────

# The app compiles with no `ui` feature — no `use` escapes `#[cfg(feature = "ui")]` into a headless
# build. Studio's root Justfile has its own `headless`, routed through `--manifest-path
# kubiq/Cargo.toml` because `kubiq-app` is a patched non-member there; here it is a plain workspace
# member, so no manifest path is needed.
headless:
    cargo check -p kubiq-app --no-default-features --all-targets
    @! cargo tree -p kubiq-app -e no-dev --prefix none --no-default-features | grep -q '^gpui' \
        || { echo "the headless base draws: a gpui crate is in its tree"; exit 1; }

# The on-device model is Apple's: `foundation-models` may reach a macOS tree and no other. It
# needs a Swift toolchain and the macOS 26 SDK to build, so a Linux or Windows build that pulled
# it in would fail at its build script — a broken port, reported as a compiler error in a crate
# nobody on that platform asked for. Resolution alone answers this, so neither toolchain has to
# be installed to run it.
apple:
    @cargo tree -p kubiq-app -e normal,build --features assist-apple \
        --target aarch64-apple-darwin --prefix none \
        | grep -q '^foundation-models' \
        || { echo "the on-device backend is gone: foundation-models is not in the macOS tree"; exit 1; }
    @for triple in x86_64-unknown-linux-gnu x86_64-pc-windows-msvc; do \
        ! cargo tree -p kubiq-app -e normal,build --features assist-apple \
            --target $triple --prefix none \
            | grep -q '^foundation-models' \
            || { echo "foundation-models reached the $triple tree: the backend is not macOS-only"; exit 1; }; \
    done

# Type-check everything, tests and examples included
check:
    cargo check --workspace --all-targets
    # And with nothing on. The developer loop already runs without `assist-apple`; this is what
    # covers `quickjs` off too, where the script facade reports itself unavailable.
    cargo check -p kubiq-app --no-default-features --all-targets

# Not in `verify`: `assist-apple` compiles a Swift bridge, so it wants a Swift toolchain and the
# macOS 26 SDK, and it costs a minute of `swiftc` for a backend no test exercises. The developer
# loop builds the host's stub in its place; `just dev` is what runs the real thing.
#
# Type-check the on-device model backend — needs a Swift toolchain and the macOS 26 SDK
assist:
    cargo check -p kubiq-app --features assist-apple --all-targets

# Lint, warnings are errors
clippy:
    cargo clippy --workspace --all-targets -- -D warnings

# Format
fmt:
    cargo fmt --all

# Test. Stdin is closed: the PTY passthrough tests want a non-interactive one
test:
    cargo test --workspace < /dev/null

# Test the interface on GPUI Fast, and the NSH views (D340, D341)
test-fast:
    cargo test -p kubiq --no-default-features --features html-figures,nsh-test < /dev/null
    cargo test -p kubiq-spaces --features nsh --test nsh < /dev/null

# The live PostgreSQL suite on 13 to 18 in Docker: `just pg-matrix 13 18`, `--keep`, `--cmd '…'`
pg-matrix *ARGS:
    _devops/scripts/pg-matrix.sh {{ARGS}}

# The id registry: every SlotId string literal in the base lives in ext/ids.rs (D178)
slots-check:
    @! grep -rn 'SlotId::new("' crates/kubiq/src --include='*.rs' \
        | grep -v '^crates/kubiq/src/ext/' \
        || { echo "a SlotId literal outside crates/kubiq/src/ext/ — declare it as a const in ext::ids (D178)"; exit 1; }

# Settings guardrails: dimmed buttons, modals, ids in strings, bad pointers (settings-ux.md §8)
settings-lint:
    bash _tools/settings-lint.sh

# check + clippy + test + the crate boundary + docs-lint + help-check + the id registry lint + the settings lint
verify: check clippy test host relay ui ui-fast apple docs-lint help-check slots-check settings-lint

# Can a confined agent build? Run unconfined for a baseline, then under
# `am run <harness> --isolate -- bash _tools/toolchain-smoke.sh` and diff.
smoke:
    bash _tools/toolchain-smoke.sh

# ── documentation ──────────────────────────────────────────────────

# Lint _docs/ — L1, L2, L4, L5, L7, L9, L10
docs-lint *PATHS:
    uv run _tools/docs.py lint {{PATHS}}

# Regenerate the INDEX catalogue and the code map
docs-index:
    uv run _tools/docs.py index

# Fail if a generated block is out of date, without writing
docs-check:
    uv run _tools/docs.py index --check

# L3: documents whose anchored files moved after they were verified
docs-drift:
    uv run _tools/docs.py drift

# Which documents your change owes an update — no args reads the working diff
docs-touched *PATHS:
    uv run _tools/docs.py touched {{PATHS}}

# The installed Codex app-server's method set against the snapshot `io/codex.rs` was written to
codex-schema-diff *ARGS:
    python3 _tools/codex_schema.py {{ARGS}}

# The depends_on graph: roots, isolated documents, over-connected hubs
docs-graph:
    uv run _tools/docs.py graph

# Photograph the real window with no display (Linux, software Vulkan): PNGs in target/shots/
shots *ARGS:
    _tools/headless-shots.sh {{ARGS}}

# UX screenshots of the real window, seeded config root (Linux headless, macOS/Windows headed):
# `just ux-shots --only settings-,project- --size 1440x900 --size 1024x640` → target/ux-shots/
ux-shots *ARGS:
    python3 _tools/ux-shots.py {{ARGS}}

# Render a diagram: `just diagram _docs/design/wireframe-opus/02-session.excalidraw.yaml`
diagram SOURCE:
    uv run .claude/excalidraw.py to-image -i {{SOURCE}} -o {{without_extension(SOURCE)}}.png --scale 2

# Draw the Mermaid corpus (`crates/kubiq/tests/assets/mermaid/`) in light and dark, for a person to
# review: PNG and SVG files and `index.html` in target/mermaid-sheet/ (or $KUBIQ_MERMAID_SHEET)
mermaid-sheet:
    cargo test -p kubiq --test diagrams mermaid_sheet -- --ignored --nocapture

# ── icons ──────────────────────────────────────────────────────────

# The icon set's mechanical rules — registry, spec, ink. I01-I11
icons-check:
    uv run _tools/icons.py check

# Write crates/kubiq/src/ui/kit/icons.rs from the registry — `icons-check` fails if it is stale
icons-gen:
    uv run _tools/icons.py codegen

# A review sheet: `just icons-sheet pane-thinking`, or `just icons-sheet --category pane`
icons-sheet *ARGS:
    uv run _tools/icons.py sheet {{ARGS}}

# Copy a shipped icon in-tree as one of ours — no args fills every unfilled `adopted:` row
icons-adopt *ARGS:
    uv run _tools/icons.py adopt {{ARGS}}

# Compare the competing takes in assets/icons/variants/: `just icons-variants --category tool`
icons-variants *ARGS:
    uv run _tools/icons.py variants {{ARGS}}

# The whole set, one contact sheet per category — the periodic coherence pass
icons-audit *ARGS:
    uv run _tools/icons.py audit {{ARGS}}

# Icons that look like each other
icons-dupes:
    uv run _tools/icons.py dupes

# ── web assets ─────────────────────────────────────────────────────

# Re-snapshot the Excalidraw mirror from jsDelivr and rewrite the host's hash manifest
web-assets *ARGS:
    uv run _tools/webassets.py snapshot {{ARGS}}

# Re-fetch every file in that manifest and report CDN drift
web-assets-verify:
    uv run _tools/webassets.py verify

# Re-snapshot the draw.io mirror from jsDelivr's GitHub CDN and rewrite its hash manifest
web-assets-drawio *ARGS:
    uv run _tools/webassets.py snapshot --tenant drawio {{ARGS}}

# Re-fetch every file in the drawio manifest and report CDN drift
web-assets-verify-drawio:
    uv run _tools/webassets.py verify --out crates/kubiq-host/src/web_assets/manifest_drawio.rs

# Rewrite the manifest of the canvas packs from the npm tarballs
web-assets-canvas *ARGS:
    uv run _tools/webassets.py snapshot --tenant canvas {{ARGS}}

# Re-fetch every file of the canvas packs from the CDN and report drift
web-assets-verify-canvas:
    uv run _tools/webassets.py verify --out crates/kubiq-host/src/web_assets/manifest_canvas.rs

# Attack a canvas stage in Chromium and fail on a leak. Without --chromium it prints an address to open
canvas-walls *ARGS="--chromium":
    node _tools/canvas-walls.mjs {{ARGS}}

# ── help ───────────────────────────────────────────────────────────

# Validate help/ — passes trivially when it does not exist
help-check:
    uv run _tools/helpbundle.py check

# Export the icon set as tinted PNGs into help/img/ui/ — pass names to export only those
help-icons *names:
    uv run _tools/icons.py export {{names}}

# Validate help/, then write target/help/help.bundle. Skipped with no `uv`
help-bundle:
    {{uv_run}} "the help content" _tools/helpbundle.py bundle

# Remove target/help/
help-clean:
    uv run _tools/helpbundle.py clean

# ── licences ───────────────────────────────────────────────────────

# Regenerate assets/third-party.json — the About modal's Open source list — from Cargo.lock. Skipped with no `uv`: the committed file stays
licenses:
    {{uv_run}} "the licence list" _tools/licenses.py generate

# Fail if assets/third-party.json is stale against Cargo.lock
licenses-check:
    uv run _tools/licenses.py check

# ── the drone ──────────────────────────────────────────────────────

# Cross-build kubiq-drone for one triple, or every triple this toolchain has installed
drone-build TRIPLE="":
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -n "{{TRIPLE}}" ]; then
        cargo build -p kubiq-drone --release --target {{TRIPLE}}
        exit 0
    fi
    installed=$(rustup target list --installed)
    triples="x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu x86_64-unknown-linux-musl aarch64-unknown-linux-musl x86_64-apple-darwin aarch64-apple-darwin x86_64-pc-windows-msvc"
    for triple in $triples; do
        if echo "$installed" | grep -qx "$triple"; then
            cargo build -p kubiq-drone --release --target "$triple"
        else
            echo "skipping $triple — not installed (rustup target add $triple)"
        fi
    done

# Hash every locally built drone binary into the generated manifest
drone-manifest:
    uv run _tools/drone.py snapshot

# Re-hash each named binary on disk and report drift against the manifest
drone-manifest-verify:
    uv run _tools/drone.py verify

# ── the teams graph ────────────────────────────────────────────────

# Render the graph's arrangements as PNGs: `just teamsim --all-scenarios --algo all --sheet`
teamsim *ARGS:
    uv run _tools/teamsim/teamsim.py {{ARGS}}

# ── reading the tree ───────────────────────────────────────────────

# Print many files at once: paths, globs, directories, or `path:start-end`
dump *ARGS:
    @uv run _tools/dump.py {{ARGS}}

# What those targets hold, and what printing them would cost
dump-list *ARGS:
    @uv run _tools/dump.py --list {{ARGS}}

# Just the declaration lines and the module headers
dump-outline *ARGS:
    @uv run _tools/dump.py --outline {{ARGS}}

# ── reading a tape ────────────────────────────────────────────────

# When each subagent in a Kubiq tape spawned, stopped, was marked ended, and what it cost
tape-subagents *ARGS:
    @uv run _tools/tape-subagents.py {{ARGS}}

# The same analysis, as JSON
tape-subagents-json *ARGS:
    @uv run _tools/tape-subagents.py --json {{ARGS}}

# ── housekeeping ───────────────────────────────────────────────────

# Remove build output
clean:
    cargo clean

# Update dependencies
update:
    cargo update

# Audit dependencies for advisories
audit:
    cargo audit
