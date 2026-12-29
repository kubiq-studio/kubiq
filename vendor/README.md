# vendor/

Third-party crates carried in the tree.

- `gpui-terminal/` is a workspace member. It has its own README.
- `gpui/` and the six `gpui_*/` directories are patched copies of crates.io GPUI **0.3.0**.

Cargo compiles the patched copies in place of the registry crates through `[patch.crates-io]`.
The table is in `kubiq/Cargo.toml` and in the root `Cargo.toml` of the Studio workspace.
The Studio paths start with `kubiq/vendor/`. Keep the two tables in step.

The patched copies are not workspace members. The tests and lints of the base do not run theirs.

- `nsh-platform-gpui/` is a changed copy of crates.io NSH **0.11.1**, the part that draws in GPUI. The last
  section describes it.
- `nsh-package/` and `nsh-updater/` are changed copies of crates.io NSH **0.11.1**. A section below
  describes them.
- `quickjs-jit-sys/` is a changed copy of crates.io `quickjs-jit-sys` **0.15.3**, the QuickJS of NSH.
  A section below describes it.

## Why the GPUI crates are vendored

`Window::render_to_image() -> anyhow::Result<image::RgbaImage>` renders the last frame of a window
offscreen and reads it back. Upstream compiles it only for tests and for the `test-support` feature.
Upstream has no implementation for a live window on Linux.

Kubiq needs it in normal builds on macOS, Windows and Linux (X11 and Wayland). The `test-support`
feature adds the whole test platform to the binary, so Kubiq does not enable it. The patches remove
the gates and add the Linux implementation.

A `// kubiq-vendor:` comment marks each source change. A `# kubiq-vendor:` comment marks a
`Cargo.toml` change. `grep -rn kubiq-vendor vendor/gpui vendor/gpui_*` lists them.

Each copy differs from its registry crate only by its patch and by the missing `.cargo-ok` marker.

## Changes, per crate

Every `Cargo.toml` also sets `[lints.rust.warnings] level = "allow"`. A path dependency loses the
`--cap-lints allow` that Cargo gives to registry crates. Without this table, each build of GPUI
prints the upstream warnings.

| Crate | Change |
|---|---|
| `gpui` | `src/window.rs`: ungates `Window::render_to_image`. `src/platform.rs`: ungates `PlatformWindow::render_to_image` and `use image::RgbaImage`. |
| `gpui_platform_apple` | `src/metal_renderer.rs`: ungates `MetalRenderer::render_to_image`, `render_offscreen`, `read_texture_to_image` and their imports. |
| `gpui_platform_macos` | `src/window.rs`: ungates `MacWindow::render_to_image` and `use image::RgbaImage`. |
| `gpui_renderer_d3d11` | `Cargo.toml`: makes `image` a required dependency. `src/directx_renderer.rs`: ungates `D3D11Renderer::render_to_image` and its `windows` imports. |
| `gpui_platform_windows` | `src/window.rs`: ungates `WindowsWindow::render_to_image`. `src/graphics.rs`: ungates the stub for builds without the `d3d11` feature. |
| `gpui_renderer_wgpu` | `Cargo.toml`: makes `image` a required dependency. `src/wgpu_renderer.rs`: see below. |
| `gpui_platform_linux` | `Cargo.toml`: adds `image` for Linux and FreeBSD. `src/linux/x11/window.rs` and `src/linux/wayland/window.rs`: add `PlatformWindow::render_to_image`, which calls `WgpuRenderer::render_to_image`. |

The change to `gpui_renderer_wgpu/src/wgpu_renderer.rs` has three parts. All of them are native only.

- The `target_format` field is no longer limited to tests and benchmarks.
- `WgpuRendererCore::create_readback_target` and `WgpuRendererCore::read_texture_to_image` hold
  the code of `WgpuHeadlessRenderer`. The headless renderer now calls them.
- The new `WgpuRenderer::render_to_image` draws the scene into an offscreen texture at the current
  drawable size and reads it back.

## Redoing this on a GPUI bump

`patches/<crate>.patch` is a `diff -ruN` from the registry copy (`a/`) to the vendored copy (`b/`).
Apply it with `patch -p1` inside the crate directory.

