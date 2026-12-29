# HTML surfaces

`ui.html(id, "web/index.html", { data })` shows a page of the space. The page is ordinary HTML, CSS and
JavaScript. Its only way to the script is `window.space`.

The code is in `src/html/`. `origin.rs` serves the page and carries the bridge. `frames.rs` and `cdp.rs`
draw it in a headless Chromium. `meter.rs` and `stats.rs` measure it. `blank.rs` is the picture when there
is no browser. `sdk/v0/page.js`, `page.css` and `page.d.ts` are the part inside the page.
`tests/fixtures/page` is a complete example.

## What a page may do

- Load files of its own top folder, of `vendor/` and of `assets/`. Each other path answers 404.
  So a page cannot be at the top of a space or in `src/`.
- Run script from files. The policy refuses inline script, `eval` and script from another address.
- Import a library by its name in `[libs]`. A worker of the page has no import map.
- Reach the origins of `[web]` that the user allowed. `connect` is for `fetch`, `EventSource` and
  `WebSocket`. `resource` is for pictures, fonts and media.

A page cannot open a window, download, show a dialog, hold a frame, register a service worker or go to
another address. Storage of the browser is gone after a reload. Keep lasting data in `state` of the script.

## The bridge

| In the page | In the script |
|---|---|
| `space.data` | The `data` option of `ui.html` |
| `space.on(name, fn)` | `page.emit(name, data)` |
| `space.emit(name, data)` | `page.on(name, fn)` |
| `await space.call(name, ...args)` | `page.expose(name, fn)` |
| `space.theme`, `space.onTheme(fn)` | The theme of the interface |

The bridge keeps the order in both directions. A broken connection loses nothing.
An event that comes before the first `space.on` of its name waits for it (the last 256).
`console.*`, errors and policy refusals go to the console of the space, with file and line.

| Limit | Value |
|---|---|
| One message, one file | 4 MiB, 16 MiB |
| Messages of a page | 400 a second, burst 800, and 8 MiB a second |
| Console lines of a page | 100 a second, burst 200 |
| Messages that wait in the page | 10 000, then `emit` throws |
| Calls that wait for the script | 256 |
| Events that the page does not read | 4096 or 16 MiB, then new ones are dropped |

A page over its rate waits. Its messages arrive later.

## The theme

Each token is a CSS variable `--kubiq-<token>` on `:root`, with `--kubiq-font`, `--kubiq-mono` and
`--kubiq-radius`. A theme change arrives without a reload. `page.css` comes before the styles of the page,
and each rule of the page wins. `class="primary"` on a button gives the accent.

## Security

A page is code of the space, so it is not trusted.

- Each surface has its own server and port on 127.0.0.1, so the browser keeps two pages apart. Cookies
  ignore the port, so each page needs its own browser store.
- A token of 256 bits is the first part of the path. The console never shows it.
- The server checks `Host`, `Origin` and `Sec-Fetch-Site`. A `POST` needs the right `Origin` and a JSON
  type. There is no CORS header.
- The policy starts at `default-src 'none'`. `[web]` adds exact origins only.
- A policy cannot stop navigation, so the container must refuse it.

## Picture and live

`ui.html(id, page, { render })` takes `"picture"` (the default) or `"live"`, from API 0.3.

| | Picture | Live |
|---|---|---|
| Drawn by | A headless Chromium of the host | The web view of the system, over the window |
| Runs on | Linux and macOS (run on Linux only) | macOS and Windows (not run) |
| Input | Left click, keys, wheel | All that the system has |
| Place | A panel, a canvas box, a form, a dock | A panel or a dock only |
| Numbers in Stats | Yes | No |

The origin, policy, bridge and page are the same in both ways. A live page needs `live = true` under
`[web]` and a yes of the user. Without the line, `ui.html` throws. With a no, or where there is no web view,
the page is a picture and the console says why.

A live page needs a guarded web view. See gap 19 in [safe-mode.md](safe-mode.md). These are the rules:

1. A non-persistent data store for each surface.
2. Only addresses under `http://127.0.0.1:<port>/<token>/` of the surface.
3. No new window and no download.
4. No camera, microphone, location, clipboard read, notifications or WebRTC.
5. No script message and no injected object of the application.
6. No developer tools.
7. Load the new address after `Event::Html`. Destroy the view after `Event::SurfaceClosed`.

## Picture pages

One Chromium for each host starts when the first page gets a size. A second one starts for the first page with
`[web] webgl` that the user allowed. It has the graphics card, or the renderer of Chromium for the processor. The
first has `--disable-gpu`, so a page without the permission never reaches the driver of the card. It comes from `KUBIQ_CHROMIUM`, then
`PATH`, then known places. Without it, the page is a picture that says so. On Windows each picture page is
that picture, because the pipe to the browser is not written for it.

- The host speaks to Chromium over a pipe, so no port of the browser is open.
- The numbers of the browser in Stats are the sum of both browsers.
- Each surface has its own browser context in a temporary profile. The browser ends with the host.
- The browser can open a connection before the policy refuses it. So each context has a proxy that does not
  exist, and only the page and the granted origins skip it.
- There is no drag and drop, no system clipboard and no input method.

## Numbers

`HtmlHost::watch_stats(true)` starts the collection, at most once each second. `HtmlHost::stats()` gives
one `PageStats` for each open page and one `BrowserStats` (`src/html/stats.rs`). Only picture pages have
numbers. A number that nobody has is `null`, never zero. `cpuPercent` is an estimate. Process numbers are
for Linux only. `tests/page_stats.rs` proves them.

## Not done

- No TypeScript in a page.
- No `Range` requests, so a video cannot seek.
- Each picture is a whole PNG.
