#!/usr/bin/env python3
# /// script
# requires-python = ">=3.10"
# ///
"""UX screenshots of the real window, on Linux (headless), macOS and Windows (headed).

The tool runs the screenshot tour (`crates/kubiq/src/app/tour.rs`, `KUBIQ_TOUR`) against a fresh
config root seeded from the UX fixture (`_tools/ux/fixture/`), so every settings section has data.
It writes `<out>/<size>/<nn>-<step>.png` and an `index.html` contact sheet.

    python3 _tools/ux-shots.py                       # base edition, full tour, 1440x900
    python3 _tools/ux-shots.py --only settings,project --size 1440x900 --size 1024x700
    python3 kubiq/_tools/ux-shots.py --edition studio  # from a Kubiq Studio checkout

Linux with no display: the tool runs the binary under `xvfb-run` with Mesa's software Vulkan
driver (lavapipe), and installs it when it runs as root with apt. macOS and Windows: the window
opens on the desktop, and the tour quits when it ends. Standard library only.
See `_docs/tech/operations.md`, "UX screenshots".
"""

from __future__ import annotations

import argparse
import glob
import html
import os
import platform
import shutil
import subprocess
import sys
from pathlib import Path

# The base checkout (kubiq/). Not `resolve()`: a base symlinked into a Studio root stays in it.
BASE = Path(os.path.abspath(__file__)).parent.parent
FIXTURE = BASE / "_tools" / "ux" / "fixture"
SYSTEM = platform.system()
EXE = ".exe" if SYSTEM == "Windows" else ""


def fail(msg: str) -> None:
    print(f"ux-shots: {msg}", file=sys.stderr)
    sys.exit(1)


def workspace(edition: str) -> Path:
    """The cargo workspace to build in: the Studio root when the base sits inside one."""
    if edition == "base":
        studio = BASE.parent
        # In a Studio checkout the base is compiled from the Studio root (AGENTS.md, "Building").
        if (studio / "crates" / "kubiq-studio-app").is_dir():
            return studio
        return BASE
    studio = BASE.parent
    if not (studio / "crates" / "kubiq-studio-app").is_dir():
        fail(f"--edition studio needs a Kubiq Studio checkout around {BASE}")
    return studio


def build(ws: Path, edition: str) -> Path:
    if edition == "studio":
        cmd = ["cargo", "build", "-p", "kubiq-studio-app", "--bin", "kubiq-studio"]
        name = "kubiq-studio"
    else:
        cmd = ["cargo", "build", "-p", "kubiq-app", "--bin", "kubiq"]
        name = "kubiq"
    print("ux-shots:", " ".join(cmd))
    subprocess.run(cmd, cwd=ws, check=True)
    return ws / "target" / "debug" / f"{name}{EXE}"


def help_bundle(ws: Path) -> None:
    """The help panel reads target/help. Missing it only empties that panel."""
    if (ws / "target" / "help").is_dir():
        return
    if shutil.which("uv"):
        subprocess.run(
            ["uv", "run", str(BASE / "_tools" / "helpbundle.py"), "bundle", "--out-dir", "target/help"],
            cwd=ws,
            check=False,
        )
    else:
        print("ux-shots: uv not found, the help panel will be empty")


def overlays(ws: Path, extra: list[str]) -> list[Path]:
    """The base fixture, then the edition's own, then any --fixture, each laid over the last."""
    dirs = [FIXTURE]
    studio = ws / "_tools" / "ux" / "fixture"
    if ws != BASE and studio.is_dir():
        dirs.append(studio)
    dirs += [Path(e).resolve() for e in extra]
    return [d for d in dirs if d.is_dir()]


def seed(root: Path, sources: list[Path], sample: Path) -> None:
    """Copy each fixture tree into the config root, filling @SAMPLE@ and @ROOT@."""
    if root.exists():
        shutil.rmtree(root)
    root.mkdir(parents=True)
    # Resolved: the host canonicalises a project's path, so a symlinked checkout must match it.
    subs = {"@SAMPLE@": sample.resolve().as_posix(), "@ROOT@": root.resolve().as_posix()}
    for src in sources:
        for path in sorted(src.rglob("*")):
            rel = path.relative_to(src)
            if path.is_dir() or rel.name == "README.md" and rel.parent == Path("."):
                continue
            dest = root / rel
            dest.parent.mkdir(parents=True, exist_ok=True)
            try:
                text = path.read_text(encoding="utf-8")
            except UnicodeDecodeError:
                shutil.copy2(path, dest)
                continue
            for k, v in subs.items():
                text = text.replace(k, v)
            dest.write_text(text, encoding="utf-8")