1. Change the GPUI version in the manifests of the base. Let Cargo fetch the new crates into
   `$CARGO_HOME/registry/src/index.crates.io-*/`.
2. For each of the seven crates, replace `vendor/<crate>/` with a fresh copy of the registry
   directory and delete `.cargo-ok`.
3. Run `patch -p1 --no-backup-if-mismatch < ../patches/<crate>.patch` inside the copy. Correct each
   rejected hunk by hand. The table above gives the purpose of each one.
4. Make the patch files again. In an empty directory, make a link `a` to the registry copy and a
   link `b` to the vendored copy. Run `diff -ruN -x .cargo-ok a b > <crate>.patch`.
5. Update the lockfiles. Run `cargo metadata --manifest-path kubiq/Cargo.toml --format-version 1`.
   The Studio lock changes on its next build. Do not run `cargo update`. Then run `just lock-agrees`
   at the Studio root.
6. Run `just build` at the Studio root. Run `cargo check --target` for a Windows target and for a
   macOS target.

A check of a macOS target on a Linux host fails in `gpui_platform_apple`, because its build script
runs only on a macOS host. Make an empty `stitched_shaders.metal` file in the `OUT_DIR` that the
error names, with the `runtime_shaders` feature on. Then run the check again. This checks the Rust
code only.

If upstream ships `render_to_image` without the gate, delete the copy, its patch and its two
`[patch]` lines.

## quickjs-jit-sys

NSH (`D341`) runs its views on this fork of QuickJS. Kubiq also has `rquickjs-sys` for the scripts of the
spaces. Upstream gives a prefix to the C symbols that do not start with `JS_`. The other 255 collide with those
of `rquickjs-sys` at the link. This copy gives the prefix `qjsjit_` to them too:

- `build.rs`: the 255 names are in `PREFIXED_SYMBOLS`, and the note about the bundled bindings is gone.
- `src/bindings/*.rs`: each of them has `#[link_name = "qjsjit_…"]`.
- `Cargo.toml`: no test targets, and the lint table of the other copies.

The copy is smaller than the crate. It has no `tests/`, no `vendor/wasi-libc/` and the bindings of six targets
only: Linux (gnu), macOS and Windows (msvc), on x86-64 and on ARM64. Another target needs its bindings file.
`patches/quickjs-jit-sys.patch` has the changes of the files that stay.

On a bump of NSH, copy the new crate and apply the patch. Then compare the symbols of the two engines with
`nm`, and add each new `JS_*` symbol. If upstream gives a prefix to all symbols, delete the copy, its patch and
its `[patch]` lines.

## nsh-package and nsh-updater

The two crates check signed packages of NSH. Kubiq does not use them, but `nsh-platform-gpui` needs them.
Upstream asks for `ed25519-dalek` `3`. The RDP client of the Studio edition needs exactly `3.0.0-rc.1`, through
`ironrdp` 0.17 and `picky`, and one build cannot hold two versions of 3.0.0. Each copy accepts
`>=3.0.0-rc.1, <4`. Nothing else changes, except that `tests/` is not there and the lint table is the one of the
other copies. `patches/nsh-package.patch` and `patches/nsh-updater.patch` have the changes.

When Studio moves to `ironrdp` 0.18 or later, delete the two copies, their patches and their `[patch]` lines.
Then move the pin of `ed25519-dalek` in `crates/kubiq-spaces` to the final version.

## nsh-platform-gpui

A view of a space is code that the user does not have to trust (`D341`). Upstream trusts an embedded view with
the window. The copy changes three things, each with `kubiq-vendor` in a comment:

- `src/beyond.rs`: an overlay, such as a popover, stays inside the surface. Upstream places it in the whole
  window, where it can cover or imitate Kubiq.
- `src/events.rs`: the code of a view cannot take the keyboard of the window. A press on the surface or the Tab
  key gives it.
- `src/input.rs` and `src/chrome.rs`: no element of an embedded view closes, minimizes, moves or resizes the
  window.

The examples and the tests of the crate are not there. `patches/nsh-platform-gpui.patch` has the changes.
`crates/kubiq/tests/spaces_nsh.rs` tests them in `a_view_stays_in_its_surface`. When you move to a new NSH, search
it for new ways out: `defer_draw`, `window.focus`, and each call of a window control.
