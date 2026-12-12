# UX testing and exploration

`just ux-shots` photographs the real window with data in every settings section. Use it to review
a screen, to compare a change before and after, and to check a screen at a smaller window size. The
command list and the environment variables are in `_docs/tech/operations.md`, "UX screenshots".
This file is the how-to.

## What it does

The tool is `_tools/ux-shots.py`. It needs Python 3.10 and nothing else, so it runs the same way on
Linux, macOS and Windows.

1. It builds the binary: `kubiq`, or `kubiq-studio` in a Kubiq Studio checkout. `--no-build` uses
   the binary that is already built. `--edition base|studio` overrides the choice.
2. It copies the fixture into `target/ux-root`. The fixture is `fixture/` here, then the edition's
   own `_tools/ux/fixture/` laid over it, then each `--fixture DIR`. It replaces `@SAMPLE@` with the
   sample project's path and `@ROOT@` with the config root. `--empty` starts from an empty root.
3. It runs the screenshot tour (`crates/kubiq/src/app/tour.rs`) once for each `--size`, with
   `KUBIQ_TOUR`, `KUBIQ_TOUR_QUIT`, `KUBIQ_TOUR_ONLY` and `KUBIQ_TOUR_SIZE` set.
4. It writes `target/ux-shots/<w>x<h>/<nn>-<step>.png` and a contact sheet,
   `target/ux-shots/index.html`.

## Platforms

| Platform | Display |
|---|---|
| Linux, no display | Runs under `xvfb-run`. Mesa's software Vulkan driver (lavapipe) is the only Vulkan driver. The tool installs `mesa-vulkan-drivers` when it runs as root with `apt-get`, and prints the command otherwise. It needs `xvfb` |
| Linux, with a display | Opens the window on that display |
| macOS | Opens the window on the desktop. Run it from a terminal that can record the screen, not from an isol8-confined agent |
| Windows | Opens the window on the desktop. Run `python _tools\ux-shots.py` from PowerShell. `just ux-shots` needs a POSIX shell |

Do not use the app while the tour runs. A click changes what the next picture shows.

A first Linux build also needs the system libraries GPUI links, among them `libdbus-1-dev`,
`libxkbcommon-x11-dev`, `libwayland-dev` and `libfontconfig1-dev`.

## Runs

| Goal | Arguments |
|---|---|
| Every settings section, both dialogs | `--only settings-,project-,studio-` |
| One section | `--only settings-policies` |
| A resolution check | `--size 1440x900 --size 1024x640` |
| The empty states | `--empty --only settings-,project-` |
| The full tour | no arguments |
| The plan, nothing run | `--list` |

A settings run takes about a minute after the build.

## The fixture

`fixture/README.md` lists which file fills which section and what it tests: long names, error states
and missing paths. A fixture holds no secret. An account names the variable that holds its key,
never the key. To add data for a new section, add the file the host reads, with the
placeholders, and add its row to that table.

## Reviewing

- **Before and after.** Run the same arguments on both trees, keep the two output folders, and
  compare the contact sheets.
- **Resolution.** Always include one small size. `1024x640` is where the settings dialog clamps.
- **An agent review.** An agent reads the PNGs directly with its image tool. Give it the fixture
  README too, so it knows which values are long or broken on purpose.
- **What a picture shows.** Each picture shows the top of a section, at its first scroll position.
  A state that needs a click, such as a detail page or a modal, is a new step in `steps()` in
  `app/tour.rs`.

The checklist the settings dialogs are reviewed against is the settings rules in
`_docs/features/workbench.md`, "A settings page".