def linux_prepare(env: dict[str, str], ws: Path) -> list[str]:
    """What a bare Linux machine lacks: a Vulkan driver, a display. Returns the command prefix."""
    if not glob.glob("/usr/share/vulkan/icd.d/lvp_icd*.json"):
        if os.geteuid() == 0 and shutil.which("apt-get"):
            print("ux-shots: installing mesa-vulkan-drivers (no Vulkan driver found)")
            subprocess.run(["apt-get", "install", "-y", "-q", "mesa-vulkan-drivers"], check=False)
        else:
            fail("no Vulkan driver. Install Mesa's: sudo apt-get install mesa-vulkan-drivers")
    if env.get("DISPLAY") or env.get("WAYLAND_DISPLAY"):
        return []
    if not shutil.which("xvfb-run"):
        fail("no display and no xvfb-run. Install it: sudo apt-get install xvfb")
    # Lavapipe only: a stray GPU driver in a container fails to open and stops wgpu.
    icd = sorted(glob.glob("/usr/share/vulkan/icd.d/lvp_icd*.json"))
    if icd:
        env["VK_ICD_FILENAMES"] = icd[0]
    return ["xvfb-run", "-a", "-s", "-screen 0 3000x2000x24"]


def contact_sheet(out: Path) -> Path:
    rows = []
    for d in sorted(p for p in out.iterdir() if p.is_dir()):
        pngs = sorted(d.glob("*.png"))
        if not pngs:
            continue
        rows.append(f"<h2>{html.escape(d.name)}</h2><div class=g>")
        for p in pngs:
            rel = html.escape(p.relative_to(out).as_posix())
            rows.append(
                f'<figure><a href="{rel}"><img src="{rel}" loading=lazy></a>'
                f"<figcaption>{html.escape(p.stem)}</figcaption></figure>"
            )
        rows.append("</div>")
    page = out / "index.html"
    page.write_text(
        "<!doctype html><meta charset=utf-8><title>Kubiq UX shots</title><style>"
        "body{font:13px system-ui;background:#111;color:#ddd;margin:16px}"
        ".g{display:grid;grid-template-columns:repeat(auto-fill,minmax(420px,1fr));gap:12px}"
        "img{width:100%;border:1px solid #333}figure{margin:0}</style>" + "".join(rows),
        encoding="utf-8",
    )
    return page


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--edition", choices=["base", "studio"], default=None,
                    help="which binary (default: studio inside a Studio checkout, else base)")
    ap.add_argument("--only", default="", help="comma-separated step-name substrings (KUBIQ_TOUR_ONLY)")
    ap.add_argument("--size", action="append", default=[],
                    help="window size WxH in logical pixels, repeatable (default 1440x900)")
    ap.add_argument("--out", default=None, help="output directory (default <workspace>/target/ux-shots)")
    ap.add_argument("--fixture", action="append", default=[], help="extra fixture tree laid over the others")
    ap.add_argument("--empty", action="store_true", help="no fixture: an empty config root")
    ap.add_argument("--sample", default=None, help="the project the window opens (default: the base checkout)")
    ap.add_argument("--no-build", action="store_true", help="use the binary already built")
    ap.add_argument("--list", action="store_true", help="print the resolved plan and stop")
    a = ap.parse_args()

    edition = a.edition or ("studio" if (BASE.parent / "crates" / "kubiq-studio-app").is_dir() else "base")
    ws = workspace(edition)
    out = Path(a.out).resolve() if a.out else ws / "target" / "ux-shots"
    sample = Path(a.sample).resolve() if a.sample else BASE
    sizes = a.size or ["1440x900"]
    sources = [] if a.empty else overlays(ws, a.fixture)
    if a.list:
        print(f"edition {edition}, workspace {ws}\nout {out}\nsizes {sizes}\nfixtures {sources}")
        return

    binary = ws / "target" / "debug" / f"{'kubiq-studio' if edition == 'studio' else 'kubiq'}{EXE}"
    if not a.no_build:
        binary = build(ws, edition)
    if not binary.exists():
        fail(f"{binary} not found; run without --no-build")
    help_bundle(ws)

    env = dict(os.environ)
    prefix = linux_prepare(env, ws) if SYSTEM == "Linux" else []
    env["KUBIQ_TOUR_QUIT"] = "1"
    env["KUBIQ_TOUR_ONLY"] = a.only
    for sz in sizes:
        w, _, h = sz.partition("x")
        if not (w.isdigit() and h.isdigit()):
            fail(f"bad --size {sz}, expected WxH")
        dest = out / sz
        if dest.exists():
            shutil.rmtree(dest)
        root = ws / "target" / "ux-root"
        seed(root, sources, sample)
        env["KUBIQ_TOUR"] = str(dest)
        env["KUBIQ_TOUR_SIZE"] = sz
        cmd = prefix + [str(binary), "--config-root", str(root), str(sample)]
        print(f"ux-shots: {sz} -> {dest}")
        code = subprocess.run(cmd, cwd=ws, env=env).returncode
        n = len(list(dest.glob("*.png"))) if dest.exists() else 0
        print(f"ux-shots: {sz}: {n} PNGs (exit {code})")
    print(f"ux-shots: contact sheet {contact_sheet(out)}")


if __name__ == "__main__":
    main()
