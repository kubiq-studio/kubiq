# gpui-terminal (vendored)

A vendored copy of [zortax/gpui-terminal](https://github.com/zortax/gpui-terminal), the terminal
emulator component Kubiq's panes are drawn with. It parses VT with
[`alacritty_terminal`](https://docs.rs/alacritty_terminal) and takes any `Read`/`Write` pair, which
is what lets Kubiq hand it a bus endpoint instead of a pseudo-terminal.

Upstream revision: `51f0292938876c8da3de03f0139088591e3be518`.

It is vendored rather than depended on because upstream is written against an older `gpui` release
than the one Kubiq names, where some calls differ. The divergence from upstream is:

- `Cargo.toml` — `gpui` is the `=0.3.0` release the rest of Kubiq names. The feature `gpui-fast` adds
  GPUI Fast. The example binary and its `portable-pty` dependency are dropped.
- `src/lib.rs` — with the feature `gpui-fast`, GPUI Fast has the name `gpui`.
- `src/view.rs` — the scroll handler takes a `ScrollEvent` through `on_scroll`, and it has the
  `ScrollDelta::Pages` arm of GPUI Fast.
- `src/lib.rs` — one crate-level `allow` for the lint upstream trips, so `just clippy` stays clean
  without editing upstream code.
- `src/render.rs` — `ShapedLine::paint` takes a `TextAlign` and a wrap width.
- `src/view.rs` — `Window::focus` takes the app context, and the view's background comes from the
  configured palette rather than a hard-coded grey, so Kubiq's theme reaches it.
- `src/event.rs` + `src/view.rs` — alacritty's `Event::PtyWrite` is forwarded as
  `TerminalEvent::PtyWrite` and written back to the pseudo-terminal instead of dropped. The parser
  answers DSR/device-attribute queries internally and reports the reply there; ConPTY opens every
  Windows session with `ESC[6n` and withholds the shell's output until the emulator reports the
  cursor back, so dropping it is a blank pane on Windows.
- `src/input.rs` — the keystroke path stays silent for plain printable keys on every platform
  instead of emitting `key_char` off macOS. Printable text arrives once through the platform
  text-input handler everywhere (macOS `NSTextInputClient`, Windows `WM_CHAR`/IME, Linux
  forwarded key text/IME); emitting it on the keystroke path as well types every character
  twice, which is what Windows and Linux panes did.
- `src/input.rs` + `src/view.rs` — a mouse selection is copied on release only on Windows
  (`COPY_ON_SELECT`). macOS and Linux copy on the copy chord alone.
- `src/input.rs` + `src/view.rs` — a keystroke that writes bytes to the harness, committed text
  and the text paste scroll a scrolled-back viewport to the bottom first (`snaps_to_bottom`,
  `TerminalView::scroll_to_bottom`). A platform-modifier chord does not.
- `Cargo.toml` + `src/clipboard.rs` + `src/view.rs` — the crate compiles for a browser. The clock is
  `web_time`, `arboard` is a native dependency with a stand-in that writes to the clipboard of the browser,
  and a task polls the reader in place of the thread, because a page has one thread. The view claims each
  key that it wrote, and `TerminalInputHandler::paste` takes the paste event of the browser.
- `src/view.rs` — `Scrollback` and `TerminalView::scrollback`: the history size, the viewport's
  offset and a way to set it, which is what Kubiq draws a scrollbar from.

Keep that list accurate: it is what a future rebase onto upstream has to reapply.
