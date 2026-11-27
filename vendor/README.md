# vendor/

Third-party crates carried in the tree.

- `gpui-terminal/` — a workspace member, see its own README.
- `gpui-pre*/` — patched copies of the pinned GPUI crates (`gpui-pre*` **0.3.8**), compiled in place
  of the crates.io ones through `[patch.crates-io]` in `kubiq/Cargo.toml` **and** in the Studio
  workspace's root `Cargo.toml` (both tables name the same six crates — keep them in step). They are
  not workspace members (`cargo metadata` lists none of them), so the base's tests and lints never
  run theirs.

## Why the GPUI crates are vendored

`Window::render_to_image() -> anyhow::Result<image::RgbaImage>` — render the window's last frame
offscreen and read it back — exists upstream only under `#[cfg(any(test, feature = "test-support"))]`,
and has no live-window implementation on Linux at all. Kubiq needs it in normal builds on macOS,
Windows and Linux (X11 + Wayland). Switching on `test-support` is not an option (it drags the whole
test platform into the binary), so the gates are removed and the Linux half is written.

Every change is marked in the source with a `// kubiq-vendor:` comment (`# kubiq-vendor:` in a
`Cargo.toml`): `grep -rn kubiq-vendor vendor/gpui-pre*` lists them. Nothing else differs from the
registry copy except the dropped `.cargo-ok` marker.

## Changes, per crate

Common to all six `Cargo.toml`s: `[lints.rust.warnings] level = "allow"`. A path dependency loses the
`--cap-lints allow` cargo gives registry crates, and without it every build that recompiles GPUI
prints ~1,000 upstream warnings.

| Crate | Change |
|---|---|
| `gpui-pre` | `src/window.rs` `Window::render_to_image` — ungated. `src/platform.rs` `PlatformWindow::render_to_image` (default: bails "not implemented") and its `use image::RgbaImage` — ungated. |
| `gpui-pre-apple` | `src/metal_renderer.rs` `MetalRenderer::render_to_image`, `read_texture_to_image` and the `use image::RgbaImage` — ungated. |
| `gpui-pre-macos` | `src/window.rs` `impl PlatformWindow for MacWindow::render_to_image` and its `anyhow::Result` / `image::RgbaImage` imports — ungated. |
| `gpui-pre-windows` | `src/window.rs` `impl PlatformWindow for WindowsWindow::render_to_image`, `src/directx_renderer.rs` `DirectXRenderer::render_to_image` — ungated. |
| `gpui-pre-wgpu` | `Cargo.toml`: `image` no longer optional (`dep:image` dropped from `bench-support`/`test-support`). `src/wgpu_renderer.rs`: new `impl WgpuRendererCore { create_readback_target, read_texture_to_image }` (native only), factored out of `WgpuHeadlessRenderer::ensure_render_target` / `read_image`, which now call them; new `WgpuRenderer::render_to_image` (native only) — offscreen target at the current drawable size, `render_frame` with the same alpha mode and clear colour as `draw`, blocking readback, BGRA→RGBA swizzle, row padding stripped. |
| `gpui-pre-linux` | `Cargo.toml`: `image` added (Linux/FreeBSD target, `default-features = false`). `src/linux/x11/window.rs` and `src/linux/wayland/window.rs`: `PlatformWindow::render_to_image`, delegating to `WgpuRenderer::render_to_image`. |

## Redoing this on a GPUI bump

`patches/<crate>.patch` is `diff -ruN` of each crate against its registry copy (paths `a/` → `b/`,
apply with `-p1` from inside the crate directory).

1. Bump the version in the base's manifests and let cargo fetch the new crates (they land in
   `$CARGO_HOME/registry/src/index.crates.io-*/gpui-pre*-<new>`).
2. For each of the six crates: replace `vendor/<crate>/` with a fresh copy of the registry
   directory (drop `.cargo-ok`), then `patch -p1 < ../patches/<crate>.patch` inside it. Fix any
   rejected hunk by hand — the table above says what each one is for.
3. Regenerate the patch files:
   `cd $REG && diff -ruN -x .cargo-ok <crate>-<new> <vendor>/<crate>` with the paths rewritten to
   `a/` and `b/`.
4. Lockfiles: `cargo metadata --manifest-path kubiq/Cargo.toml --format-version 1 >/dev/null`
   rewrites the base lock (patched packages lose `source`/`checksum`); the Studio root lock follows
   on its next build. Never `cargo update`. Then `just lock-agrees` at the Studio root.
5. `just build` at the Studio root, plus a `cargo check --target` for a Linux and a Windows triple.

If upstream ever ships `render_to_image` ungated, delete the crate here and its two `[patch]` lines.
