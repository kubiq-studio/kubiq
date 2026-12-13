---
id: inbox-block-future-incompatibility
title: block future incompatibility — alternatives
kind: proposal
status: proposal
summary: Findings and remediation options for the block 0.1.6 Rust future-incompatibility warning in release builds.
read_when: you are resolving the block future-incompatibility warning in a macOS build
updated: 2026-12-13
verified: 2026-12-13
---

# block future incompatibility — alternatives

## Finding

A release build reported a Rust future-incompatibility warning for `block 0.1.6`.
The build produced the application bundle.

`cargo report future-incompatibilities --id 1` confirmed this diagnostic:

```text
warning: static of uninhabited type
block-0.1.6/src/lib.rs:64
static _NSConcreteStackBlock: Class;
```

`Class` is an empty enum. Rust is phasing out statics with uninhabited types.
See [Rust issue 74840](https://github.com/rust-lang/rust/issues/74840).

## Dependency paths

`cargo tree --locked --offline -i block@0.1.6` identified five direct consumers:

- `cocoa 0.26.0`
- `cocoa-foundation 0.2.1`
- `core-graphics2 0.5.2`
- `core-video 0.5.2`
- `metal 0.33.0`

All paths enter through vendored GPUI 0.3.8's Apple and macOS dependencies.
Changing Kubiq's direct dependencies alone does not remove `block`.
Kubiq and GPUI also use `block2 0.6.2`.

## Alternatives

| Alternative | Assessment |
|---|---|
| Upgrade `block` | No newer release was available when checked. Version 0.1.6 dates from 2016. Upstream master retains the same empty enum. |
| Vendor and patch `block` | Smallest remediation. Correct the private opaque type representation while preserving downstream APIs. |
| Substitute `block2` | Its API differs. A dependency rename cannot replace the legacy crate. Consumers must migrate. |
| Migrate GPUI's Apple backend | Long-term solution. Replace legacy framework bindings with `objc2-*` and `block2`. Requires substantial renderer and windowing changes. |

## Recommendation

Use a small vendored patch for the immediate compatibility issue.
Treat the full GPUI Apple backend migration as separate work.

The patch would live in the base and apply through both workspace manifests.
Record it in `vendor/README.md`.
Update the base lockfile and reseed the Studio lockfile according to the workspace rules.
Run the required verification before claiming the warning is fixed.

The backend migration affects legacy Metal types throughout `metal_renderer.rs`.
It also affects macOS platform, display, window, events, pasteboard and text modules that use Cocoa.
Metal's maintainers recommend `objc2` and `objc2-metal` for new development.

This investigation made no dependency or code changes and ran no builds.
The proposed patch has not been implemented or verified.

## Sources

- [block releases and metadata](https://docs.rs/crate/block/latest)
- [block upstream source](https://github.com/SSheldon/rust-block/blob/master/src/lib.rs)
- [block2 API](https://docs.rs/block2/latest/block2/)
- [Metal upstream migration guidance](https://github.com/gfx-rs/metal-rs#metal-rs)
