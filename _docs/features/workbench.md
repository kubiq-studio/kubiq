---
id: feat-workbench
title: The workbench
kind: feature
status: draft
summary: The window's shell — the activity rail and the thirteen modes it selects between, the dock of movable panels the user arranges around the centre, the titlebar and its navigator, the projects a window holds and the empty state one with none shows, the picker that adds, clones and opens them, project and application settings, the Tools dialog, the file picker any screen raises, and the status bar that reports on all of it. Each mode's own screen has a document of its own.
read_when: you are changing the window layout, the rail, the dock, where a panel may sit or when it is drawn, the titlebar, the navigator, the project picker, cloning a project, project or application settings, the Tools dialog, remote hosts, the file picker, vim mode, or the status bar
updated: 2026-12-30
verified: 2026-12-27
code_anchors: [crates/kubiq/src/ext/panel.rs, crates/kubiq/src/state/explorer/sections.rs, crates/kubiq/src/app/extension.rs, crates/kubiq/src/state/workspace.rs, crates/kubiq/src/app/workspace.rs, crates/kubiq/src/ui/workspace.rs, crates/kubiq/tests/workspaces.rs, crates/kubiq/src/ui/trust.rs, crates/kubiq/src/app/browser.rs, crates/kubiq/src/state/browser.rs, crates/kubiq/src/ui/browser.rs, crates/kubiq/src/ui/web_view.rs, crates/kubiq/src/app/mod.rs, crates/kubiq/src/app/onboarding.rs, crates/kubiq/src/state/onboarding.rs, crates/kubiq/src/ui/search.rs, crates/kubiq/src/app/shell.rs, crates/kubiq/src/app/panels.rs, crates/kubiq/src/app/place.rs, crates/kubiq/src/app/present.rs, crates/kubiq/src/state/mod.rs, crates/kubiq/src/state/workbench.rs, crates/kubiq/src/state/windows.rs, crates/kubiq/src/state/when.rs, crates/kubiq/src/state/prefs.rs, crates/kubiq/tests/prefs.rs, crates/kubiq-host/src/projects.rs, crates/kubiq/src/ui/shell.rs, crates/kubiq/src/ui/ribbon.rs, crates/kubiq/src/state/dock.rs, crates/kubiq/src/ui/dock/mod.rs, crates/kubiq/src/ui/dock/skin.rs, crates/kubiq/src/ui/tab_menu.rs, crates/kubiq/src/ui/menus.rs, crates/kubiq/src/ext/menu.rs, crates/kubiq/src/ui/overflow_menu.rs, crates/kubiq/src/ui/new_project_menu.rs, crates/kubiq/src/ui/run_tool_menu.rs, crates/kubiq/src/ui/hidden_agents_menu.rs, crates/kubiq/tests/new_project.rs, crates/kubiq/tests/dock.rs, crates/kubiq/tests/mode_restore.rs, crates/kubiq/src/ui/terminal.rs, crates/kubiq/src/ui/logs.rs, crates/kubiq/src/ui/outline.rs, crates/kubiq/src/ui/rail.rs, crates/kubiq/src/ext/rail.rs, crates/kubiq/tests/rail_container.rs, crates/kubiq/src/ui/project_face.rs, crates/kubiq/src/ui/titlebar.rs, crates/kubiq/src/ui/project_menu.rs, crates/kubiq/src/ui/all_projects.rs, crates/kubiq/src/ui/empty.rs, crates/kubiq/src/ui/status_bar.rs, crates/kubiq/src/state/updates.rs, crates/kubiq/src/app/updates.rs, crates/kubiq/src/ui/size.rs, crates/kubiq/src/app/size.rs, crates/kubiq/src/ui/kit/controls.rs, crates/kubiq/src/state/work.rs, crates/kubiq/src/ui/settings.rs, crates/kubiq/src/ext/settings.rs, crates/kubiq/src/ui/sink/ext_demo.rs, crates/kubiq/src/ui/acp_capabilities.rs, crates/kubiq/src/app/settings.rs, crates/kubiq/src/state/settings.rs, crates/kubiq/src/ui/kit/settings.rs, crates/kubiq/tests/settings.rs, crates/kubiq/tests/settings_container.rs, crates/kubiq/src/state/catalog.rs, crates/kubiq/src/app/catalog.rs, crates/kubiq/src/ui/catalog.rs, crates/kubiq/tests/catalog.rs, crates/kubiq/src/ui/sink/project.rs, crates/kubiq-host/src/cli_shortcut.rs, crates/kubiq-host/src/shell_integration.rs, crates/kubiq/src/state/file_picker.rs, crates/kubiq/src/ui/file_picker.rs, crates/kubiq/tests/file_picker.rs, crates/kubiq/src/state/vim/mod.rs, crates/kubiq/src/state/vim/step.rs, crates/kubiq/src/state/vim/motion.rs, crates/kubiq/src/state/vim/object.rs, crates/kubiq/src/state/vim/search.rs, crates/kubiq/src/app/vim.rs, crates/kubiq/tests/vim.rs, crates/kubiq/src/state/nav.rs, crates/kubiq/src/state/nav/text.rs, crates/kubiq/src/state/navigator.rs, crates/kubiq/src/app/nav.rs, crates/kubiq/src/ui/navigator.rs, crates/kubiq/tests/nav.rs, crates/kubiq/tests/nav_text.rs, crates/kubiq/tests/bookmarks.rs, crates/kubiq/tests/navigator.rs, crates/kubiq/src/app/projects.rs, crates/kubiq/src/state/clone.rs, crates/kubiq/src/app/clone.rs, crates/kubiq/src/ui/clone.rs, crates/kubiq-proto/src/repos.rs, crates/kubiq-host/src/repos/mod.rs, crates/kubiq-host/src/repos/list.rs, crates/kubiq-host/src/repos/clone.rs, crates/kubiq/src/state/remote.rs, crates/kubiq/src/app/remote_connect.rs, crates/kubiq/src/app/ssh_connect.rs, crates/kubiq/src/app/unix_connect.rs, crates/kubiq/src/ui/remote_connect.rs, crates/kubiq/src/app/host_browse.rs, crates/kubiq/src/app/hosts.rs, crates/kubiq/src/app/picker.rs, crates/kubiq/src/state/run_picker.rs, crates/kubiq/src/state/about.rs, crates/kubiq/src/app/about.rs, crates/kubiq/src/ui/about.rs, crates/kubiq/src/state/devtools.rs, crates/kubiq/src/app/devtools.rs, crates/kubiq/src/ui/devtools.rs, crates/kubiq/src/devtools/mod.rs, crates/kubiq/src/devtools/codec.rs, crates/kubiq/src/devtools/detect.rs, crates/kubiq/src/devtools/diff.rs, crates/kubiq/src/devtools/hash.rs, crates/kubiq/src/devtools/jwt.rs, crates/kubiq/src/devtools/lorem.rs, crates/kubiq/src/devtools/time.rs, crates/kubiq/src/devtools/uuids.rs, crates/kubiq/src/app/policy.rs, crates/kubiq/src/state/policy.rs, crates/kubiq/src/ui/policy.rs, crates/kubiq/src/state/quick_open.rs, crates/kubiq/src/app/quick_open.rs, crates/kubiq/tests/quick_open.rs, crates/kubiq/src/app/store.rs, crates/kubiq/src/state/store/mod.rs, crates/kubiq/src/ui/store/mod.rs, crates/kubiq/src/ui/store/preview.rs]
depends_on: [tech-ui]
review_cycle: monthly
---

# The workbench

## Purpose

The workbench is the window a user leaves open all day. It puts the project's files, the file being
read, the terminals the agents run in, and the conversation driving them on one screen, so that
following an agent's work does not mean switching windows. It is the frame every other feature is
seen through, and it is built against [`../design/kubiq-layout.png`](../design/kubiq-layout.png).

## Behaviour

**The rail selects what the middle of the window is for.** Ten destinations in two groups, less
whichever ones the project has hidden in project settings:
`Control`, `All Teams`, `All Agents` and `Sink` under `APP`, and `IDE`, `Git`, `DB`, `Agents`, `Teams`, `KB` and
`Tasks` under `PROJECT`. `DB` is the one destination a project has to ask for: it is absent until
Project settings > General > Modes lights it, and then sits directly after `Git`
([DB mode](./workbench-db.md)). `Teams` and `All Teams` are one graph screen over two spans, sharing
an icon. `Agents` and `Teams` share one rail entry and are two tabs on their screens (`D316`), and so are `All Teams` and `All Agents` (`D342`). Exactly one
is active, and the active one is shown by the accent colour on both its icon and its label. The
group is not decoration: a `PROJECT` mode with no folder open draws the page saying so, and an `APP`
mode answers whether or not one is open.

**The first entry under `APP` is no mode: it is the Kubiq agent** (`D345`), with the Kubiq mark and the label
`Kubiq`. A click opens or closes its side panel in the mode on screen (`AppState::toggle_kubiq_panel`). The dot on
the mark is its state, and the tooltip says it in words. The icon and the label have the accent colour while the
panel is on screen. No setting hides the entry.

**Under the modes, the projects this window holds, once it holds more than one.** Bottom-justified
badges, each in the project's own colour with its initial — or, where project settings set an
override, up to two letters of its own choosing — and its full name as the tooltip; a click
points the window at it. The active project is the filled square, edge to edge; the rest are the
same square drawn as a thick ring, inset. One project is nothing to pick between, so the rail shows
no badge at all. The modes have precedence: the rail fits as many whole badges as the space left
under them allows and drops the least recently opened — the active project is the one that survives
when there is room for a single badge, and a window too short for even one shows none. **The order
never moves**: badges stay in the order the window holds them, whichever of them the rail had to
leave out. The switch is Appearance settings, on by default. **`cmd-1`..`cmd-9` jump straight to the
Nth badge**, in that same order, including the least-recently-opened trim — a badge the rail had no
room for is a digit that does nothing. **`ctrl-1`..`ctrl-9` jump to the Nth entry in the `PROJECT`
group** — `Explorer`, `IDE`, `Git`, `DB`, `Storage`, `API`, `Agents`, `KB`, `Tasks`, counting only the ones
the project has not hidden and has opted into — never the `APP` group above it. The digit of the entry the
window is already in goes to its next tab, so a second press on `Agents` shows `Teams`. Either chord is a no-op past the last
badge or the last enabled mode. In the creation dialog the Modes tiles edit a draft (`AppState::create_modes`) that rides on the `AddProject` and is written into the new project's prefs when it opens; the open project is untouched, and cancelling discards it.

**The rail is a container, and a mode is a registration in it** (`D184`). Its icon, its label, its
note, its `UiId`, the screen it draws, the arrangement it opens on and the panels it calls
furniture are all fields on one `RailModeSpec`, and the two groups below are the container's
declared order rather than a split written into the enum. A mode is offered `Always` — on the rail
unless the project hid it, which ten of the base's own thirteen are — or by `OptIn`, where the project
has to ask for it first (`DB`, `Storage` and `API`, the base's three, ticked in project settings > General > Modes and kept in
`ViewPrefs::opted_in_modes`), or by a `When` predicate the contribution owns. The predicate is
answered from interface state, so a contributed mode costs no message. The kitchen sink's own demo
mode (`kubiq.rail.ext-demo`, M4, `X11`) is one more registration and the first `When` —
gated by a switch its own demo settings section draws — proving invariant 9's rule that a
container with no contributor is silently dead. Finding that first `When` in the wild also found a
real bug: `AppState::toggle_mode`'s "the last visible mode survives" guard counted *every*
registered mode as potentially on screen, which only the base's `Always` modes made true by
accident; it counts how many are actually enabled instead (`D186`).

**One rail entry can hold two modes, as tabs** (`D316`). `RailModeSpec::tab_of` names the mode whose entry a
mode is reached through. The base uses it twice: `Teams` is a tab of `Agents`, and `All Agents` is a tab of `All Teams`. The rail draws one entry, lit
for both. The tabs stand in the dock's own tab strip, where the centre panel's one tab was: the panel names the
modes (`TabInfo::mode_tabs`) and the skin draws a tab with an icon for each. A press on the other tab changes
mode. That tab holds no panel, so it cannot be dragged and has no menu. A click on the entry opens the tab the project was last left on
(`ViewPrefs::rail_tabs`). Each tab is still a mode: it keeps its own arrangement, links and help page. It has
no switch: the tile of the entry in the Modes setting shows or hides both (`D342`).
**Each tab keeps its own side panel.** The list of agents belongs to `Agents` and a chat at the right belongs
to `Teams`, so a switch closes the one and opens the other as it was left.

**Every mode is built.** What the rail selects between is the centre. Git fills it with the
repository, Agents with the parallel columns, Teams with the graph, Tasks with the
board, Sink with the kitchen sink, Control with the stats screen, and the centre panel's tab is
named for the mode. IDE fills it with the open files, one panel each, and the centre panel steps
aside for as long as any is open. KB fills it with the one document its explorer selected. DB fills
it with the object tabs its explorer opened, and with a page pointing at the explorer while none is
open; its SQL tabs live in the bottom region ([DB mode](./workbench-db.md)).

**KB is the documents counterpart of IDE, and its explorer has several sources.** A source is a
folder the user pointed at, a repository the host clones for them, or a wiki Kubiq keeps itself, each
with its own name, its own read-only/read-write access and its own name-glob filter —
`*.md *.excalidraw` — and none of them need be inside the project. A project nobody has configured
draws one page in the panel with an **Add KB** button on it, which opens project settings on its own
section; everything else about a source is edited there. The sources, their listings and their
documents are the transport contract's knowledge-base family, and a source that has to be fetched
reports its clone on its own row rather than in a modal. The centre renders markdown through the
same viewer the IDE uses, and now draws a diagram or an image through it too — a Mermaid,
Excalidraw or draw.io document opens the same web-panel bridge a project file's does, and an image
draws through `ui/viewer/image.rs` (`T-32`); it does not offer that image the annotation toolbar a
project picture gets, which is `G311`.

**Every row of the KB explorer has a right-click menu**, drawn with the same `kit::context_menu` the
project explorer uses and answered by the same prompt and confirm modals. A **source row** offers
Open in Finder, Copy path, *Get latest version* for a git source only, New file and New folder for a
writable source, and *Rename source* always — a source's name is Kubiq's label for it, so it is
renameable even where the material behind it is not, and it commits through the whole-list
`SetKbSources` write rather than a rename on disk. A **folder row** offers Open in Finder and Copy
path, plus New file, New folder, Rename and Delete when the source is writable; a **file row** the
same two, plus Rename and Delete. Nothing is drawn greyed: an entry the row cannot do is left out,
because unlike the explorer's Paste there is no state a user could reach to earn it. Open in Finder
opens the *host's* file manager (`RevealKbPath`), and Copy path asks for the absolute path
(`AskKbPath`) and puts the answer on the clipboard — the one place the interface learns one, and it
is asked for rather than volunteered. Delete confirms first, and a folder's confirmation says what is
inside it goes too. Details in `_docs/wip/kb.md`.

**The KB settings section is a list of sources with two drill-in pages.** The section bar carries the
**Add source** button. Each row carries the source's name, where it comes from, a state chip (pending,
locked, failed) and an Edit verb. A failed source shows its error under the row. **Add source** opens
the "New source" page, `ui/kb/source_form.rs`. It is a `detail_page` with the New agent modal's
shape: a first full-width `Picker` and every row below it drawn inert until that first answer lands. A
name is seeded from whatever the form points at until the user types their own. The kind is a folder,
a git repository or a wiki. Then comes the one thing that kind needs. A folder is chosen through
**Kubiq's own host-backed file picker**, never the platform dialog, because the path has to be one on
the machine the *host* runs on. The bus carries the absolute path. A source row and the folder field
show a folder inside the project as a project-relative path (`.` for the project folder itself), read
against the main workspace's folder, and any other folder as absolute. The folder field keeps the
absolute path in its tooltip (`state::kb::folder_label`). A repository takes a URL with a **Check** button beside it that sends
`ListRepoBranches` — the clone modal's own ask, answered in the same `receive_repo` arm — and fills
the branch picker from the answer, plus a store picker over `KbStore`. Access is read-only by default
and is fixed on read-write for a wiki. Save appends the source and commits the whole list as one
`SetKbSources`. Cancel discards, and Back asks first when the form has answers.

A row's Edit opens that source's page. It shows the origin and the access read-only, the state, the
filter field and, for a protected wiki, **Change password**. The password fields draw in the page and
Save sends them. Delete is in the footer and asks in place: "Remove this source? A cloned repository
is deleted from disk." for a git source. Save writes the filter as one `SetKbSources`. The explorer's
own *Change password* and *Unlock* still raise the password modal.

**The explorer belongs to IDE mode; the chat belongs to the project.** The explorer is IDE furniture
and leaves with the mode — it is mode-owned (`PanelKind::is_mode_owned`), so it travels in the IDE's
own blob and is never put back into another mode's tree. A conversation is furniture on every screen
about a project instead: the right region holds it in every mode but Agents, where the columns *are*
the conversation, and Control and the sink, which are not about a project at all. The console, the
terminals and the centre panel itself outlive a mode switch too. **What no switch does is place a
chat** (`D156`): a tab is opened by the user, on one screen, and comes back from that mode's own
blob — a switch that put one beside Git's changes panel would be the window starting a conversation
nobody asked for and then writing it down as Git's. **A mission panel answers the same rule**
(`T-256`): both of its shapes are opened by a gesture and belong to the mode the gesture was made
in, so a mission left open in Agents is not carried into Tasks' right region or Git's centre, where
it would arrive as the displayed tab and cover the chat or the columns the user had left there.
**Dropping the placement is not closing the tab** (`T-52`): both of those panels keep their entity
and lose only their place in the tree, and a panel the dock has just taken out reads to
`on_removed` exactly as one whose × was clicked — so the sweep was closing the chat tab it meant to
set aside, taking it out of the project and out of the window's panel map, and the mode's own blob
was then naming a leaf nothing could rebuild. Returning to the mode found the region empty and
collapsed it. The sweep says which of the two it is instead (`WorkbenchPanel::displace`), so a mode
comes back with the chat tab it was left with, and the same tab rather than a fresh one.

**A side panel defaults to the dock, and only a panel meaningful in exactly one mode stays out of
it.** `PanelKind` (`state/dock.rs`) is the shared, draggable, per-window arrangement — `Terminal`,
`Logs`, `Explorer` (the one explorer, a section per root the lens shows), `Chat`, `Item` (one open
file or knowledge-base document — `wip/kb.md`), `Search`, `Outline`, `Tests`, `TestResults`,
`Discovery`, the Git family,
`AgentsExplorer`, the database tabs `DbItem(key)` (the object tab), `DbSql(key)`, `DbAdmin(key)` and `DbDocs(key)` (rebuilt from their
payload, as an `Item` is), `Board(slug)` (one non-closable centre tab per named task board) and the
board's own `Task` panel all live there, so any of them can be dragged
wherever the window is arranged that day; the board's popup flag only swaps that panel's *shape*,
docked or modal, never whether the dock owns it. A screen that wants a panel with no meaning outside
its own mode brings its own instead of asking for a `PanelKind`: `Teams`'s tasks drawer is the
drawer's own flag (`TeamsView::tasks_open`), drawn inline by `ui::teams::render`, never in the dock,
which is why it toggles instead of dragging and vanishes with the rail rather than persisting across
a mode switch. `Teams` has no inspector: selecting a card opens that agent's
conversation in a `Chat` panel in the right dock instead
(`AppState::select_in_teams`/`open_teams_agent_panel`) — the first chat tab the project already
holds is reused and re-aimed, or a fresh one is minted, and the dock is revealed if it was put
away.

**The internal browser is a dock editor tab, `PanelKind::Browser`, over a raw webview** (`D224`). *Open
in internal browser* in the ⌘K navigator (`NavAction::OpenBrowser`, `Group::Browser`) opens a tab on
the typed address or search; ctrl/⌘-click and `target=_blank` open another beside it. The tab's
action bar carries Back and Forward, one load button (a spinning Stop while a page loads, Reload otherwise), the
address field with a dropdown of the project's history, a Go button that does what Enter does (and
reloads when the field is unchanged), and a ⋯ menu with *Reload*, *Reload, bypassing the cache*,
page zoom (0.5×–3.0×, per tab; *Reset zoom* shows the level), the page **width**, on macOS
*Copy screenshot*, and on Windows, while the project runs on a saved remote
(`Bus::serving_save_id`), a checkable *Browse via remote*: the tab is rebuilt on a loopback forward
proxy (`TunnelKind::Proxy`) that rides whichever link carries that host's tunnels
(`AppState::browser_proxy_port`, `kubiq_tunnel::Registry::follow`), so it browses as the far
machine — its `localhost` included (`--proxy-bypass-list=<-loopback>`) — within the far side's
tunnel allow list. Per tab and never saved. WebView2 fixes a proxy per data directory and WebKit
proxies a whole data store, so proxied tabs keep a cookie jar of their own per profile and remote
(`web_view::proxied_store`: a `via-remote-<save id>` directory under the profile's on Windows, a
store id derived from the profile's and a stable hash of the save id on macOS), which survives
restarts. The proxy rebinds the port it last had in the window where it can; a store first seen on
another port in this process cannot take the new one, so that rare case gets a store of its own
for the run. The last tab off a remote's proxy — turned off, closed, or its project leaving the
window — stops it and re-runs `link_tunnels`, releasing a link kept up only for it; the window
that adopts the project starts its own proxy for each such remote and repoints the tabs. A proxy that
fails to start raises a warning notification naming the remote and the error; the tab keeps the
setting (`ViaRemote.port` is `None`) but gets no webview — an inline notice instead, so nothing
silently leaves from this machine — and the titlebar Remote menu's *Restart remote proxy* row —
shown while a tab is set to browse via the project's remote — replaces the follower (same port
first), repoints every tab riding that remote and rebuilds their webviews, which is the retry. On
macOS it rides wry's `mac-proxy` — macOS 14 symbols, so the bundle's floor
(`LSMinimumSystemVersion`, and `MACOSX_DEPLOYMENT_TARGET` in `.cargo/config.toml`) is 14.0. Anywhere in the tab — the bar or the page holding the keyboard — `secondary-r`
reloads, `secondary-shift-r` reloads past the cache (`reloadFromOrigin` on macOS; WebView2 has no
such call, so Windows reloads plainly), and `secondary-shift-=`/`-`/`0` zoom the page in, out and
back to 100% (`ui::browser::tab_bindings`, context `BrowserTab`; ⌘ on macOS, Ctrl elsewhere; the
shifted spellings `+`/`_`/`)` are bound too). The tab is deeper than `Workbench`, so there
⇧⌘= zooms the page rather than the interface, and off macOS Ctrl+Shift+- zooms out rather than
going forward (`NavForward`) — except in the address field, where `Input`'s binding is deeper. The width is per tab and never saved: *fill the tab* (the default),
Mobile 390, Tablet 768, Desktop 1280 or a custom width (`kit::prompt_modal` at the window root, rung `Layer::BrowserWidth` just above the size
prompt's, 200–4096 px). A set
width narrows the webview's own rectangle, centred and clamped to the tab, so the page reflows as
it would on that screen; the user agent and pixel density stay the desktop's. A tab is loading from
the moment it is opened or an address is entered, not from the page's commit: a server that is
slow or refuses the connection never commits, and the loader lets go after 30s. A move within the
page (the address differs only after `#`) is not a load. **A page the user clicked into holds the
keyboard.** On macOS gpui's view sees ⌘ keys and function keys (arrows, Page Up/Down, Home, End,
forward delete, F-keys) before the page does, so a click in the page (the page reports it) or the
first key after one moves gpui's focus onto the webview's own handle (`web_view::claim_keyboard`):
gpui then leaves those keys to the page, natively, while the window's own shortcuts still match;
⌘C/⌘X/⌘V/⌘A/⌘Z/⇧⌘Z are handed to the page outright (`web_view::forward_edit_key`, `copy:`/`paste:`/…
down its responder chain), because the workbench binds ⌘V and ⌘Z itself. On Windows WebView2 is a
window of its own and takes the keyboard natively. Clicking the address field gives it back. gpui
offers those keys to its view's text input context before its keymap, and with the page holding the
keyboard that context typed them as their legacy codes (U+001C–U+001F for the arrows) into the page
or a gpui field while the page also moved its caret; so while a webview is the window's first
responder gpui's view answers `inputContext` with nil (`web_view::quiet_host_input_context`, on
every webview — browser tabs and web panels alike), and the key reaches the page once. The address
field still refuses any edit containing a control or private-use character (U+F700–U+F8FF), as a
second guard. The field sends a query to the **search engine** of the Kubiq settings' Browser
section (`UiSettings.search_engine`). Cookies and storage live in a **profile**: the project's own
by default, kept when *Persist profile* is on in both the Kubiq and the project settings' Browser
sections, or an ephemeral private store when the project's *Private profile* is on
(`ViewPrefs`). The project's Browser section also clears its history and resets the profile; the
history is host-kept (`BrowserHistory*`, [`transport-contract.md`](../tech/transport-contract.md)).
**A browser tab can fill the window** (`app/present.rs`). *Enter full screen* in the `⋯` menu, the
same row in the page's own right-click menu, and `alt-shift-f` enter the presentation and leave it.
The page alone is drawn: no titlebar, rail, status bar, region, tab strip or address bar. A width
set for the tab does not apply. The window goes to full screen, and leaves it at the end unless it
was full screen before. Two presses of Escape within 500 ms end the presentation
(`escape_presentation()`). The page gets each Escape too. A dialog or a menu that is up hides the
page and keeps its own Escape. The presentation also ends when the tab closes, when the project or
the rail mode changes, when the user opens or reveals another panel, and when the user leaves full
screen by the system's own means. What a host message opens, for an agent, does not end it
(`note_user_opens()`). The system ignores a full screen request during its animation, so the window
asks again until the state holds for one second, and gives up after eight (`Screen`). It is never
saved. `ui::shell` draws the page in place of the dock and the dock does not change, so no panel
closes, the saved layout does not change, and the webview keeps its page. The page has the
keyboard, so its keys are read from native events, never from a page script
(`web_view::PresentationAsk`). On macOS a local event monitor takes `alt-shift-f` before the page
can type its glyph and notes Escape, and `willOpenMenu:withEvent:`, added to `WryWebView` at
runtime, puts the row in the native menu. On Windows WebView2's `AcceleratorKeyPressed` and
`ContextMenuRequested` do the same.

**A page behind HTTP Basic or Digest asks for a sign-in.** `wry`'s navigation delegate does not
answer `webView:didReceiveAuthenticationChallenge:completionHandler:`, so on macOS
`web_view::auth` adds it to `WryNavigationDelegate` at runtime: for a browser tab's webview it
answers from what it holds, else parks WebKit's completion handler and raises
`BrowserEvent::Auth`, which the window turns into a *Sign in* modal (username, masked password; at
the window root, rung `Layer::BrowserAuth` above the width prompt's). *Sign in* answers with the
credentials, a wrong pair asks again with a note, and Cancel or Escape loads without them — the
server's own 401 page. Credentials are held in memory only, per profile, host, port and realm, and
handed to WebKit as `ForSession`; nothing is written or logged, and closing the tab cancels a
question still open. An address typed as `user:pass@host` is loaded without its userinfo
(`browser::split_credentials`), so the password never reaches the field, the tab or the history;
the pair answers that tab's first challenge from the host. A challenge from a tab not on screen, or
one an agent drives through `kubiq-browser`, raises the same modal in its window, and the
navigation waits on it until it is answered. Web panels, proxies and every other
challenge keep WebKit's default handling. On Windows the same modal, store and `user:pass@` rule
answer WebView2's `BasicAuthenticationRequested` (`ICoreWebView2_10`) through the event's deferral,
Cancel being `SetCancel(true)`; WebView2 reports no failure count, so a second challenge for a space
already answered counts as a wrong pair. Web panels there keep WebView2's own sign-in dialog.

**A page that Kubiq does not trust has an entry of its own** (`D311`). `web_view::open_guarded` keeps
the page inside one address prefix. It refuses each new window and each download. Its store is in
memory. It has no inspector, no message handler, no WebRTC and no capture. No screen of the base uses
it. An edition does, in its extension panel.

An agent whose definition names the `kubiq-browser` MCP server drives the same tabs, in the one window
the host picks — including `browser_screenshot` (the visible page as an MCP image, scaled to
`max_dimension`, default 1568; macOS only) and `browser_set_viewport` (the same width setting;
`browser_info` reports it as `viewport` and the laid-out width as `viewport_width`). The tab is a native view stacked over the window, so an overlay that must cover it
hides it while it is down (`ui::shell::overlaid`). Tabs are not saved in the arrangement (`G455`).

| Key (⌘ on macOS, Ctrl elsewhere) | Where | Does |
|---|---|---|
| `secondary-r` | anywhere in the tab | Reload |
| `secondary-shift-r` | anywhere in the tab | Reload past the cache (plain reload on Windows) |
| `secondary-shift-=` (`+`) | anywhere in the tab | Page zoom in, 0.5×–3.0× |
| `secondary-shift--` (`_`) | anywhere in the tab | Page zoom out; on Windows/Linux it replaces `NavForward` here |
| `secondary-shift-0` (`)`) | anywhere in the tab | Page zoom back to 100% |
| `enter` | address field | Go to the typed address or query; reload if unchanged |
| `up` / `down` | address field | Move in the history dropdown |
| `escape` | address field | Close the dropdown, keeping the text |
| ⌘C/X/V/A/Z, ⇧⌘Z | page holding the keyboard, macOS | Handed to the page |
| arrows, Page Up/Down, Home, End, F-keys | page holding the keyboard, macOS | Left to the page |

The `kubiq-browser` tools are `browser_list_tabs`, `browser_open`, `browser_navigate`, `browser_back`,
`browser_forward`, `browser_reload`, `browser_stop`, `browser_close`, `browser_get_content`,
`browser_eval`, `browser_info`, `browser_screenshot`, `browser_set_viewport` and `browser_wait_load`
(`crates/kubiq-host/src/mcp/catalogue.rs`).

**Two kinds of screen stand over the same records, and the split is the point** — `D47`. Agents is
where the user *talks to* the agents; `Teams` is where the user *arranges* them. A
graph is a map of who spawned whom, a column is a transcript and a composer, and neither kind of
screen draws the other's view. Both read one projection of what the host reports about a
project.

**Each built mode's screen is its own document, and this one is the frame round them.** What the
rail selects between, in rail order:

| Mode | What the centre becomes | Document |
|---|---|---|
| `Control` | Two pages, Overview and Tokens, over the running host and the usage meter on the other | [Stats](./stats.md) |
| `Sink` | The application's own test bench — twelve pages of fixtures with nothing behind them | [Sink mode](./workbench-sink.md) |
| `IDE` | The project's files: the explorer, one editor tab per open file, and a viewer per kind | [IDE mode](./workbench-ide.md) |
| `Git` | What version control knows, whole — refs, history, change lists and a diff | [Git mode](./workbench-git.md) |
| `DB` | The project's databases: a connection explorer, table and SQL tabs | DB mode |
| `API` | The project's HTTP requests: a section of collections, and a tab for each request | [API mode](./workbench-api.md) |
| `Agents` | A row of columns, each a transcript and a composer over one live conversation | [Agents mode](./workbench-agents.md) |
| `Teams` | The graph, scoped by a window span, drawing its cards' conversations in the dock | [The Teams graph modes](./workbench-teams.md) |
| `KB` | A knowledge-base document, over the sources explorer described above | [`../wip/kb.md`](../wip/kb.md) |
| `Tasks` | A column per status, a card per task, and the panel that reports one whole | [Tasks mode](./workbench-tasks.md) |

**IDE** draws the project's folder one directory at a time down the left and each open file as its
own centre panel, chosen a viewer by kind — Markdown, a diagram, a picture, a scene or a plain
buffer — with the image editor and the capture behind the same tabs.

**Git** puts the refs explorer in the left region, the conflicted, staged and unstaged lists with
the commit box in the right, and the paged commit history with its painted lanes in the centre,
under a strip naming the repository and what HEAD is doing.

**Agents** is a row of up to eight columns. A column holds tabs, more than one tab is a group, and
every agent the host reports that no column is showing is on the bench. The sidebar lists every
conversation the window holds rather than what is on screen.

**`Teams`** draws a project's agents as cards on a dotted ground, fenced into the task each serves,
arranged by one of twelve algorithms the canvas computes for itself, with a tasks drawer
underneath. It is scoped by a window span and opens a card's conversation in the dock.

**Tasks** is a column per status and a card per task, filtered by labels and one find field, with
the task panel reporting the selected task whole and editing it one field at a time; a mission
carries a plan, raised as a surface over the window.

**Sink** is the kitchen sink: twelve pages of fixtures — a buffer, one per special viewer, the
style reference, the file picker in each shape a screen can ask for, the two settings layouts, a
live conversation beside its bus traffic, the A2UI surface, the script scratchpad and the teamsim
testbed.

**Control** is the Stats screen, **KB** is the documents counterpart of IDE described above, and
**DB** has a document of its own — its Databases section sits in project settings beside the
knowledge base's.

**Storage is an `OptIn` mode directly after DB, and a lens of the one Explorer** (`D286`). The
Storage tile sits in project settings > General > Modes, unlit until a project asks for it. The mode
has slug `storage` and `View::Storage`, and its `LensSpec` admits `PanelKind::Explorer`,
`PanelKind::StoreListing` (`kubiq.store.listing`, keyed by a listing key, one tab for each open root
or folder) and `PanelKind::StorePreview` (`kubiq.store.preview`, keyed by `storeobj:<conn>:<root>:<key>`)
over `RootKind::Files` and `RootKind::Storage`. The project files are drawn with every leaf, so a
file and an object can be dragged between them. The Explorer's Storage section, shown only while the
mode is on, lists the connections, their roots and their folders. A double-click on a root or folder
opens a listing tab in the centre.

**The preview is one bottom panel for the window, reused.** A single object selected in a listing
shows in it: the facts `StoreStat` answers (size, modified, content type, ETag, the driver's own
pairs), then the body. A text object (by content type, or by an extension such as `json`, `csv`,
`md`, `yaml`, `log` or a source file) shows its first 128 KiB, read with `StoreRead`. A PNG, JPEG,
GIF, SVG or WebP image of up to 4 MiB is drawn. Anything else shows its facts only. Open downloads
a temporary copy into `.kubiq-tmp/` and opens it in the IDE. Download asks for a project folder. A
closed preview stays closed until the listing's Preview is pressed. A restored preview reads its
object again.

**Drag and drop moves files across.** A project file dragged from the Explorer onto a listing
uploads into the folder on screen (`StorePut`). A folder is refused with a toast. The drop target is
absent on a read-only connection or a driver that does not write. An object row dragged onto a
project folder downloads into it (`StoreGet` to a project path); a row in the selection carries
every selected object. Both show on the listing's transfer strip. The Storage section of project settings
(`ext_ids::PROJECT_STORAGE`) lists the connections and drills into a form drawn from the driver's
`DriverSpec`. The mode's help page is `help/storage/overview.md`. No feature document covers Storage
mode (`G601`).

**A project is a colour.** Each project owns one of the theme's swatches, and wears it in four
places at once: its dot in the picker, the fill behind its name in the titlebar, the mark above the
rail, and the window's left edge. Two windows on two projects are told apart without reading
anything. The mark is Kubiq's logo on that fill — the white file on a dark swatch and the blue one
on a light swatch, chosen by the swatch's luminance — so the logo reads on whatever the project is
tinted.

**Every window is named by a letter.** Each takes the lowest letter no live window is using — `A`,
`B`, `C`… — printed in its own box at the head of the titlebar, in the project's tint, and beside
every open project in the picker's list. The box sits *before* the picker rather than inside it:
one says which window, the other which project, and a letter inside the chip reads as part of the
project's name. A closed window gives its letter back, so the names stay as short as the set of
windows. The letter is in the operating system's window title too, which is what the window
switcher shows.

**A letter is drawn only where there is a second window to tell it from.** With one window open the
titlebar has no letter box, the picker's first heading is just "This window", and its rows carry no
mark; a second window brings all three back. The letter's whole job is to distinguish, and there is
nothing to distinguish in a single-window session — `AppState::several_windows()` is the one
question the chrome asks, and the operating system's window title keeps the letter either way.

**A project is open in exactly one window.** Openness is not a flag on the project — it is which
window holds it. Opening a project somewhere therefore takes it from wherever it was, and that is
the only way a project moves between windows.

**A window with no project open stays open, on a screen of its own.** No panes, an explorer that
says it has nothing to show, no open files, and "Add a project…" in the middle of the window. This
is where a first run starts, where closing a project leaves the window, and where taking a project
into another window leaves the one it came from.

**Kubiq never closes a window.** Only the user does, and the application quits with its last one. A
window holding nothing is a window waiting for a project, not an error to be tidied away.

**The empty state is two panels and a strip.** The centre panel says no project is open and offers
to add one; the explorer keeps its place in the arrangement and its size, with one muted line in it
rather than a tree; every chat tab is hidden, because a conversation about nothing is a fiction. The `+`
at the end of the pane region's tab strip is not offered, because there is no folder to start a
harness in — but the chevron beside it is, and its menu offers the console: the one panel a window
with no project has a reason to show.

**The explorer, the open files and the terminals belong to a project, not to the window.** A window
holds one set of each per project open in it, and switching between them is a lookup: the tree, the
tabs and which terminal panels are drawn all change together, and nothing is re-read or rebuilt. The
terminals of the projects behind keep running and keep their scrollback.

**A project leaving the window takes its panes and its running agents with it — moved, or ended.**
Moving it to another window moves them: the harnesses keep running and answer to the window that
took it, which is what `Message::AdoptProject` re-homes on the host's side, and only the scrollback
is lost, because the emulator is rebuilt on the taking window's bus. Closing it or forgetting it
ends them: the terminal harnesses are killed and every conversation whose process is up is unloaded,
because a pane nobody is left looking at is a leak. Closing asks first when any of those are open,
or when a buffer is unsaved, in the same modal the window's own close raises. An unloaded conversation
is stopped rather than deleted: a conversation the user marked to keep comes back, and the window's
own close is what retires the rest. What the project *remembers* is written down first, so reopening
it brings its files back.

**A project shows one workspace at a time, and the workspace menu switches it.** A workspace is a
folder plus a branch (glossary). The main workspace is the project folder. A linked workspace is a
git worktree with a root id of its own, and the window opens it as a project of its own behind the
same entry. The registry keeps a root snapshot for each linked workspace: `project(id)` answers a
root id, while `all()` and the pickers list owners only. A switch replaces the entry in place, opens
the new root if the window does not hold it, and keeps the root it left open in the background, so
its terminals and agents keep running. A switch asks the root's data lists again. Data-family
messages arrive with the owner's id, and the window reroutes them to the shown root. A
`ConversationStarted` lands in the shown root too, whichever root the agent runs in. A
mission's agent starts in the workspace that the host chose, else in the main one (`D252`). One component
draws the workspace menu, and three triggers open it: the explorer header (the `Explorer` label
becomes the branch and a chevron, and a folder that is not a git repository keeps the label), the
status bar's branch item, and the titlebar project menu (the workspaces listed under the project
row). The menu lists main, then the linked workspaces with their binding shown faint, then *Not
opened* worktrees git lists that are not workspaces (a click adopts one), then New workspace… and
Prune. A linked row offers Forget and Remove…. A missing folder shows as `folder missing`. The window
sends `ListWorkspaces` when the menu opens and when a project opens. A **refresh** icon button sits
directly beside the explorer header's selector, and shows only when the selector shows. It asks
`ListWorkspaces` again and refreshes the git state of the root on screen (`AppState::refresh_workspaces()`,
which calls `refresh_git()`) and the overview and working tree of every other open root of the
project, because a section heading and a tab label read a root's cached head, so a branch changed outside Kubiq reaches the selector, the menu rows,
the status bar and the file tree's marks. The reads are local: it never fetches. The button is
active while the git refresh is pending.

**New workspace… is one dialog with three modes.** New takes a branch name and a base, and the base
defaults to main's branch. Existing takes a local branch from the list, or a name in a text field.
Detached takes a commit. The dialog notes where the folder goes (beside the repository, in
`<folder>.worktrees/`) and that git checkout hooks and submodules are not run. A refusal shows inline.
When the branch is checked out in another workspace, the dialog offers a new branch from its tip
(`<branch>-<n>`), a detached checkout at its tip, and a switch to the workspace that holds it. On
`WorkspaceCreated` the dialog closes and the window switches to the new root.

**Remove… asks before it deletes a linked workspace.** The dialog shows the branch, the count of
changes and ahead/behind against the base. "Delete branch if merged into <base>" is a checkbox, and
a force checkbox shows when the branch is not merged. An adopted worktree is noted. With uncommitted
changes the button reads "Discard changes and remove". Live agents are a refusal shown inline. On
`WorkspaceRemoved` the window goes back to main and drops the root.

**A linked workspace wears a workspace mark.** The mark is the `workspace` icon: a box that holds
the branch mark. Every workspace trigger and row draws it (`ui::workspace::branch_mark`). A control
that means a git branch keeps `git-branch`. The rail badge of a project showing a linked workspace
carries the mark centred under the project's initials, in the badge's own foreground — the
project's tint on the rail, the on-accent ink on a filled badge. Its tooltip reads `project · branch`.
The status bar branch item carries the same mark. A link may name a workspace, and an item tab may
read from a workspace that is not on screen: "The workspace is a third axis" below says how.

**A task or a mission finds its workspace through the catalogue.** The binding is on the
`WorkspaceRecord` (`WorkspaceBinding::Task` or `Mission`), never on the task.
`AppState::bound_workspace` reads it, and `AppState::bound_branch` prints its branch from the host's
last `Workspaces` row. A task's **Create workspace** sends `CreateWorkspace` with a new branch
`kubiq/<key-or-short-id>-<slug(title)>` (`state::workspace::task_branch`) and `binding:
Some(Task(id))`. The window switches to the workspace on `WorkspaceCreated`, as for the dialog. A
refusal is kept on `AppState::task_workspace` and shown in the task detail. **Open workspace**
switches to the bound workspace. The window asks `ListWorkspaces` again when a task with a bound
workspace is selected and when a mission with one is aimed at, so the hand-off row is fresh.

**The hand-off row is one component** (`ui::workspace::handoff`). The Git screen, the task detail
and the mission panel draw it. It reads `<branch> · N ahead, M behind <base> · clean|K changes`,
offers Push, Open pull request, Copy branch name and Open in main, and warns when the branch
changed `.kubiq/`. A narrow panel puts the actions on lines under the branch line.

**The project picker is a small manager, not a list of values.** It searches on name and path, and
divides into three groups, top to bottom: **open in this window**, **open in another window** with
the letter of the window holding each, and **history** — everything open nowhere, with how long ago
it was. A group with no rows is not drawn. A project's row moves between the groups as the project
moves between windows, in every window's picker at once. The three ways in — Add, Clone, Open
remote project — sit between "open in another window" and History: what is already open answers
"where is everything", how to add to that list is one topic read together with it, and History is
what has piled up, drawn last. **History shows at most nine rows.** Past that it hands off to an
"Others…" row — styled like Add, Clone and the rest, opening the **All projects** modal: every
project in the catalogue, filtered the same way. A click on the row opens the project here. Open in
a new window and Forget are buttons on the row, and they do not open the row. The list scrolls
rather than a menu that keeps growing. **Acting on
a row clears the picker's filter first** — opening it, Locate, Take into this window, Open in a new
window, Close in this window or Forget each empty the search field before they run, so the list the
user returns to is the whole one. The All projects modal's Forget empties its own search the same way.

**Both lists answer the keyboard.** The caret stays in the search field. Up and Down move the
highlighted row, and the highlight starts on the first row whenever the text changes. Enter acts on
the row: it opens a project, or runs Add, Clone, Open remote project or Others. Cmd+Enter on macOS
and Ctrl+Enter elsewhere opens a project row in a new window. Backspace and Delete **edit the text
while the field holds any**. With an empty field they act on a project row: in the picker, Forget
(its confirm row, which Enter then confirms and Escape cancels) and nothing on a project open in this window, and in
the All projects modal, the same Forget confirm row, which its Forget button raises too. Escape
closes the list. A row in another
window takes no new-window key. The bindings are `ui/project_menu.rs`'s `key_bindings`, shared by
the two lists. **A project row shows no path**: the name's tooltip carries it. **Cmd+E opens the
picker** on every platform with the caret in its field, and **Cmd+Shift+E opens the All projects modal**. Both are window-wide, from a buffer too, and
are Cmd only because Ctrl+E is end-of-line in a terminal and in an input.

**The same three ways in are also reached without opening the picker.** A `+` sits in the titlebar
after the project's own controls (settings, web link, run tools), past a rule, and runs Add directly — the same folder chooser the picker's own Add row
raises. A chevron beside it opens a small menu offering the identical three rows, Add, Clone and
Open remote project, worded exactly as the picker's foot words them; picking one runs the same
`AppState` method the picker's row would — `ui::menus::new_project` is the one list the menu draws
and a pick resolves against.

**A remote project's row carries a connection dot before its name**: green while a drone serves it,
grey (`text_faint`) while it is pinned to a drone and none does; local projects carry none
(`ui::project_menu::remote_dot`, read from `AppState::project_pinned_unserved` and `project_host`).

**Every row is one line, and the name has the right of way.** The name takes the space it can; the
path, when it has a parent, is the last component with a leading `.../`, and it is printed **only
when what is left over holds it** — a folder is the answer to "which of these two is it", which is
worth nothing once the name it is meant to distinguish has been truncated to fit it. Hovering the
name shows the full path as a tooltip whether or not the row had room to print it. A row
whose folder is missing, is not a directory, or cannot be read prints that path in the warning
colour with a mark beside it, and offers **Locate** — which re-points the record through the system
folder chooser and keeps the id, the colour and the history. A row that runs on a drone offers no
Locate: its folder is on the far machine, and opening the row again is what re-dials. A record is
never removed because its
folder went: an unplugged drive and a worktree mid-rebase are both temporary, and forgetting is
always the user's action.

**Forgetting asks first and says what it will do.** It drops the record and everything Kubiq
remembers about the project, and touches nothing inside the project's own folder — which is why the
word is "Forget". Rename and recolour are not on the row: they live in project settings.

**Choosing a project's folder is the operating system's dialog**, both for Add and for Locate — the
chooser the user already knows, with their bookmarks, their network volumes and a path field. Kubiq
draws no folder browser of its own for this. Opening a file or a folder *inside* a project stays in
the interface, where the explorer is. Adding a folder already in the catalogue points at the project
that is there rather than making a second.

**Add does not create the project on the spot.** The chooser returns a folder; project settings
opens over the window with only General enabled, the path filled and immutable, and the name
prefilled from the folder's last component. Create sends `AddProject`. Cancel leaves the catalogue
untouched.

**The project dialog has no dialog-wide footer.** Two sections are draft forms with their own pinned
`draft_footer` (Cancel, and Save or **Create project**): General holds the name, the colour and the
initials, and Remote holds the folder on the other machine and the drone. The page of a project
provider and its copy settings are draft forms with their own footers. Every other project setting applies on change. The dialog keeps one leave
guard. `AppState::project_draft()` lists the values of the two dialog drafts, and the Cancel, the
close, an outside click and a nav switch ask "Discard unsaved changes?" in the footer when they
differ (`leave_project_settings()`). A drill-in page on screen answers first, with its own Back. A project has no description field: the record stores
none. In create mode General is the only section that works. Every other section draws
`requires_record`.

**Where the project keeps its data is chosen in that panel, and only there.** A "Project data" row
offers two answers: Kubiq's config folder, which is the default and writes nothing inside the
project, and "In the project (.kubiq/)", which writes the tasks, the project metadata and the
configuration to a `.kubiq/` folder the project commits — with a `.gitignore` that leaves this
machine's caches and view state out. **The edit panel draws the same row and it moves the data**
(`T-249`): a pill sends `SetProjectStorage`, and because that copies a tree across two unrelated
roots nothing is drawn as moved until the host says so. The row names the mode it is waiting for
while it waits, takes no further click until it is answered, and then either shows the directory
`ProjectStorageMoved` named — the record's own new mode arriving on the `ProjectChanged` broadcast
beside it — or, on `ProjectStorageError`, goes back to the mode the record still has and prints the
refusal in full. **The host refuses the move while a pane or a conversation is running in the
project**, which is the refusal a user meets most, so it is shown rather than swallowed. `D173`
and [`../tech/project-structure.md`](../tech/project-structure.md)
are the shape of the folder.

**Cloning is the picker's second way in.** A "Clone a project…" row sits beside Add and opens a
modal of its own. With a connection to GitHub, GitLab or Gitea the modal lists that identity's
repositories and filters them as the user types; a repository URL pasted into the modal's own field
needs no connection at all, and is what reaches a public repository. Either way the branch is picked
from what the remote actually has — the provider's branch API for a connection, an anonymous ref
listing for a bare URL, anonymous over https and through the ssh chain over ssh — the destination folder is chosen in the platform's dialog, and shallow is a
checkbox. A pasted URL may be https, `user@host:path` or `ssh://[user@]host[:port]/path`. An ssh
URL stays ssh, with its path as typed, and uses the same credentials as fetch and push: the ssh
agent, then `~/.ssh/id_ed25519`, `id_rsa` and `id_ecdsa`. A key file with a passphrase is skipped,
so such a key must be loaded in the agent. An https URL stays anonymous. `http://`, `git://` and
`file://` are not a repository URL. The branches of a pasted URL are asked 600 ms after the last
keystroke, because over ssh each ask is a login. The connection last used is remembered, so the
modal reopens where it was left.

**"Open remote project…" is the picker's third way in**, sitting below Add and Clone. With no
remote host attached it opens the "Connect to a remote host" modal instead of a dead end, since the
row is the only place a first-time user learns the feature exists at all. With one remote it raises
the file picker walking that host's own filesystem, rooted at whatever `BrowseHostDir { path: None
}` answers with; choosing a folder there sends `AddProject` to that host rather than to the local
one — unless the host is a drone, which keeps no catalogue: then the folder becomes a local project
pinned to the drone's carrier ([`drone.md`](./drone.md)). **With more than one remote attached it opens the one the application settings' Remote section's saved-hosts block has
active** — `AppState::preferred_remote_host()` reads `Bus::active` and falls back to the first
remote attached when `active` is Local (the common case, since nothing points it anywhere else
until the Hosts dropdown, below, is used), so the row never refuses to act just because a second
remote showed up.

**The clone registers the project itself.** There is no Add afterwards and no success dialog: the
project arriving in every window's picker is what says the clone finished. Until then the modal
names the stage it is on — resolving, counting, receiving, checking out, registering — rather than a
percentage, and Cancel is live throughout. A cancelled or failed clone leaves nothing behind, its
partial destination removed, and the modal says which of network, authentication, a repository that
is not there, a folder already there, an unsupported provider or a refusal it was.

**A pasted repository URL is a clone, wherever it is pasted.** Typing one into the `⌘K` field and
pressing Enter opens the same modal on that URL — see the navigator below.

**A clone can be ephemeral.** The checkbox puts it under Kubiq's own ephemeral folder instead of the
default project folder and marks the record `temporary`: the case is a repository read once and
thrown away — a pull request looked at, a dependency checked before it is trusted. Closing an
ephemeral project turns its row into the same inline confirmation a project with terminals raises,
saying that the clone will be discarded, and confirming sends `ForgetProject` the way closing any
temporary project does. The host is what deletes the folder, and only when the record is
`temporary` **and** the folder lies inside the ephemeral root — a folder dragged in from anywhere on
the disk is `temporary` too, and the root is a setting a user could point anywhere (`D74`). Folders
left under that root by a crash are swept at startup, after the catalogue has loaded and can say
which of them no record names.

**A 3-dot next to the title chip opens project settings for the project this window is showing.**
The path shows in the dialog header and General has no row for it. The rail initials sit beside
the colour. The home directory is abbreviated to `~` for display
(`ui/sink/project.rs::home_abbreviated`; nothing stored or sent is ever the abbreviated form). Documentation and Integrations are not drawn at all here: they are
`SectionGate::SinkOnly`, which is fixture copy, and a row the live dialog can only ever grey out is
a row the live dialog does not have (`T-231`). Save writes the name and colour through
`UpdateProject`.

**Project providers and Ways to work are two sections of the dialog.** Both register from
`ui/providers/mod.rs` through `ext::settings::register`, with nothing in `ui/sink/project.rs` for
them. No code in either names a provider. [`workbench-tasks.md`](./workbench-tasks.md) has what the
pages hold.

**Skills and MCP servers are two more sections under Agents, and each has a project twin.** The
application's pair sits after Agent definitions (`kubiq.settings.skills`, `kubiq.settings.mcp-servers`);
the project dialog's (`kubiq.project.skills`, `kubiq.project.mcp-servers`, gated on a record) draw the
same component with that project as the layer and, below the project's own rows, a `From the
application` group with no actions, on which an entry the project shadows by id says so. Arriving at
any of the four asks `ListCatalog` for the layers it draws. **Skills** lists a layer's skills (id,
origin badge `Installed` / `Linked` / `Folder`, description elided, a Remove icon action — absent on a `Folder`
one, which leaves with the folder entry under `Scanned folders`), with `Add skill folder…` and `Add
skills directory…` (Kubiq's host folder picker, `PickerOwner::SkillFolder`, answered with `AddSkill`)
and `Browse repositories…`, a modal that searches the configured sources (`SearchSkills`, source
pills, `Install`). The application page alone also lists the sources with a Remove icon action and `Add source…`
(a git address and an optional path; `SaveSkillSources`). **MCP servers** lists a layer's servers
(id, `Local` / `HTTP` / `SSE` badge, command or URL elided, Edit and Remove icon actions) with `Add MCP server`
and `Search registry…`. The form takes Local (command, arguments and `KEY=VALUE` lines) or Remote
(URL, HTTP or SSE, `Name: value` header lines), an optional description, and a paste box whose `Fill
from paste` asks the host to read it (`ParseMcpConfig`): one server fills the form, several are
offered to pick one or add all. The registry modal (`SearchMcpRegistry`) lists servers with one button
per way to run each; picking one fills the form and lists what still needs a value. A write is a
message and the answer is the layer: the form closes when the `Catalog` for its layer arrives, and a
`CatalogError` leaves it up with the host's sentence. The message names no page, so the refusal is
filed under the section of the page that asked (`CatalogState::refused_section`): Skills or MCP
servers, of the application or of the project. That section's banner shows it, on the list and on
its drill-in pages. The four modals have `Layer` rungs above the definition form.

**A remote MCP server shows its sign-in** (`D248`). `AppState` keeps the latest `McpAuthState` for
each server, keyed by the catalog layer that defines it and its id (`settings.mcp_auth`), because a
project can define a server with the id of an application server. A `HTTP` or `SSE` row with a
state draws a chip: `Signed in`, `Sign-in expired`, `Not signed in` or `Sign-in failed`. Its icon
actions are `Sign in` (`Not signed in` or `Sign-in failed`), or `Sign out` then `Reconnect`
(`Signed in` or `Sign-in expired`). `Sign in` mints a `McpSignInId` and sends `McpSignIn`. One
sign-in runs at a time (`settings.mcp_signin`), drawn as a `slab` above the list on the layer that
started it. The panel shows the stage from `McpSignInPending`. On `McpSignInAwaiting` the window
opens the browser, because the host never does. It opens `http` and `https` links only. The panel
then shows the link and a `Paste the redirect URL` field. The field takes the keyboard. Enter or
`Submit` sends `McpSignInPaste` (for a host on another machine, `G490`). `Cancel` or Escape sends
`McpSignInCancel`. The field is hidden while the code is traded, and it is emptied whenever the
flow ends. The panel closes only on `McpAuthState` `SignedIn` for its own server and layer. A
`McpSignInFailed` for its flow keeps the panel up with the reason and a `Close` button. Any other
state changes the chip and nothing else. The host raises the notification for a running agent's
grant that stopped working (`D248`). The window raises none.

**Agent definitions is the project's own nav item, and it opens on `Use the global agents`.**
Ticked is the default and means every global is on offer at a start aimed here. The list below
is drawn either way — while ticked the globals show ticked and read-only, and unticking lets each
be ticked on its own. This project's own setups, each with Edit (the same definition
form the application's own section opens, saving back into the project), Clone and Delete (behind
a confirm, `DeleteAgentDefinition`) as icon actions, and `Disable`/`Enable` (a
save with only the off switch flipped),
any refusal the host sends drawn as a banner above them, `Add agent`
above them under the same no-harness guard the application section's carries, and then the
globals, each with **its own tick**, a `Clone to project` and a Delete icon action (behind a confirm that warns
projects using it lose it). Unticking a global takes it out of what a start in this project is offered and
changes it nowhere else; `Clone to project` copies it into the project under a free name, which is how
a global is taken in and edited here, because a global itself is still edited where it was written. A
global a project setup shadows by name says so on its row and is drawn faint — only the copy above
it is the row that answers for it.

**The tick is the record's.** `ProjectRecord.definitions_use_global` and
`ProjectRecord.definitions_allowed` are what outlive the dialog, written by an `UpdateProject`
sent on the click the way the index and mission-term rows are, and honoured at resolve time.
`ProjectSettings::definitions_use_global` is only what the open dialog draws from. With the flag
on, every global is inherited; with it off, only the ids on `definitions_allowed` are. The
project's own setups are in scope either way — narrowing the inheritance never takes away a setup
the project wrote itself — and shadowing by id is unchanged.

**Two more ticks, `Use harness agents` and `Sync agents between harnesses`, are about the agent
files the harnesses read from inside the project** (`D233`) — the folders, their formats and the
sync rule are `agent-manager`'s (`crates/agent-manager/src/harness_agents.rs`, linked from
[`../tech/agent-manager.md`](../tech/agent-manager.md)). Both off by default,
both drawn only for a project already in the catalogue, both `ProjectRecord.harness_agents` written
by `SetProjectHarnessAgents` on the click (`AppState::set_project_harness_agents`, mirrored at once
into `DefinitionScope::harness_agents`). With `Sync agents between harnesses` on, a **Sync now**
row shows a `Sync` button that sends `SyncProjectHarnessAgents` (`AppState::sync_project_harness_agents`):
the host rereads and aligns the files by the same newest-wins rule and sends the definitions list
back. A synced project is never prompted about its local agents (`D230` strip): the host trusts them
as the files hold them each time it syncs. With `Use harness agents` on, every agent found in those
folders is listed among this project's own setups with a `Local` badge and the folders it has a
copy in; Edit opens it in the same form and saves back to its files, Delete removes every copy
behind a confirm that names the folders, Clone writes a stored copy, and a stored setup of the same
name hides it. A local agent is **offered at a start** while the tick is on
(`SettingsState::startable_definitions_in`): the New agent dialog's row reads `local` and its
folders, and one with no harness to run on — none in its file and no default agent, or a harness
not installed — is drawn faint with the reason on hover
(`WorkbenchState::local_agent_unstartable`). The host runs it like a stored project definition and
under the same trust check (`D230`): one written or edited outside Kubiq is refused until approved,
and Kubiq's own save of it trusts what it wrote. With `Sync agents between harnesses` on, the host keeps every agent in every harness folder
the project has, the newest copy winning where they differ — on project open, on the tick, every
time the definitions list is sent, and after a local agent is saved. The definition form, opened
for a project, carries a `Local agent` tick: it takes only while the project shows its harness
agents (an agent already local can always be unticked, which moves it back into Kubiq's store),
and a ticked save writes the agent as a file — into every synced folder while sync is on, else
into its harness's own folder, else the library's cross-harness one.

An agent definition saved here belongs to the
project, which is a fact about where it is stored and not a field it carries (`D158`): the host
keeps it under that project's own directory, offers it when an agent starts in that project, and
deletes it with the project — forgetting the project takes the whole directory, agent definitions included,
and nothing asks first. `Add agent` raises the same agent definition form the settings page raises, aimed
at this project; `Edit` on a row reopens it in the scope it was found in, because Edit is not a
way to move an agent definition between roots. **The project's own rows appear nowhere else.** The application's own
Agent definitions section lists the global ones only — "visible only in the project they were created
in" is the ask, and a second listing under Settings would contradict it. The cost of reading it
that way is that a surface holding no project offers none of them. The new-mission dialog holds one, so
its planner and worker pickers list the project's own definitions beside the global ones.

**Tasks says which lanes this project's board draws.** Every one of the seven statuses is listed —
hidden ones included, since a page that dropped them would be a page with no way back — with two
independent switches each: whether the lane is drawn at all, and whether it shuts itself to a strip
while it holds nothing. Both are the project's, written onto the record through `UpdateProject` on
the click, the way the index pill and the search excludes are. A hidden lane still holds whatever
work is in it: hiding is about the board, not about the tasks, and nothing is moved or deleted.
A lane that shuts itself when empty still opens on a click — the board keeps that answer for the
window in `BoardState::opened`, the counterpart of `shut`, and neither list is written down.

**Remote says where the project's folder actually is** — here, or behind a drone on another machine.
It is the dialog's fourth nav item, enabled on the same terms as Tools and Tasks: all three attach
to a record, and a folder not yet in the catalogue has nothing to pin. On-a-drone asks for a saved SSH profile, the
folder on *that* machine, and the drone's lifetime — the same three presets the connect modal
offers. Saving writes the record and stops: **nothing dials from here.** The drone is launched, or
an already-attached one adopted, when the project is next opened, which is the moment there is
anything for it to serve. A project pinned this way keeps its row in the catalogue whether or not
its drone is reachable; with the drone away the row reads as unreadable and names it, so a laptop
that sleeps loses the drone and never the project.

**The rail modes are tiles, as the rail's own icons, split by rail group.** The mode's rail group decides whose switch it is (`T-353`, `RailMode::is_app`). The APP-group modes (Control, All Teams with All Agents, Sink, Studio's own, Extensions demo) are offered in Application settings > Appearance, drawn with no project open and stored once for every project and window in the interface settings (`UiSettings::hidden_modes`). The PROJECT-group modes (IDE, Git, DB, Storage, Agents with Teams, KB, Tasks, and the contributed Delivery and Azure DevOps) are offered in project settings' General and stored in the open project's own view blob (`ViewPrefs::hidden_modes`, or `opted_in_modes` for an `OptIn` one), so toggling one affects only that project; with no project open such a mode counts as on. `Availability` still decides whether a mode is offered at all. One tile per rail entry (`D342`), lit when
the mode is on screen and flat when it is not, flipped by a click — it takes effect at once, never through `UpdateProject`, and survives a restart. A stale app-wide `hidden_modes` entry for a mode that is now project-group is ignored. An app-group mode is stored app-wide whatever its `Availability` (a `When` one still needs its predicate). **The last lit mode cannot be
turned off** — the last enabled `Always` app-group mode cannot be hidden (the only ones every project shows), and a project cannot hide its own last enabled mode — and hiding the mode the window is in moves it to the first one still visible. A rail
group whose every mode is hidden takes its heading with it.

**A folder dropped on the editor centre or a file tab opens at once, as a temporary project.** The
host mints an ordinary record with a `temporary` flag, never writes it to the catalogue, and keeps
it only in memory — gone at the next launch. It is named after its folder, and it wears the
theme's grey tint in every place a project's colour shows rather than a swatch, because it is not
in the catalogue and should not look like it is. Every file, git, work and pane operation works
against it exactly as it would any other project. Its titlebar button is a `+` rather than the
3-dot, and opens the same project-settings dialog. **Naming it there is what keeps it**: Save on a
temporary project sends `UpdateProject`, and the host's answer clears the flag and writes the
record down — there is deliberately no separate "promote" message, so the button reads "Keep this
project" rather than "Project settings" and the General footer's button reads "Create project" rather than "Save". Adding the same folder again through the picker's chooser promotes it the same way.
Closing a temporary project sends `ForgetProject`, but only once no other window still holds it —
the project message is a broadcast, so a second window's picker can still be pointed at it.

**Each group's rows carry the actions that group needs.** In this window: click to point the window
at it, `Close` to close it, `ExternalLink` to send it to a window of its own. In another window:
click to bring that window to the front — which is how the user moves between windows — or
`ArrowLeft` to take the project into this one. In history: click to open it here, or `ExternalLink`
to open it in a new window. Closing a project that still has terminals running turns the row into a
question rather than taking the click.

**The middle of the titlebar is one field, marked `⌘K`.** The chord raises the navigator over the
field and puts the caret in it, and Enter then goes to the row under the cursor. **Enter with the
navigator shut is the same chord**: it raises the list rather than searching, and since the list
opens on its own Search row, Enter twice is a project content search. **`⌘⏎` is the way past the
list**: it runs that search straight from what is typed, whether the navigator is up or not. The
search itself switches the window to the IDE, hands the text to the search panel's own query
field, reveals the panel (`reveal_search`) and runs a project content search — then clears the
field, the way a command palette clears once its command has fired. A no-op with no project open. The field draws itself with the kit's shared text-entry container — a surface
with a coloured left edge, and a bottom underline while it holds the keyboard. There is no
breadcrumb: the titlebar says which project, the tab strip says which file, and repeating it in the
middle bought nothing.

**Every place the window can show is one value, and one call goes there.** A destination names a
project, a view — a file by its tab key, a folder, a pane, the graph with its selection and its
inspector tab, an agent, a task, a chat, or one of Control, Knowledge, Git and Logs — and
optionally a spot inside that view: a line, a span, a heading slug, a viewport or a graph node.
**The locus is not part of the place**, so arriving at a file already open moves the caret and
nothing else. A link, a card's button, a bookmark, a navigator row and a back press all end in the
same `navigate` call, which is what keeps one record of where the user has been. A screen pointed
at nothing — the graph with no selection, the board with no task — is not a place, and the kitchen
sink is not addressable at all: it is the test bench and has no project behind it. **A destination
names a project, never a window**: one whose project another window holds sends *that* window there
and raises it, so nothing moves between windows and the follower's own place is untouched.

**A repository's remote earns a globe beside the 3-dot**, which opens the project's page on its
provider and says which URL in its hint. It is drawn only when `kubiq_proto::git::web_url` recognises
the default remote's URL, so a project that is not a repository, has no remote, or fetches from a
local path shows nothing rather than a dead button.

**The project's runnable tools are a play triangle and a chevron, next along from the globe.** They
sit with the project's settings and its web link because that is what they are — a property of the
project rather than of a terminal — and both are drawn only with a project open, for the same
reason the new-pane control is: a tool runs in a project's folder. The triangle runs the **first**
tool the project offers and its tooltip names it; with no tool to run it does nothing and says so.
The triangle runs only a tool the user wrote; a target the host discovered is reached from the
chevron. **The chevron opens the run picker, a filter field over every applicable tool** (`ui::run_tool_menu`,
rows from `state::run_picker::rows`): *Favorites* first, then *Recent* (the last three runs, not
starred), then the tools the user wrote — the project's before the machine's — and, past a rule, the
targets the host found in the project's `justfile`, `Makefile`, `mise.toml` and `package.json`, the ones run before
first. No tool appears twice, and typing cuts every section by a subsequence match on the name.
Each row leads with its origin's icon — the runner's, or Kubiq's own mark for a tool the user wrote —
and ends with a star and the controls its state allows: Play for a tool with no live pane, Stop and
Restart plus a running dot for one that has. **A tool has one live run**: clicking its name (or
Enter on the row) brings the live pane forward and gives it the keyboard, and only a tool with no pane
is started. Stop keeps the picker up and the row turns to Play when the host reports the exit;
the star adds the tool to the project's `ViewPrefs.tool_favorites` and every run is written to
`tool_recents`. A project with none to offer draws one note saying so, so the control never opens
onto nothing. The list is asked for every time the chevron opens, which is what makes a tool added in
the settings, or a recipe added to a runner file, runnable without a restart; a scan that finishes
after the picker is up replaces the rows. **Starting one brings the pane region on screen**: the bottom region opens if it was put
away, and a window in a mode with no pane region at all — Control or the kitchen sink, neither of
which is a view onto a project's folder — is moved to the IDE first. The rows themselves, what a
pick sends and what a tool is are the panes-and-terminals document's.

**Back and forward are one stack per window, spanning every project it has shown.** `⌃-` and
`⌃⇧-`, and two controls at the left of the titlebar, past a rule from the project menu's controls — project settings, the web link, the run controls, then, past a rule, the
`+`/chevron pair, the remote-host pair, and whatever the titlebar-item container
(`ext::titlebar`, `Contributions::titlebar_items`, empty in the base) contributes, each item asked
on every draw and drawn behind its own rule only when it answers `Some` — an edition's
buttons; `ui::titlebar::live_dot` is the remote button's green serving pulse, shared with them: they walk that project's places, so they sit beside it
rather than beside the field — each drawn
faint and taking neither pointer nor click when its end of the stack is empty, and each carrying
the name of where it would
go, with the project's name in front of it when that is not the project on screen. An arrival is
recorded once a frame from what the window is actually drawing, so there is no call site to keep in
step: a rail switch, a file opened, a tab brought forward and a project change are new places and
push; a caret move, a pan and a zoom are the same place at a new locus and refresh the entry where
it stands; a filter, a panel toggle and a palette change are not places. Going back and then
scrolling means coming forward lands where the user left rather than where the link pointed. The
stack holds 64, drops its oldest, and is not persisted. An entry whose project another window now
holds is stepped over and kept; one whose project has been forgotten is dropped.

**A destination survives being written down, as `kubiq://<project-id>/<view>[/<item>][#<locus>]`.**
The view slug decides how much follows it rather than the number of segments, so a file path needs
no escaping: `ide` and `explorer` take everything up to the fragment, `terminal`, `tasks`, `chat`
and `agents` take exactly one id, `graph` and `teams` each take `s:<session-id>` or `a:<agent-id>`
— the prefix is forced, because both are 26-character ULIDs and the text alone cannot tell them
apart — followed optionally by `chat` or `tasks`, and `control`, `kb`, `git` and `logs` take
nothing, a trailing segment on one of them being a different string rather than a refinement.
`teams` alone may carry a third part after the tab, naming a delegate: the id of the `Task` call
that spawned it, unsplit and taken to the end of the item, so a call id holding its own `/`
survives; a `teams` link built on `s:` never carries one — a session has no delegate, and one named
on it parses as no link at all. **A `teams` link names the project of the agent it points at**, not
the window's active one; a `teams` link built on `s:` names no agent, so it names the project
holding the session — the first agent under it answers, the same way the session pills resolve the
chip they wear.
The span is not in the address, because the span is not part of the place: the same agent read on a
canvas showing one project and on one showing six is the same agent, so a link built under the
window span is one a window in the project span can follow. The fragment is `L42`,
`L42-58`, `v=x,y,scale`, `n=key` or a heading slug. `%`, `#`, `?`, space and the control bytes are
escaped and UTF-8 passes through raw, so a link stays readable. **A project file is a node
address**, `files/<path>` (`inbox-unified-explorer` §8.1). An optional `?lens=<slug>` before the
fragment names the lens to prefer, by its rail slug (`Destination::lens`). Only the last `?` that
starts `lens=` is the query mark. Any other raw `?` stays part of the path, as it did before links
had a query. A `lens=` with a bad slug is no link. `ide/<path>` is an alias of
`files/<path>?lens=ide`, and the printer writes that pair as `ide/`, so old links and bookmarks still work. A query store file is
`queries/<path>` (`View::Query`), and it opens in the DB lens. **The project is written as its id
and drawn as its name**: a name is not stable and a bookmark from three weeks ago needs one that
is. **Parsing is total** — a string that does not parse is not a link, and nothing at all happens.
`Copy link` is on the explorer's row menu and on a file tab's menu.

**A bookmark is a destination the user wrote down, with a name.** `⌘⌥K` writes down where the user
is, and takes it away again if it is already down. Bookmarks ride the project's own preference
blob, so forgetting a project forgets them, and a chat is never offered one because its id is
minted by this window and means nothing tomorrow. **A line number rots, so a bookmark on a line
keeps that line's own text**, trimmed and capped at 120 characters. When the file is read again the
number is trusted first — so a line that appears twice does not have its bookmark stolen by the
other copy — and then the text is looked for outward, 200 lines either way: found elsewhere, the
bookmark re-stamps its number; found nowhere, it is **adrift**, drawn in the warning colour and
never quietly repaired. A bookmarked line is lit by a highlight over the line itself, and a file's
tab wears the count of the bookmarks it holds so it says so while their lines are off screen. The
project's bookmarks are a collapsible section at the head of the explorer, above the filter and
outside the tree's focus, so neither the tree's keymap nor its cursor knows it is there; the rows
are plain, and the only thing to do with one is go where it points.

**The navigator is the list the `⌘K` field offers.** Flat and single-select — up and down walk it,
Enter goes, Escape takes the list away and leaves the typing alone. **Search is the first row
whenever anything is typed** — it is what was typed, offered as a project content search, never
filtered and always under the cursor as the list opens. Then five groups, drawn in this order:
Recent, Bookmarks, Files, Tasks and Agents, eight rows each, matched by subsequence over what the
row itself says. An empty query is Recent then Bookmarks and **no files**: a file list
with nothing typed is the explorer. Files are the explorer's own filtered rows, under the same
three-character floor and deepening as its background walk lands. A pasted `kubiq://` is an answer
rather than a filter and collapses the list to one row naming where it goes; one naming a project
this catalogue does not hold says so and takes no click. **A pasted repository URL collapses it the
same way**, to a single Clone row whose Enter opens the clone modal on that URL rather than going
anywhere — one of the two rows in the list that carry an action instead of a destination, the
Search row being the other. There is
one command in it, **Open project…**: it shows while the query is a prefix of `open project`, and
Enter opens the project picker with the caret in its field. The row prints the chord, `⌘E`. There is no wider command catalogue.

**A link in rendered content is a destination.** A Markdown document's own relative links resolve
against the document, so `../src/app.rs#L200` opens that file at that line, and a target that pops
past the project root is not a link. A path may end in `:line` or `:line:col` instead of `#L12`, the
way a compiler or an agent writes one — `src/app.rs:42:7` opens that file at line 42, the column
dropped. **An absolute path**, bare or as `file:///…` (a `file:` URL naming another host is not a
link), opens in the editor too: under the project this window holds it in, as that project's file,
or as a guest tab when no project here holds it. `mailto` is handed to the operating system. **`http`
and `https` ask** *Open link*: *Default browser* hands the link to the operating system, *Kubiq
browser* (the primary, and Enter) opens it in the internal browser's tab on screen — or the system's,
with no project to hold a tab. Its *Remember for 1 hour* checkbox keeps the answer given with it
ticked, so the next hour's web links open there without asking — per window and only in memory, the
folder move's own reasoning. Anything else does nothing at all. The same handler is on the chat
transcript's rendered replies, on a task's rendered description and on an A2UI surface's Markdown
text, all resolved from the project root. **Terminal
output is never scanned for links** — reading a harness's screen is the thing Kubiq does not do.

**The window's body is a dock, and the user arranges it.** Everything between the chrome is a tree
of tabbed groups: dropping a tab in the middle of a group tabs it there, dropping it on a group's
edge makes a row or a column, a divider drags, and a group's zoom control fills the region with
whatever it is displaying and gives it back. The window fixes no arrangement — it draws the
titlebar, the rail, the dock and the status bar, and what is inside the dock is the user's answer.

**The window says which build it is.** A diagonal ribbon — a `kit::ribbon`
— lies across the bottom-left corner, over everything, reading `beta` when the
bundle's version is a released one — a `KUBIQ_VERSION` starting with `v` — and `alpha` otherwise, a
bare `cargo build`'s `dev` included. **Clicking the band swaps
the dock icon** for the yellow mark, and clicking it again puts the bundle's own icon back — which
is how two builds running side by side are told apart in the dock. macOS only, since nothing else
lets a running process change its icon, and the mark is compiled into the binary rather than read
from the bundle, so `just dev` has it too. Only the corner the band actually crosses takes the
click: the box around the diagonal takes none, or the ribbon would swallow every press in the
bottom-left of the window.

**Every area in the dock is a panel.** One per pane for the terminals, one per open file in IDE
mode, one per open document in KB mode (the same `OpenFile` a file panel draws, over a
knowledge-base source rather than the project — `wip/kb.md`), one per open chat tab — see the chat
document — and one each for the explorer, the log console — which is [`logs.md`](./logs.md) — the
outline, and the centre. A mode with side furniture of its own adds to that list: Git's four, the
knowledge base's documents explorer, the board's task (`PanelKind::Task`, the report or the form for
whatever the columns select) and the agents list (`PanelKind::AgentsExplorer`). Every mode can have the Kubiq agent
(`PanelKind::KubiqAgent`), which needs no project. The rail opens it, and it is closed in a mode until then (`D345`).

**Placement is a property of the kind of panel, not a special case.** The explorer sits in the left
or the right region and nowhere else, because an explorer squeezed into the bottom is a sixty-pixel
tree — and the board's task and the agents list answer the same class for the same reason. A terminal, the console, a chat tab and the outline may sit in any region at all — a chat
tab moves to any dockable region the same way a terminal already could. The centre panel takes the
centre. A panel
dropped where its class forbids is moved back to its home region on the same edit, so the drop reads
as refused rather than half-taken. A file takes the centre, like the centre panel: the open files
*are* the centre in IDE mode, so a file dragged to a border would leave nothing behind it — an open
KB document takes it the same way in KB mode.

**There is no top region.** The dock has a centre and three edges — left, right and bottom — so
"docked above the editor" is a split at the top of the centre rather than a region of its own.

**A panel with nothing to show is hidden, not removed.** It keeps its place in the tree and its tab
slot, and comes back where it was left. The explorer leaves with IDE mode; a chat tab is furniture on
every screen about a project except Agents — it is drawn with a project open in every mode but
Agents, Control and the sink — because the agents are how work gets done everywhere else and a
conversation about nothing is a fiction, and Agents draws no chat panel because the columns *are*
the conversation there; the board's task wants Tasks mode and a project, and the agents list wants
Agents mode and a project, the way the documents explorer wants KB's; a terminal is hidden while its project is not the one on screen, so its
harness goes on running and keeps its scrollback; a file panel is hidden while its tab is not one the
project on screen holds. The console is always drawn, and **the centre panel steps aside in IDE mode
for as long as a file is open** — the same machinery, which is what brings it back where it was left
when the last tab closes rather than rebuilding it somewhere else.

**A panel's own kind is the whole of whether its tab closes — the last one in a region included.**
A terminal, a file, a chat tab, the console, the search and the outline each close wherever they
sit, and emptying a region that way is a legal arrangement rather than a refused gesture: the region
collapses, and the switch brings it back with a fresh panel in it. Nothing is kept on screen for
being the only thing left.

**The titlebar's switches open and close the dock's edge regions**, and read the dock rather than a
flag beside it. A region the user empties — closing its last panel, or dragging it out to another
region — is closed the same way the switch would: the switch reads it as closed because it *is*
closed, not merely because it looks it. **All three switches are drawn in every rail mode**: every
mode has side furniture of its own now — the IDE's explorer and chat, Git's refs and changes, KB's
documents, the board's task, the agents list, Teams' chat — so a switch that was hidden would be a
region the user could not ask for. **The pane region never opens by default, in any mode** — `D94`. A mode or a project never arranged
before opens on the centre and its own explorer side alone: the IDE's, Git's, the knowledge base's
and the agents screen's left region, and Git's and Tasks' right region, come up with the mode
because they *are* how that screen is read — `mode_side_furniture` is what each one opens onto —
and every other edge, the bottom always and the right everywhere but Git and Tasks, stays shut until
it is asked for.
**A mode or a project switch is not that ask** (`D156`): it opens no region and adds no panel
beyond what the mode's own defaults or its saved blob already name, and a region a restore or a
switch leaves open with nothing in it is closed rather than filled — the same
`collapse_empty_regions` a user emptying a region by hand triggers. The one gesture that fills an
empty edge is **a click on that region's own titlebar switch**: `toggle_region` is the only place
this happens, and it answers with the mode's own side furniture where the mode has one — the bottom
starts a pane; the right in IDE, Git, Tasks, the knowledge base and Teams opens onto that mode's
chat, the changes panel, the task, or a fresh chat tab in turn — Teams names no furniture of its own
for the right (`mode_side_furniture`), so it falls into the same fresh-chat-tab default as the
knowledge base; the left opens onto that mode's explorer, Git's refs, the knowledge base's documents
or the agents list. Teams and Tasks have no left-hand furniture, so an empty left there is left as
the user made it. A
switch that gave the user a bar of nothing would not have answered what was asked. The left is
rarely genuinely empty in the modes that have furniture for it: the explorer panel is already in the
tree the moment IDE mode is entered, so opening a closed left reveals it rather than spawning
anything. **A switch fills nothing that is already on screen** — where the user has dragged that
furniture to the other edge there is nothing this side can show, and the switch leaves the
arrangement as it found it rather than opening a bar of nothing the dock would write down as the
user's own. A mode with no furniture for a side promised nothing there and keeps the empty edge the
user asked for, which is why Control's left stays open on a click and the IDE's does not.

**Tasks' right region opens onto the task alone, and the chat strip's `+` is what the user starting
or attaching an agent from there reaches for.** `mode_side_furniture` names no chat for Tasks — the
task is that region's answer — so the idle, unattached chat tab every project seeds never lands
beside it (`AppState::is_idle_chat` filters an idle chat out of a region that already holds
something and is not asking for one). The `+` still draws, on `is_chat_region`'s strength rather
than a chat panel's presence: see [chat's own document](chat.md) for the control's two-part rule.
Picking *New agent* or *Attach existing agent* there reveals a `Chat` tab beside the task the same
way `AppState::assign_task_to_agent` does — see the board section above.

**Window furniture travels only when it can be brought back.** Search, the console and help are the
window's rather than any one mode's, and a switch sweeps all three out so the incoming arrangement
is the only thing that puts them on screen (`D156`). Three narrowings make that rule honest. A
**window pointed at no project** sweeps nothing: nothing is written down for it, so nothing could
restore what a sweep took, and the console it lost would be lost for good. A switch the **window
made rather than the user** — a runner sending its pane to the IDE, the mode the window is in being
hidden — sweeps nothing either. And **help in follow mode is revealed, not merely left in the
tree**: the panel's whole contract is to keep up with the reader, so a mode whose arrangement has
that region shut has it opened for the page, which is the one thing a switch is allowed to open.
The `+` that opens another one sits at the right end of that region's tab strip, drawn in a
group that holds a terminal or the console, in the pane region even when it holds neither, and only
while a project is open — because a pane runs in a project's folder. Beside it is a chevron, drawn
whether or not a project is, which opens the menu of what else can be reached here: the shells this
machine has, and a row that puts the console on screen. A runnable tool is not one of its rows —
the titlebar's own play triangle and chevron are where a project's tools are reached. What the rows are and what a click does is
`feat-panes`'s. Past a divider, the titlebar offers search (a stub), then two shortcuts that need a
project the same reason the pane region's own `+` does: **New agent** (`IconName::Bot`) raises the
New agent form directly, with the `+` menu's first stage skipped. **It aims the start at no
surface at all**, and where the conversation lands is decided when it arrives, by
`AppState::reveal_agent_for_mode` — the same rule a row picked from the chevron beside it follows,
so *started* and *attached* land in the same place in the same mode. Aiming it at the chat strip in
IDE and Tasks is what it used to do, and that routed the answer through `open_chat_tab_now()`,
whose contract is *mint a new view*: one fresh tab per press, until the project had used up the
`CHATS_MAX` slot band and Start silently did nothing at all (`T-275`). **A narrow chevron is flush
against it**, half the width of a control and with no gap, so
the pair reads as one split button rather than two: it opens the **agents to attach** — every
live agent the *current rail mode* draws nowhere, so attaching it is what makes it visible
(`T-266`, `T-275`). **Read against the agent model, not the pane model**: an agent is not
necessarily a pane with a dock panel — one an agents-column tab or a chat tab draws is drawn by
that surface, never by the dock. **The list is `AppState::hidden_agents`, the very list *Attach
existing agent* offers** — one function, no second filter: the project's live agents
(`work.agents` narrowed to `AgentsView::live`) minus `AppState::shown_agents`, what the *current*
rail mode has a panel open for. **Shown is per mode, never a union**: every mode draws its own
0..N agent panels out of the one pool — in Agents mode the column tabs (the centre), in Control
nothing, in the sink its bench's own conversation (`AppState::sink_agent`), and in every other mode the attachments of the chat tabs the dock's tree holds
right now (a tab in a put-away region still counts). A tab open only in another mode's arrangement
is not in this tree, so with A1–A3 running and A2 docked in IDE, A3 in Tasks, IDE lists A1 and A3
and Tasks lists A1 and A2 (`state::chat::hidden_agents`). With nothing to attach the menu says so
in one disabled row, "No agents to attach".
Picking a row *reveals* the agent through `AppState::reveal_agent_for_mode` — in `RailMode::AGENTS`
exactly `reveal_agent`, front of its column or a column of its own; everywhere else a chat panel in
the dock, reusing a tab already attached to the agent or one attached to nothing before minting a
fresh one, and bringing a put-away right region back the way any other freshly attached chat does.
**A full slot band re-points the project's last chat tab** rather than giving up: `free_chat_slot`
hands out a fixed band of `CHATS_MAX`, and falling back to `reveal_agent` there put the
conversation in the agents columns, which nothing draws outside Agents mode — the gesture read as
doing nothing in exactly the modes this path exists to serve (`T-275`). A view is never the
workspace, so moving one costs nothing that was not already the user's to move, and what it was
looking at is one click away on that tab's own attach control. `reveal_agent` is left only for a
window with no chat tab to re-point at all. Nothing is respawned, and revealing never itself switches the rail mode: a row picked outside
Agents mode leaves the reader in whatever mode they were in, now showing the agent through a chat
tab there — the fix for `G387`, closed. A harness
started as a plain terminal pane rather than as a conversation
(*Start in terminal*) mints no `AgentId` at all, so it is invisible to that rule and keeps the
older, narrower one instead: a pane whose harness the host offers as an agent type, out of sight
the way `feat-panes`'s dock-visibility rule says — a tab's `Hide`, a rail mode that does not draw
it, a put-away region, or a sibling tab in front of it — reached through
`AppState::offscreen_panes` and revealed with `reattach_pane`. The two paths never double-list one
agent: such a pane carries no `AgentId`, and `PaneState` names none, so it is never also in
`work.agents`. With nothing hidden the menu says so in one disabled row rather than
opening empty. Then **New terminal**
(`IconName::SquareTerminal`) opens the bottom region if it is shut and
spawns exactly one pane, never two, whether the region was already open or had to be opened onto
panes still in it. Then the notification bell, feedback, help, and **Click for instant help**
(`KubiqIcon::TitlebarPointAt`, the ⇧F1 gesture given a control of its own, and a toggle: a second
click turns the mode off, its tooltip `ui::titlebar::INSTANT_HELP_TIP` says so) — help asks about
the screen you are standing on, this one waits for you to point at a part of it, so they are
neighbours. `ui::titlebar::control_icon` maps each button's `UiId` to the icon it draws, for the
onboarding that shows them.
Then the theme switch and **About** (`KubiqIcon::TitlebarAbout`, the Kubiq mark). **Settings** is the
strip's right-most control, pinned, with the overflow chevron flush against it as the fifth split
button in the row. The chevron is the More button of the right strip (`kit::ToolStrip`,
`ui/titlebar.rs`'s `app_strip`): its panel lists the controls the strip has no room for, a rule,
then the fixed rows of `ui::menus::overflow` — Explore the project in browser (needing a project),
Capture this window (needing a project and the capture switch on), Help, Click for instant help and
Show onboarding — each row left off whole rather than drawn disabled when its condition fails, in
that order. A fixed row that repeats a hidden control (Help) is drawn once. The open state is
`WorkbenchState::overflow_menu`, so Escape and `close_menu` close it.
**Remote hosts** has its own pair between add-a-project and the back/forward arrows, a rule on each
side (`Tier::Experimental`, so absent otherwise): a **Connect to a remote host** button
(`KubiqIcon::HostRemote`) and a chevron whose menu (`ext::ids::MENU_REMOTE`) holds *Remote hosts*, the
manager, *Configure drone mode…* (`D232`), the saved SSH profiles with the terminal toggle on (an `ssh` pane, as the new-pane menu offers; shown with a project open), and any block a second edition contributes — Studio's saved
RDP targets, for one. **Configure drone mode** is a modal (`ui/drone_modes.rs`, `Layer::DroneModes`,
Escape peels the form before the list) listing `HostSettings::drone_modes`: per mode an enabled tick,
the kind, the host's last `DroneModeStatus` (serving address and client count, or the failure with
*Restart*), the connect string with *Copy* and, for `http`, *Regenerate token*; *Edit* and *Remove*
per row, and an *Add* row of `HTTP` plus every kind an edition registered in `ext::drone`
(`DroneKindSpec`: a name, a default configuration and the declared fields — text, number, tick,
choice — the form draws for it). The `http` form takes a name, the bind as *This machine only
(127.0.0.1)* / *Local network (0.0.0.0)* / a custom address, the port, optional TLS certificate and
key paths and the tunnel allow-list, and warns that the token is the only protection when the bind
is not loopback and there is no TLS. Every change is a `SetSettings` on the host layer. While any
mode is serving, the Connect button carries a green dot (`theme::success`) pulsing on a two-second
period.
Both titlebar strips give way on a narrow window: the left strip (`project_strip`) moves what does
not fit into its own More panel, the `⌘K` field shrinks to 160px, and the two strips never overlap.
The overflow chevron lights while its own menu is open, the rule
every menu-raising control in this strip follows; the bell lights while its list is up, carries a
badge of what has not been read, and flashes when something arrives —
[`notifications.md`](./notifications.md) owns all of it. The overflow menu's **Show onboarding** restarts
the first-run walk, which [`onboarding.md`](./onboarding.md) owns.
Settings are interface-wide, so the overlay opens with no project.

**The network button's modal opens on a pick between two carriers**, a pair of pills reading `crate::state::remote::ConnectMode` — **Kubiq host**, a socket dial taking a pasted connection string
or an address and token typed separately, and **Drone over ssh**, a saved SSH profile plus a folder
on the far machine. Both share the same four steps — editing, connecting, connected and
failed-with-reason, `crate::state::remote::RemoteConnectStep` names them — and the same footer and
Connect button; only the body beneath the pills and what "ready" means differ. A saved **local-socket** drone (`RemoteCarrier::Unix`) reopens the same modal with no
pills: the socket path, read-only, and Connect. Pasting a whole `http://host:port?token=…` into the
socket carrier's address field splits it across both fields at
once, so the one string a running `kubiq --serve` printed is the only thing a user has to paste. The
ssh carrier lists the SSH profiles from the settings page (below) as pills of their own — connecting
is disabled until one is picked — a folder field the drone serves, empty meaning the login
directory, and a third pill row for the drone's own lifetime: **Attached** (dies with this `ssh`),
**Session** (detaches, survives a dropped link, not Kubiq quitting) or **Managed** (detaches for
good, until stopped from the Drones settings section, below). `Session` and `Managed` both launch
the drone with a `--listen … && exec … --attach …` line that *adopts* one already running on those
roots rather than starting a rival — reconnecting after a dropped link is a fresh instance of that
same line, on the same terms. `Connected` attaches the dialled host to the window's `Bus` as a `HostRef::Remote`,
labelled — for a fresh dial, by the address or the picked agent definition's name, or the saved host's own
name for a reconnect started from the Hosts settings section, below — what `Bus::remotes()` hands
back to the project picker's "Open remote project…" row (above) so a project can be opened on it. A
dial that succeeds is saved automatically, its carrier included, so it can be offered again after a
restart — the Remote section's saved hosts, below, is where that record is managed. A dial that fails, ssh included,
lands on the same `Failed` step and shows the reason verbatim — an unreachable host, a refused
handshake, or a drone that exited on the far machine all read here rather than the modal being stuck
on "Connecting" forever. **An `https` host with "Trust certificate" ticked is pinned to its key on
the first connect** (`D228`): any key is accepted once and recorded, and from then on only that key
passes. A different one is refused before the token is sent; the `Failed` step shows both SHA-256
fingerprints and a **Trust new key** action that pins the new key — only if the pin is still the
one refused — and dials again. A pinned host auto-reconnects (an unpinned trust-any host does not);
the loop dials with the pin it began with, and stops with the reason on the row when the key
changes, when the pin changes under it, or when the pin is gone — only **Reconnect now** may take a
key on first use. The Remote hosts manager notes the pin's head on the row and offers **Forget
key**; a saved host whose address is edited, or whose "Trust certificate" is unticked, loses its
pin. **A first connect to a machine with no drone deploys one and says so as it
goes**: the far `PATH` is tried first, and only a shell answering "not found" sends Kubiq round the
four steps the `Connecting` line names in turn — checking what was uploaded before, asking what
machine it is, verifying the drone built for it, uploading it. A machine this build has no
cross-built binary for stops there, naming the triple and `just drone-build`, which is what a tree
with an empty manifest says every time. The transport underneath the modal — `crates/kubiq/src/app/remote_connect.rs`'s
socket dial, and `crates/kubiq/src/app/ssh_connect.rs`'s `ssh` child process, each ending in the same
pump threads — is [`../tech/architecture.md`](../tech/architecture.md)'s to describe, not this
document's.

**A Check control sits under the ssh carrier's profile picker**, answering a question neither of
the modal's own moves can: is this host reachable at all, and does it already have a drone on its
`PATH` — without listing what that drone is running (which needs one already dialled) or dialling
and deploying one (which the Connect button already does, at the cost of a real attempt). Three
outcomes land, not two: unreachable or unauthenticated shows the connect failure's own sentence in
`theme::danger`; reachable with nothing installed shows in `theme::warning` — a useful middle
answer, not an error, since the Connect button can still deploy one from here; reachable with a
drone shows its version, its triple and the round-trip time in `theme::success`.
`crate::ui::host_check_line` renders that one line wherever this document names Check — here, and
in the Remote settings section's drones block below.

**The saved-hosts block of the application settings' Remote section (Remotes tab) is where a window says which host an unaddressed message
reaches, and where a saved host is managed.** A dropdown lists `Local` first, always attached; then
every remote this window has dialled, each read as attached; then every saved host with no live
connection of its own, read as not attached or, if the last reconnect from this list failed to
reach it, failed — a saved host reached over a live connection is folded into that attached row
rather than drawn a second time. Picking `Local` or an attached remote calls `Bus::set_active` and
nothing else: **switching the active host does not move a pane or a project the window has open** —
each stays routed to the host that owns it, exactly as `D81` has every unaddressed message resolve
against whichever host `active` names. Picking a saved-but-unattached or failed row instead raises
the same connect modal described above, address prefilled and the token left blank — a token is
never kept, so a reconnect always asks for it again. Below the dropdown, a "Saved hosts" list shows
every remembered host with a per-entry **Forget** icon action, which drops the record and nothing else — a live
connection under that address, if this window still has one, is untouched. Each row carries a chip
saying which of attached, saved and last-attempt-failed it is, and an attached row gains a
**Disconnect** beside Forget: it closes every pane that host was running and drops the socket while
leaving the record, where Forget drops the record and leaves the connection — a host can be either
without being the other. A socket that fails on its own runs the same teardown and marks the address
as a failed attempt; a Disconnect does not, because nothing about the host went wrong.
**A saved host is named
after the address it was first reached at, and renaming is not offered** — only forgetting;
[`../backlog.md`](../backlog.md) (`G169`) names both that and the always-blank token as the gaps
this section leaves open.

**A remote's projects sit in the same list as the local machine's.** Attaching a host asks it for
its catalogue, and its answer adds its projects to the picker beside the ones already there rather
than replacing them — each row is opened, closed and worked in exactly as a local one is, and
nothing on it says which machine it lives on. Losing that host takes its projects out of the list
again, along with its panes. What a new pane's menus offer stays the local machine's whichever host
is active (`G188`).

**How much of a project Kubiq indexes is a setting, per project, with an application-wide
default.** Application settings' Search section offers three levels — Off, Full text, and Full text
+ symbols — and a project's own settings dialog offers the same three plus a Default row that
returns it to whichever the application says. The levels are cumulative: Full text + symbols is
Full text plus a record of what each file defines, not an alternative to it. Off walks every file
on every query, which is what content search did before an index existed; the other two read only
the files that could match. The default is Full text.

A change takes effect at once rather than at the next open: turning indexing off frees the disk
while the dialog is still up, and turning it on starts a build in the background. **The filesystem
watch runs at every level, Off included** — what a level decides is what Kubiq keeps, not what it
notices — so a project that is not indexed still refreshes its explorer and its Git state. Nothing
is written into the project's own folder at any level.

**What the board calls a mission is a word, not a fixed label, on the same application-wide-default-
with-a-per-project-override shape the indexing level takes.** Application settings' new Board
section offers one field, seeded "Mission" — *mission*, *epic*, *user story*, whatever the team
calls a task allowed to have children and to carry a plan — and a project's own Tasks tab offers a
Default pill naming that word and a Custom pill that reveals a field of the project's own. A change
takes effect at once: the board's mission chips, its task panel and its settings row all read the
resolved word the moment it is typed, with no restart and no per-window drift.

**The browser button starts the web-export server and opens the project in it.** Drawn only with a
project open, it starts the local, on-demand `tiny_http` server on first use (or reuses it if
already running), registers the active project under a slug, and opens the returned URL in the
system's default browser. The server stays up for the process's life once started; a failure to
bind or spawn is logged and the next click tries a fresh start — there is no stop control and no
retry loop. It serves markdown rendered to HTML and other source files as syntax-highlighted code
(highlighted client-side, via a CDN-loaded highlight.js — there is no server-side highlighter here),
read-only, over `127.0.0.1` only. See `D55` for why this lives in the interface rather than the host.
Its palette is Kubiq's own — `style.css`'s custom properties are transcribed from
`crates/kubiq/src/theme.rs`'s `light()`/`dark()`, not a separate design.

**The page itself has two search affordances, both browser-side.** The sidebar's filter matches
names already in the DOM, live as it is typed, and its "docs only" toggle beside it (same row as
the title/filename toggle, both persisted per-browser) hides everything but `.md`/`.markdown` rows
— the same rule the server uses to classify a file. A second, separate box in the header searches
file *contents*: Enter hits a `GET /<slug>/_search?q=` route that walks the project the nav tree
already walks (so `.gitignore` still applies), does a plain case-insensitive substring scan over
doc and known source files, and returns matches as a dropdown of file/line hits. Clicking one opens
that file with its in-page find already run — see below. The scan is capped — 200 files, 20 lines
per file — and says so (`truncated`) rather than pretending a stopped scan was a complete one.
Deliberately no regex and no ranking: this module keeps zero dependency on `kubiq-host`, so it
doesn't reach for the ripgrep machinery `crates/kubiq-host/src/search/` already has for the in-app
project search.

**Every file the server can classify gets one of four views**, decided in `routes.rs`'s `serve_path`
by extension first and, only when that's not enough, by a bounded read of the file itself. A `.md`
or a known source extension renders as text — markdown to HTML, source as highlighted code — full
width, with a toolbar: Copy (fetches the file's own `?raw=1` and writes it to the clipboard),
Download (a plain link; the `?raw=1&dl=1` response carries a `Content-Disposition: attachment`
header, so this is a real save, not a re-render), and Find, an in-page search over the rendered
content that wraps matches in `<mark>` with a count and next/prev — the same box a content-search
result opens pre-filled with its query, via `?q=` on the destination URL. A recognised image, video
or PDF embeds inline (`<img>`/`<video>`/`<iframe>`, still pointed at its own `?raw=1`) with only a
Download button — nothing to copy or find in a picture. Everything else is sized first: past 256
KiB an unrecognised extension is never read at all, only its name and size are shown beside a
Download button; at or under that ceiling the file is read once and sniffed (valid UTF-8, no NUL
byte) — text-shaped, it renders exactly like a known source file; not sure, it stays a size-and-
Download card with an added "Show text" button that force-renders it client-side, cheap because the
sniff ceiling already bounded the fetch. No file is ever downloaded by just visiting its page.

**Navigating around the page is a single-page app over a server that still answers every URL on
its own.** Clicking a same-site content link — the sidebar, a directory listing, a search result,
the project link — is intercepted, fetched, and swapped into `.app-main`/`.app-toc` via
`history.pushState`, so the theme and scroll position never flash between pages; the browser's
back/forward buttons do the same swap on `popstate`. A same-page anchor (a bullet-point table of
contents, a footnote back-reference) is deliberately left alone to scroll natively rather than
being swapped for a copy of the page it's already on. None of this is load-bearing: a pasted link,
a hard refresh, or the router simply failing to fetch all fall through to a normal request, which
the server renders in full exactly as it always did — the SPA layer is progressive enhancement, not
the only way to reach a page. A theme flash on a full load is separately prevented by a small
blocking script at the top of `<head>` that sets `data-theme` from `localStorage` before the
stylesheet paints, ahead of `script.js`'s own `DOMContentLoaded` handler.

**The capture button photographs this window into a dirty untitled tab.** It wears
`IconName::Frame`, carries the tooltip every icon-only control in the cluster does, and is drawn
only with a project open and where the capture is offered — the Appearance switch is on, and the
build is not on GPUI Fast (`G684`).
`⌘⇧2` / `⌃⇧2` is the same act from the keyboard, and the switch removes the button, the tooltip and
the keystroke together. The window draws its own last frame again, offscreen, at device pixels —
no screen-recording consent is asked, and nothing over the window (another application, a
notification) is in the picture. A translucent window background is flattened onto the theme's
window background. The picture is encoded PNG and opened as `capture-{n}.png` — the same tab an
image on the clipboard opens, dirty from the start. A web page shown in the window is a native
view the frame does not contain: on macOS each one is snapshotted and pasted over its place; on
Windows a window showing one is captured by the operating system instead (`G483`). The operating
system's capture is also what a failed render falls back to: one frame off the window's display,
cropped to the window, with the platform's consent prompt (macOS, Wayland) on first use. Nothing
crosses the bus.

**The balloon beside the bell opens the feedback modal at once, with no picture.** Nothing is
captured on open, so opening it asks the platform for nothing. The modal carries a title, a Type dropdown (Bug, Feature, Eco feature), a description, a
Screenshot section, and Send. The section has **Take screenshot**, offered where `capture_offered()`
is true: it hides the modal (title, type and description are kept), waits for a frame without it
plus a short settle, photographs the window exactly as the capture button does, and restores the
modal with the picture attached; if
the capture fails or permission is denied the modal returns with no picture and an inline note.
**Paste image** (and Cmd/Ctrl+V while the modal is up and focus is not in one of its text inputs)
attaches the clipboard's image, re-encoded as PNG when it is another format, or notes that the
clipboard has no image. The preview carries a ✕ that removes the picture, and an **Edit** that opens the image editor
(the toolbar and canvas of an image tab) in a dialog over the modal, on the attached PNG: **Apply**
replaces the picture with the edited PNG, **Cancel** or Escape discards the edit — Escape peels the
dialog (`Layer::FeedbackEdit`) before the modal — and the rest of the form is untouched. Send is dimmed while the
title is blank, while a report is already in flight, and while no feedback destination resolves —
none compiled in and none set under Settings → Feedback — the sentence under the button says which
of the three. A change on that page re-enables or dims Send live, without a restart. A report without a
picture is valid. A report that lands turns the footer into a receipt, with an Open link when the
destination returned one. The balloon is drawn always, project or none, because it says something
about Kubiq itself rather than about a project.

**The mark beside the balloon opens About Kubiq**, a fixed-size modal (`ABOUT_WIDTH` by
`ABOUT_HEIGHT`, so switching tabs never resizes it) with a `kit::tab_strip` of three tabs, drawn
always, project or none. **About** holds the logo, the name, the running version with the channel
this build follows, links to the website (`version::SITE`, `https://kubiq.app`) and the source
repository (`version::REPO`, `https://github.com/kubiq-studio/kubiq`) — `KUBIQ_SITE` and `KUBIQ_REPO` replace
them at build time — and the updater's status line with the available release and its notes link.
*Check for updates* sends `CheckForUpdates`; *Update* shows only while a release is available or
ready and takes the same road as the Updates section (`AppState::take_update`): it downloads, then
offers *Restart and update*, or *Open download page* where the host can only link it. **Releases**
asks the host `QueryReleases` on open and on *Refresh*, and lists each channel — Stable, Beta,
Nightly — with its newest release for this platform, the date it was published and its notes link,
or the sentence for a channel that could not be read or has nothing published; the channel this
build was compiled for is marked, and a *Follow* / *Following* pill per channel sets the update
channel exactly as the Updates section does. **Open source** lists every third-party package the
build is made of from `assets/third-party.json` (written by `just licenses`, baked into the binary),
as a virtualised list: name and version (a click opens the repository or homepage), the licence
expression (a click opens the package's licence file, else the SPDX page) and the attribution — the
copyright line, else the authors. Where a licence asks Kubiq to ship its text (`elkrs`, `D294`), a
click on the licence shows a notice and the full text in place of the list, with **Back** and
**Source code**. Escape closes it before the feedback modal.

**The wrench beside settings opens Tools**, a page overlay on settings' own terms —
`SETTINGS_WIDTH` by `SETTINGS_HEIGHT` and `kit::settings_split`, so switching sections never resizes
it — drawn always, project or none, peeled by Escape one rung above About (`Layer::Devtools`).
Nine sections, every computed value with a copy button: **Smart** (the default) is one field to
paste into or drop a file on, which says what the text looks like — a JWT, a UUID, a hex digest of
a known length, a Unix timestamp in seconds or milliseconds, a written date, a URL with or without
`%XX` escapes, URL-encoded text, JSON, Base64 that decodes to readable text — and offers each as a
chip that opens its section with the text already in it; a paste or drop with exactly one match
opens it without the click, typing never does. On open the dialog also reads the clipboard and,
when its text is one of those, offers it in a strip ("Clipboard looks like a JWT — open in the JWT
decoder"); **Analyse clipboard automatically** switches that off, persisted as
`UiSettings::devtools_clipboard` (on by default). **Base64** encodes (standard padded, or URL-safe
unpadded) and decodes either alphabet with or without padding; **JWT** shows header and payload as
pretty JSON and `iat`/`nbf`/`exp` as dates with an expired / not-yet / within-window verdict, and
says the signature is not verified; **Date & time** reads seconds, milliseconds, micro- and
nanoseconds by magnitude, RFC 3339, RFC 2822 and common written forms (a zone-less one in local
time) and writes every shape back out, with *Now*; **URL** percent-encodes a component or a whole
URL and decodes, optionally reading `+` as a space; **Hash** shows MD5, SHA-1, SHA-256, SHA-384 and
SHA-512 at once and marks the one a pasted digest matches; **UUID** generates v4, v7, v1 (random
node) or v5 (namespace and name), up to a hundred, in either case with or without hyphens, and
inspects a pasted one; **Lorem ipsum** writes paragraphs, sentences or words; **Diff** takes two
texts — pasted, dropped, or loaded through the platform's chooser — and draws their line diff
through the same `ui::viewer::diff` renderer a file's Git change uses, unified or side by side. The
arithmetic is pure and lives in `crates/kubiq/src/devtools/` (named so because "tools" is already the
runnable-tools catalogue); a dropped or chosen file is read through the same guest-file reader a file
dropped on the editor uses, since such a path is by construction on the window's machine — no
message crosses to the host for any of it.

**Application settings is a page overlay, not a one-question modal.** It is `SETTINGS_WIDTH` by
`SETTINGS_HEIGHT`, clamped to the viewport, with a left nav and a body that both scroll —
`kit::settings_split`, the one component the project dialog draws too; switching
sections does not resize the panel. The corner grip does, for both settings dialogs at once, and the
size is remembered. A double click on the grip puts the design size back. Toggles persist as they are flipped — there is no Save. Opening
it dismisses project settings, and the reverse.

**The nav is a container, and a section is a registration in it** (`D180`). Its label, its icon, its
body and whatever it asks the host for on arrival are fields on one `SettingsSectionSpec`, shared
with the project settings dialog's own nav; the container owns the panel, the nav and the body's
scroll, and a section owns only what is inside it. The order is by declared group — interface,
agents, connectivity, system — and never by an integer a section carries.

**Both navs open with a search box, and a section is found by its keywords.** Every spec declares
`keywords` — other names for it and words from what it says — and the box keeps the rows whose
label or any keyword contains the query, case-insensitively (`SettingsSectionSpec::matches`); an
empty query lists everything and no match says so in the nav. The text is
`SettingsState::filter` (`project_filter` for the project dialog), fed by the window's
`settings_search` / `project_settings_search` fields and kept across opens, since the box still
shows it. The kitchen sink's fixture copy of the project dialog has no box.

**A section carries a `Tier`, and the Experimental section's two switches decide which tiers are
offered** (`UiSettings::experimental`, `UiSettings::dev_settings`, both off by default and off for a
blob that predates them). A section of a tier switched off is not in the nav, is not drawn when the
nav stands on it, and `set_settings_nav()` / `set_sink_project_nav()` refuse to move to it. The
same answer — `AppState::offers(Tier)` — is what a rail predicate or a menu block asks, base or
second edition. **Off hides the ways in, never what is running**: an attached host or a serving drone
keeps going.

- *Enable experimental settings* (`Tier::Experimental`): **Connectors** here, and in **Remote**
  every block but the SSH profiles (saved hosts, drones, Host mode, the drone list URL — a block
  carries its own tier, `ext::remote`), **Remote** in the project dialog, the remote menu's *Remote hosts* and the titlebar's *Connect to a
  remote host* button, the new-project menu's and project picker's *Open remote project…*, and
  `open_remote_manager()` / `open_remote_connect()` / `open_remote_project_picker()` themselves.
  The **SSH profiles** block stays stable, and with it the Remote section: a database
  connection's tunnel dials them too.
- *Enable dev settings* (`Tier::Dev`): the **Sink** rail mode (`Availability::When`), the built-in
  examples in the library and the settings of spaces, the
  **Extensions demo** section and the demo rail mode it gates. Switching a tier off with the window
  in a mode that leaves the rail moves the window to the first mode still on it.

These sections ship: **Appearance** (the rail's common-mode tiles, app-wide, below; the palette
family as one pill per family — labelled by the member whose ground is in use, so picking one keeps
the ground; the ground itself, the same flip the titlebar offers, within the family; the accent as a
row of swatches, the palette's own first and then the six the build ships, each named on its
hover; **Text brightness**, four pills — `Faint`, `Muted`, `Primary`, `Strong`, the markdown
reading options' own shades, `Primary` the palette as written — that move every text token
brighter or dimmer together (remembered per ground — `InterfacePrefs.text_brightness` for dark, `text_brightness_light` for
light, absent meaning the same as dark — so the titlebar's flip restores that ground's level; the
status bar's size popover carries the same pills); then **Themes**, the themes the user authored as pills beside the built-ins, each with an
edit affordance, and **New theme…** — followed by
whether the rail carries the open-project badges, whether
the titlebar's capture control and its keystroke are offered at all, and whether a conversation
footer draws a second ring comparing cached tokens to the total — off by default), **Size** (the
same preset pills, `ui_scale` slider and `text_ratio` slider the status bar's size popover draws,
built from the one shared `crates/kubiq/src/ui/size.rs`; the saved-preset list, with Rename and
Delete beside each user-saved preset and neither offered on a built-in nobody has saved over; a
trim pill ladder each for **Chrome text**, **Conversation text** and **Content text**; and Reset,
which returns both sliders to 1.0 and leaves the three trims alone), **File
explorer** (whether a
single click opens a preview tab, and the two folders a clone lands in — the default project folder
and the ephemeral folder, each with a chooser and a clear button, and each showing the host's own
default as a placeholder rather than a path the interface invented), **Editor** (whether a new markdown file opens in preview or
source), **Harnesses** (every harness the
host offers, with its command, then the accounts registered here), **Agent definitions** (the saved setups, a
record list whose bar carries `Add agent definition`; one renderer, `ui/agent_definitions.rs`, draws it for the application and for a project), **Skills** and **MCP servers** (the catalog an agent definition ticks from), **Isolation** (whether an
agent is confined, whose home it runs in, and the directories it may reach beyond its policy),
**Policies** (the sandbox policies an agent may be confined under, each with its origin and a Default
checkbox, and New, Edit, Clone, Delete and Import from a git URL and ref),
**Search** (what every project's search skips, and what a project is indexed to), **HTTP publish**
(the live publishes grouped by project in a record list, a row for each folder with its URL and bind address, and
the icon buttons Open — through the browser question — and Stop publish, which asks in place, with the network address on an open bind; a publish also stops when its project closes, the window closes or the project is forgotten; an empty list says so),
**Connectors**
(the named identities at each provider, and the registrations a flow picks from), **Remote** (one
section, three tabs drawn with the kit's `tab_strip`, each the column of blocks the remote-block
container (`ext::remote`, `Contributions::remote_blocks`) holds for it; the former Hosts, SSH
profiles and Drones sections' names stay its search keywords. **Remotes**: the saved hosts a
window may attach to; the **SSH profiles** (the named SSH targets a host connection can dial, each
with its address, port and user and one of four ways to authenticate — an agent, a key file, a
password or a `~/.ssh/config` alias — and a key's passphrase or a password filed at this machine's
own credential store rather than in the settings file; edited, and deleted, on a drill-in page —
the pattern below), each row carrying its feature checkboxes:
*Terminal* (`terminal_enabled` — offered as an `ssh` pane), *Remote drone* (`SshFeatures::drone`,
on by default — offered in the connect modal's SSH list) and *Persistent* (`SshFeatures::persistent`
— the terminal attaches a `tmux`/`screen` session named after the profile, and picking the profile
in the connect modal moves an Attached lifetime to Session with the profile's *timeout*,
`linger_secs`); the **Drones** (per saved ssh-carrier host, what `kubiq-drone --list` reports is
running there — uptime, pane count, version, linger and the roots served — with a Check beside
Refresh that asks only whether the host is reachable and a drone already on its `PATH`, drawn the
same one line the connect modal's own Check does, above; a Refresh that shells to `ssh` again and a
Stop, danger-confirmed because it kills every pane the drone holds; a version differing from this
build's own is flagged with the one remedy the design names: stop, redeploy, reattach), then any
connection type an edition registers. **Host mode**: the drone modes this desktop serves — the
*Configure drone mode* dialog's own rows and form, as a list page and a drill-in editor
(`ui::drone_modes::list_page` / `detail`; the dialog the remote menu raises is unchanged).
**Settings**: the *Drone list URL* (`HostSettings::drone_list_url`), stored and not yet fetched),
**Assistance** (which backend
writes the short lines Kubiq
would otherwise invent mechanically, what that backend reports about itself, whether a conversation
names itself from its opening exchange, and the API providers
configured here — each with its key typed once, its models picked from what the provider lists, and
a test that streams a real answer back), **Tools** (the runnable tools
every project inherits, edited at machine scope),
**Command line** (the `kubiq`
command on the shell's `PATH`), **Feedback** (where the feedback modal posts: the effective
intake URL and key, each badged *compiled* or *override*, the key shown only as its first twelve
characters; a URL field that commits on Enter or blur with a "Saved" status, a key edited through
`kit::secret_row` (read state "Set" or "Not set", **Change…**, **Clear** with an inline confirm, a masked field
with Cancel and Save), and **Test**, whose result — connected and the key's name, or the error —
is a `status_line` under the row; a note says so when no destination is configured at all. The URL
is kept in the host settings, the key in the system keychain, and the key never reaches the
window — see the feedback family in the transport contract. The URL override is read once, when
the host starts; a changed URL takes effect through the page's Save, which updates the running
host, and a hand edit of the settings file is picked up at the next start), **Updates** (the running version, the channel — Stable, Beta or
Nightly — two switches for checking and for downloading on its own, one status line and the
buttons that status allows: *Check now*, *Download*, *Restart and install*, *Install on quit*, and
*Open download page* where the host can only link it, *Release notes* beside any; the host does the
work and every control is a `Message` to it, a build that cannot update says why and leaves them dim.
*Restart and install* sends `ApplyUpdate { relaunch: true }` and quits through `cx.quit()`, after the
same unsaved-files-and-running-agents question the quit confirm asks
(`FileDialog::RestartForUpdate`); the answer is `UpdateState`, kept on
`WorkbenchState::updates`, asked at boot; the About modal's first tab is a second surface over the
same state, and its Releases tab lists what every channel publishes), **Shell integration** on Windows only (*Open in Kubiq* on
Explorer's right-click menu), and **Extensions demo** — the kitchen sink's own contribution
(`X11`, `D186`), registered through `ext::settings::register` with nothing in this list's own
module touched to add it, and the switch that gates the rail's own demo mode below — then
**Experimental**, last in System, with the two tier switches above; stable itself, so the way back
on is never hidden. The kitchen
sink still draws the larger
fixture nav; that page is how the furniture is looked at, not how the application is configured.
Its `style` page draws every settings primitive and its `settings` page draws one record section
and one draft form from list to discard prompt.
**Spaces** is in the System group too, and the project dialog has a page with the same name: which
spaces run and what they may use, see [`workbench-spaces.md`](workbench-spaces.md).

**Every settings page follows one set of rules.** They apply to application settings, project
settings and every section an edition registers. The Remote section is the reference
implementation, and its furniture is in `ui/kit/settings.rs`. The record of its design is
[`inbox/completed/settings-ux.md`](../inbox/completed/settings-ux.md).

- **One shell.** Both dialogs share the header, the size rule, the nav and the close. The header
  names the dialog. The project dialog also names the project and its elided path. The close is an
  icon with the tooltip "Close (Esc)". The nav search is pinned above the nav scroller, in the
  `search` slot of `settings_split`. The nav may show group labels. Every nav icon is distinct. A
  disabled nav row has a tooltip that gives the reason. A nav row shows no count. When a section
  opens, its nav row scrolls into view.
- **Size.** The supported minimum window is 1024×640. The dialog is min(820×scale, viewport −
  margin) wide and min(560×scale, viewport − margin) high. The `detail_page` and every pinned bar
  follow the clamped height. Below a breakpoint the nav narrows from 210 to 180. The body never
  scrolls horizontally.
- **Section anatomy.** A pinned section bar (`kit::section_bar`) is at the top of the body. It
  holds the title, an optional count, an optional `tab_strip`, an optional filter field, and the
  section's one primary action at the right. The body scrolls under it. A note has at most two
  short sentences. Longer rationale goes to a `label_hint` tooltip or to the documents.
- **Tabs.** A section whose peer groups a person visits one at a time puts a `tab_strip` in the
  section bar: Remote (Remotes / Host mode / Settings), Harnesses (Configured / Registry), Connectors (Connections / Certificates / App registrations). The tab is kept on the
  settings state. Policies stays one list with group labels and a filter. Content read together
  stays one column of `heading`-led groups. The tabs hide while a detail page is open, because the
  breadcrumb names the tab and Back returns to it.

**A setting saves in one of two ways, and a page never mixes them for one value.**

| Model | Applies to | Saves |
|---|---|---|
| Immediate | A check box, a choice group, a picker | On change |
| Immediate, committed | A plain text setting | On Enter or blur, with a transient "Saved" status under the row, or an error status when the value is not valid |
| Draft | Anything edited in a form: a record editor, the project's General identity, a project provider and its copy settings, the project's Remote | On Save, in a `detail_page` with a pinned `detail_footer` |
| Secret | A key, a token or a password edited on its own | On Save. The row shows only "Set" or "Not set", with "Change…" and "Clear". "Change…" opens a masked field with Cancel and Save. Clear confirms inline |

A secret never commits on blur and is never shown. A password that belongs to a record (a database
connection) is a field of that record's editor and saves with its footer.

The draft footer has Delete at the left, with an inline confirm, and Cancel and Save at the right.
Save is disabled until the form is ready, and its tooltip gives the reason. Leaving a changed draft
asks "Discard unsaved changes?" inline. Back, Escape, a nav switch, the close and an outside click
all ask. The editor's values are snapshotted when it opens (`AppState::detail_begin`) and compared
on leave (`detail_may_leave`). Escape on a drill-in runs the page's own Back (`kit::detail_back`),
which is kept per window. A second Escape keeps editing. A drill-in page draws its section's
refusal banner under the discard question (`kit::detail_banners`), so a refusal that lands while
the page is open is seen. A "Saved" notice is a field notice, so it never replaces a refusal in the
section's banner. An in-place row question (`row_confirm`) goes with its page: a nav switch, a
close or a dialog opened on another project clears it. The project dialog has no dialog-wide
footer. In create mode, General is a draft form whose footer button is **Create project**. Every
other section shows the `requires_record` empty state, "Create the project first.", with a button
that opens General.

**A settings page that manages records is a list page with a drill-in editor.**

- **List page.** A `record_list` is a `list_header` over `list_row`s. The header holds the title,
  the count, the primary Add at the right, and a filter field when the list can exceed about seven
  rows. A row is one line, `SETTINGS_LIST_ROW` high: an elided name and detail, status chips, then
  the verbs as icon-only `row_action`s. What does not fit the line (a feature line of
  `check_label`s, a test verdict) sits under the row. A one-click switch with no other input is an
  inline `check_label`.
- **Drill-in editor.** Add or Edit replaces the tab's content with a `detail_page`: Back, a
  breadcrumb (`Remotes › build box`), the form in `form_group`s, a body that scrolls, and the
  pinned footer. An editor is never inline in a list and never a modal over the settings dialog. A
  registry browse or an import is a drill-in page too.
- **Delete.** Delete lives in the editor footer. A row with no editor (a skill folder, an exclude,
  a grant) keeps a Delete on the row, and the row confirms it in place with `inline_confirm`.
  Every destructive verb confirms in place: Unbind, Clear history, Reset profile, Forget host,
  Remove source.
- **Extending it.** A Remote block declares `detail` beside `render` (`ext::remote`). While one
  answers `Some`, the section draws that alone. An edition's targets use exactly this seam.

**Controls follow the shape of the choice.**

| Choice | Control |
|---|---|
| A boolean | `check_box` in a `setting_row`. There is no switch control. |
| Two states with their own names, or three states | `choice_group` (Pull only / Two-way; The remote wins / Kubiq wins; Close / Keep on error / Keep open) |
| A closed set of two to five named options | `choice_group`, segmented, wrapping |
| An open or growing set, or more than about seven options | `Picker` or `MultiPicker`. The search turns on above eight options. |
| A small closed multi-select set | `toggle_pill`s or `check_label`s |
| Selecting rows in a list | `check_label` |

A control never cycles through options it hides.

**Buttons.** A row verb or a small tool is an icon-only button, and it always has a tooltip. An
action in a bar or a footer is a text button: Add…, Save, Cancel, Test, Connect, Install. A view
has at most one primary button. A disabled button stays visible and is drawn disabled. Its tooltip
gives the reason.

**Feedback goes where its scope is.**

| Scope | Primitive | Placement |
|---|---|---|
| A row or field result: a test verdict, a validation, "Saved" | `kit::status_line(kind, text)` | Directly under the row or field, wrapping |
| A section error | `kit::banner(kind, text, dismiss)` | Under the section bar. Each section keeps its own state. |
| A fire-and-forget result: Cleared history, Profile reset, Copied | `kit::toast` | Window toast |
| Waiting | `kit::loading` | Where the result will appear |

**Messages.** An error says what failed and on what:
`Move failed: <reason>. Your data did not move.` A note says what the setting does, in at most two
sentences. A note names no internal id (`A7`, `Gnn`, `Dnn`) and gives no design rationale. A
pointer to another section is a button that opens it, and it uses the section's nav label. A state
that repeats uses one shared string.

**Overflow.** Every name, id, path, URL, command, pattern and error is drawn through `kit::elided`,
with the full text in the tooltip, or wraps under the row. Nothing long sits in a `flex_none`
cell. In a row, the verbs column is `flex_none` and the text column is `min_w(0)` and `flex_1`, so
a chip never covers a verb. A text field fills its column up to a maximum width. Only a short code
gets a fixed width. A pill row wraps.

**A section is checked against screenshots.** `just ux-shots --only <section> --size 1440x900
--size 1024x640` draws it against the fixture. The kitchen sink draws every settings primitive.

**The theme editor is a modal over that page, not more rows in it.** Appearance is a fixed panel
with a nav down its left, so a token list beside a colour picker above a live specimen does not fit
in what is left; the editor is a `kit::modal_sized` at `THEME_EDITOR_WIDTH` by
`THEME_EDITOR_HEIGHT`, raised by **New theme…** and by a theme pill's edit affordance, painted at
the window root, and peeled by Escape one rung above the settings page. Its left column is the
editable set grouped as `theme.rs` groups it — Grounds, Ink, Borders, Accent — with a dot on every
token the author has written and no dot on the ones inherited from the fork; its right is
`kit::colour_picker`, the same control project settings uses, with **Inherit from the base** under
it for a token being given back. Under both is the style reference's own token strip, so what an
author is shown is what the window is painting. **Editing a theme wears it**: there is no draft and
no Save, the change is in force and written down as it is made, which is also why a theme is edited
in the palette it *is* rather than against somebody else's ground. Naming is `kit::prompt_modal`,
raised for **New theme…** and for Rename alike. Delete sits in the editor's footer, and a theme
deleted while it is worn falls back to the palette it forked rather than leaving the window naming
something that no longer exists. Nothing here imports or exports a theme file, follows the system
appearance, or is per project — a theme is a property of the person, like every other appearance
value (`D151`, `D152`).

**The Harnesses section is one list of entries (`D300`).** An entry is a harness and a name. The
**default** entry has no name and runs on the user's own configuration, as in a terminal. A
**named** entry has a configuration and a sign-in of its own (`D194`). One harness has at most one
default entry and any number of named ones. `WorkbenchState::harness_entries` is the list: for each
harness its default entry, then its named ones. A harness has a default entry when it is installed
or has a command of its own. A second tab, **Registry**, holds the ACP registry.

**Unload after** stands under the list (`ui::settings::idle_unload`). It is one choice for every
harness: Never, 15 minutes, 1 hour, 4 hours or 1 day. It writes `HostSettings.unload_idle_minutes`.
A time that the list does not have, set by hand in the file, leaves no option selected.
[`sessions-and-workspaces.md`](./sessions-and-workspaces.md) has the rule for what is idle.

**Every row has the same commands, in the same order, each one an icon with a tooltip**
(`ui::settings::harness_verbs`):

| Command | What it does |
|---|---|
| Refresh | Reads the harness, the sign-in and the plan again, together. The icon is a spinner until both answer |
| Sign in, Sign in again | Runs the harness's own login. On the default entry it acts on the user's own configuration |
| Sign out | Asks in place first. On the default entry the question says that the terminal is signed out too |
| Hide, Show | Takes the entry out of the agent dialogs, or puts it back |
| Edit | Opens the entry's page |

A command that cannot run is drawn disabled, with the reason in its tooltip. The default entry of a
harness with no sign-out command (`AgentTypeInfo::native_logout`) is such a case. The chips say what
the entry is: `Default`, `Hidden`, and one of `Signed in`, `Expired`, `Not signed in` or
`Not verified`. `Not verified` is the default entry whose files name no login: it can be in the
system keychain (`G382`). While a sign-out question is up it takes the chips' room. The section asks
for each status it does not have when it opens, and again after a sign-in or a sign-out.

**A harness that cannot be read says why, in red under its row.** `SettingsState::harness_errors`
holds the `error` of `HarnessCatalogue` by harness: its command does not run, or its model list
failed. The section asks for it when it opens and on Refresh, for each installed harness with an
entry that is not hidden. The first entry of the harness carries the line, because the fault is not
of one entry. The New agent form shows it under the model, and the onboarding under its model pills.

**Hiding is one filter, read in one place.** `UiSettings::hidden_harnesses` holds the hidden
entries, on the interface's own layer. `WorkbenchState::offered_entries` applies it with the chat
and ACP rules, and every surface a run begins from reads that function: the New agent form, the
agent definition form, the last start target, the project discovery and the onboarding. A run or a
definition that already names a hidden entry keeps it ([`workbench-agents.md`](workbench-agents.md)).

**The Registry tab lists the agents of the public ACP registry.** It has a `Check` button
(`CheckAcpRegistry`) and the host's origin note (fresh or cached copy, or why there is no list), then one row per
registry agent this machine has something of — `Add` / `Remove` for an installed one (with an
`Update to <version> available` label when the registry is ahead; nothing is ever upgraded on its own),
`Install` for one that needs its adapter package, a note when `node` or `uv` is missing first. The rest
sit behind `Show N more`: a `Downloadable` row offers `Download` (`InstallAcpAdapter`; its URL is the
tooltip, and one with no published checksum is labelled `unverified` and asks a confirm first), a
`ViaRunner` row says `runs via npx` / `uvx` and offers `Add`. Every not-found row also has `Locate…`,
which opens the harness's page on its command; its `Browse…` button (local host only —
the chooser is this machine's) fills the field, and typing a path always works. Saving writes
`agent_commands[id]`, adds the id to `acp_agents` and asks `CheckAcpRegistry` again; the interface
never resolves the path itself. Adding writes `HostSettings::acp_agents` (`D213`).

**An entry whose provider states a limit shows how much of its plan is left, under its row**
(`ui::settings::harness_quota`). The footer's **double ring** (`kit::quota_ring`: both windows, pace
tick, pace tooltip — `chat.md`) stands beside one line per window: its label, the reading and when
it resets. A third window keeps a linear meter. Then come the plan and the email where the provider
names them, and how old the reading is. It is keyed by the harness and the account, and an empty
account is the default entry (`G380`). The host is asked for each entry when the section opens.
Refresh is the one control that makes the provider be asked again, because asking costs a harness
process of its own. A hidden, signed-out or uninstalled entry shows no plan. A harness that states
no limit shows none either.

**Edit opens the entry's page** (`ui::settings::harness_edit`), a draft with Save in its footer. It
holds:

- **Name**, on a named entry. A rename moves the entry's home and its sign-in, and the definitions
  that run on it follow (`RenameHarness`). A name that another entry of the harness has is refused.
- **Sign-in**: the status in one sentence, **Sign in**, and **Sign in with a code** where the
  harness has one. Both wait until the draft is saved.
- **Command**: what starts this harness. All the entries of a harness share it
  (`HostSettings::agent_commands`), and the hint says so. An empty field is the harness's own
  command. A check icon asks the host to try the command and answers under the field.
- **ACP connection**, for a tool that has an ACP wire beside its native one. It is off by default
  (`UiSettings::acp_enabled`). While it is off the ACP harness is in no list, this one included
  (`WorkbenchState::acp_sibling_gated`). Which tools have the switch is read off the harness list
  (`WorkbenchState::native_sibling`).
- **Capabilities**, for a harness that speaks ACP: what it said it can do
  ([`../tech/components.md`](../tech/components.md)).

**Delete** is in the footer of a named entry. It removes the entry's home and sign-in
(`DeleteHarness`). The default entry has no Delete: Hide is what takes it out of the way.

**Add harness makes an entry.** The form asks for the harness, then `Default` or `Named`. `Default`
is disabled when the harness has its default entry, with the reason in the tooltip. A named entry
asks for a name and signs in: a login that ends cleanly **is** the entry, and an abandoned one
leaves nothing. The missing default entry of a harness that is not installed asks for the command
that starts it. `AppState::harness_form_problem` is the one rule for both forms, and its answer is
the reason on the disabled button. A refusal by the host is a banner over the section.

**Signing in is a modal with a real terminal in it, because the harness runs its own login.** The
harness's own flow runs in a pane inside the modal, browser round-trip included. That running step
alone draws in a wider, taller surface than the rest of the flow — some harnesses' logins are
full-screen TUIs, not a line-based prompt, and need real room to redraw correctly. The brief
Signing-in step before the pane answers stays at the ordinary modal size. The shape itself is `tech/ui-and-design.md`'s to state. A modal
rather than a tab on purpose: an OAuth flow wants the whole of the user's attention for the
half-minute it takes, and a login that scrolled away behind a pane is a login nobody finishes.
Abort is always available and always safe — the host reads a closed pane as a sign-in that did not
finish, so starting again is free.

The host scans the login pane's own output for a URL and offers each one as a row below the
terminal — a button carrying the URL itself (truncated so a long one cannot widen the modal, the
full string still on hover) that opens it in the system browser, and a small icon beside it that
copies it instead. The terminal's bytes are never touched by this: the harness's real output is
still what is drawn, the links are only ever an offer to click what a terminal cannot make
clickable.

The login modal is painted from the window root rather than from the settings page that raised it,
for the reason every overlay there is: a login outlives the page. Closing settings mid-flow must
not take the harness's sign-in with it. Its pane belongs to no project and gets no dock panel — the
modal is the only thing that draws it, which is also what keeps one emulator from being rendered in
two places at once.

**Agent definitions is its own section, and it is where a conversation's setup gets a name.** A
harness is a tool this machine has and a definition is a recipe written against one; the two lists
grow at different rates, and reading the recipes under the heading of the tools made them read as
one list. One row per saved agent definition, read as `reviewer — Codex · syn · gpt-5 · Plan · 2
MCPs`: the id, then
whichever of the harness, the account, the model, the mode and a count of the MCP servers it
launches with that agent definition pins, the mode drawn by its label rather than its harness-native id, and
the MCP count left off an agent definition that pins none. Badges before the summary say what the
record says about itself — `Coordinator`, `Worker`, `Off` — because a status is shown by colour
from the status group and never by wording alone. A row whose harness is not installed on this machine is drawn
faint, the same way a harness type is in the New-agent menu, because a definition survives a machine
that cannot run it; a switched-off one reads faint for the same reason, being listed and not on
offer. A definition carrying `AgentDefinition::description` draws it on a second line under the
name, elided to one rather than wrapped — the field is written for another agent to read (`tech/transport-contract.md`), and the row is a summary, not the form it can be
read in full from. Each row carries Edit, Clone and Delete icon actions (Delete behind a confirm), and `+ Add agent` opens
the same form empty. Changing the name in an edited definition renames it (`SaveAgentDefinition::replaces`), refused when the new name is taken.

**Nothing here signs in.** A login is the account's (`D194`), not the definition's, so the way in
is the entry a definition names — under Harnesses, above. Two definitions naming one account
start signed in as the same person, off one login, which is the ordinary case a definition is
written for.

**Every negative answer is drawn in place rather than hidden.** A provider that answered and named
no limit says so. A failure is drawn as the sentence the host sent, since it is written to be read —
"Claude Code did not answer /usage within 60s" is not the same news as "this harness does not report
usage limits". A reading with no denominator anybody stated — a count against no ceiling, a credit
balance — draws the figure and **no meter**, on the rule the Dashboard already keeps: a meter
needs a denominator, and a fraction of an invented total is drawn with more confidence than the
number behind it deserves. Meters take their colour from the same `theme::usage_tone` thresholds
the conversation footer's ring does, so the two surfaces cannot disagree about where "nearly out"
begins.

**`Clone` names the copy itself.** The host refuses a clone onto a name already taken — a clone
never overwrites a saved setup — so the interface sends `CloneAgentDefinition` with the first free
`<id> copy`, `<id> copy 2` in that definition's own scope, rather than a name it can already see
will be rejected. What is copied is the record, fields no screen shows included, which is why it
is one message rather than a read and a save.

**`Add agent` is drawn unavailable where the host would refuse it.** A definition names a harness,
so a machine with none has nothing one could run and `Agents::save_definition` rejects a *create*
(never an edit: a machine that lost its harness must still be able to repair what it wrote). The
interface asks the same question of `AgentTypeInfo::available` — **and of
`WorkbenchState::offered_entries`**, because a harness the pickers do not list is one the form
could not name either: a machine whose only installed harness is a gated ACP sibling opened a form
with an empty harness picker and nothing saying why. It draws the button faint, taking no click,
with the reason on its hover, and the reason names the fix — install a harness, switch on a
tool's ACP wire, or show a hidden entry — since each is a section away on the screen the button is on. A refusal the
interface can see coming is drawn, not waited for.

**The agent definition form is the New agent form with a name field above it.** An agent definition is a saved answer
to the questions a start asks, so it asks them with the same rows, drawn from the same
`NewAgentForm` — a second form asking one set of questions differently is how the two drift apart.
What `Purpose::AgentDefinition` changes is only what an agent definition does not have: no agent definition row in the target
picker (an agent definition built out of an agent definition is the `extends` chain, and that is written by hand), no
`Start`, and a `Save` under a name that is typed rather than asked for afterwards. The model and
the level are drawn from `HarnessCatalogue`, asked for as the form opens, so a model is chosen off
the harness's real list here as it is at a start. Save is dimmed until the agent definition is named and a
target is chosen; everything else may be left unset, because "no answer" is a real answer an agent definition
can hold.

**A `Mission assistant` checkbox sits under `Purpose::AgentDefinition` only**, beside `persistent`, and
answers one question a start never asks, and nothing reads the answer today: the new-mission dialog's
planner and worker pickers list every definition. Ticking it writes `AgentDefinition::mission_assistant`, read forward from the
opened agent definition so a save never silently clears a flag already set. `None` and untucked both read as
"not an assistant" to every filter over the field — the distinction exists only so an agent definition
extending one that is ticked can un-mention it.

**A `May create workspaces` checkbox sits under it** (`D252`). Ticking it writes
`AgentDefinition::may_create_workspace`. A run of the definition may then create a linked workspace
through the `project-info` MCP server. The hint says so in one line. The flag is read forward from
the opened definition, so a save never clears it.

**An `Agents it can see` row sits under it** (`D325`): `Family`, `Project` or `Open projects`. It
writes `AgentDefinition::reach`, which says what a run reads through the `kubiq-agents` MCP server.
The server itself is a tick in the MCPs panel. A project definition is not offered `Open projects`.
`Open projects` also gives the run `kubiq-projects`, and a `project` argument on the tasks, wiki, documents,
`project-info` and tests servers that it has (`D328`). It reads each open project at once. The user approves each write
there, and each proposal to open or to create a project. An accepted project opens behind the one on
screen (`AppState::open_project_behind`, `app/projects.rs`), and connects to its machine if it runs on another one.
The SQL and storage servers take the argument too. The user approves the reads there, and each change shows its
**Apply** dialog with the name of the project (`D331`). A project on another machine answers with its board, wiki
and connections, and not with its files (`D332`).

**The `Command line` server is a tick in the MCPs panel** (`kubiq-cli`, `D333`). A script or a subagent of the run can
then call the Kubiq tools with `"$KUBIQ_CLI" mcp-tool`. The tick puts an access token in the environment of the
agent, and the description of the server says so. No definition has it by default.

**An `Agents it can start` row sits under it** (`D326`). It is a checklist of the other definitions in
scope, and it writes `AgentDefinition::delegates`. A run may ask to start an agent of a ticked
definition through the `kubiq-agents` MCP server. The user approves each start. The hint says to tick
that server in the MCPs panel. A saved id that no definition in scope has keeps a ticked row that says
`Missing`. The id stays in the save until the user clears the tick. `NewAgentForm::delegate_rows`
(`state/new_agent.rs`) builds the rows, `AppState::toggle_new_agent_delegate` (`app/new_agent.rs`)
writes a tick, and `delegates_button` (`ui/new_agent.rs`) draws the row.

**A `Token budget` row sits under it** (`D330`). It writes `AgentDefinition::token_budget`. The list has
`No limit` and seven sizes from 1M to 100M. A definition file can hold another number, and the list then
shows that one too.

**A `Tags` block and a `Disabled` checkbox sit under it, and they are the record's own answers.**
The block draws the standard tags (`coordinator`, `planner`, `worker`) as toggle pills, any custom
tag as a removable chip, and a free-text `Add`; the settings rows of the definitions list show a
badge per tag. `coordinator`, `worker` and `doc` (`kubiq-doc` and `kubiq-archify`) are not labels —
the host holds the MCP set each implies (`mcp::catalogue::role_mcps`)
and re-adds it on every save, so a definition carrying one cannot be left without the servers the
role needs, however the checklist was edited. The `prompt` field is labelled `Agent prompt`. The MCPs panel draws
that: a server a role implies is ticked, says `Required by this agent's role` under its name, and
takes no click, because a tick the next save would put straight back is not the checklist's to
remove. The slugs are mirrored in `state::new_agent::{COORDINATOR_MCPS, WORKER_MCPS}` the way
`TASK_ASSIGN_MCPS` already is — the interface names no host type, and the slug is the contract —
and the form still writes down only what was ticked by hand, leaving the merge to the host.
`Disabled` is the off switch: the definition is kept, still listed and still editable, and offered
nowhere a run is started from.

**The Isolation section is the one the host acts on**, so its three rows are the only ones that write
the Host layer rather than the interface's own — an agent runs under a policy, and the half that
spawns the pane is the half that has to know. Every other row in settings is a `UiSettings` field.
Which layers a policy is built from is not here at all: that belongs to the harness library, which
already has the shape for it. See [`../tech/agent-manager.md`](../tech/agent-manager.md).

**The home is a choice with a cost, and the section says so rather than offering three equal
options.** The agent's home is the user's own by default, because a policy grants a toolchain by
naming paths inside a home — and a replaced home aims every one of them at a directory nothing
populated, so the agent holds `cargo` on its `PATH` and cannot build. A fresh home per run and a
named home are the two answers for someone who wants an agent kept away from their own dotfiles and
will populate a home to get there; each card carries what it costs. Extra grants are the escape
hatch for a toolchain installed somewhere the policy does not expect: a path per chip, read-only
until the chip is clicked, because read-only is the safer half of the choice and what a shared cache
usually wants.

**Pane confinement works on macOS, Linux and Windows, and the section reports what does not rather
than failing at the spawn.** A build with no enforcing backend — any other platform — draws the
state chip in the warning colour and dims the toggle, status by colour and not by wording alone, the
same as everywhere else. A row that promised protection it could not deliver would be worse than the
plain run it silently became. A read-write extra grant whose folder is missing is created before a
confined run is planned, so the sandbox grants that folder and not its parent; one that cannot be
created is dropped from the run with a warning in the log, and the agent still starts.

**The Policies section lists the layers an isolated run stacks, and it is where a policy is edited.**
Rows are grouped under *Local*, *Imported*, *isol8 user* and *Built-in*, and each carries its origin as
a badge, a description and a **Default** checkbox. *Local* policies live in Kubiq's repository under
`<config root>/isol8/profiles/`; *imported* ones were copied from a git repository; *isol8 user* is
isol8's own `~/.config/isol8/profiles`, outside Kubiq; *built-in* is embedded in isol8. The Default
checkbox makes a policy apply to every isolated run, on top of the picks it was saved with.

The header offers **New policy** and **Import…**. Each row offers **Edit** (shown as **View** for a
read-only policy), **Clone** and **Delete**. Edit and New write to the local repository only. Clone asks
for a name, pre-filled `<name>-copy`, and copies any policy there. Delete asks to confirm, and is offered
for local and imported policies. Import asks for a git URL and an optional ref, and copies every layer
file the repository holds, read-only. A save onto a name another policy holds is refused, both in the
editor and by the host; only the policy being edited is written over. Errors show inline in the section.

The policy editor follows isol8's layer structure and its order: name and description, requires,
filter (OS, architecture, executables), paths (path, access, match), environment, home replace,
rewrite `ensure_args`, conditional rules, macOS capabilities with the raw SBPL beneath them, and
Windows capabilities. Access and match are cycle buttons. The advanced sections are collapsed until
opened. The editor shows no TOML: a read-only policy shows the TOML the host read, with Clone and Close.

**The Editor section's "Closing a tab" heading holds three settings, one per pane kind, each a
`Hide`/`Close` choice for what that kind's × means.** `terminal_close` (a plain shell pane) and
`agent_terminal_close` (a pane running an agent harness) both default to `Close` — a terminal is
cheap to start again, and a pane hidden by accident is one the user has to go looking for in the
new-pane menu's Detached group. `agent_chat_close` defaults to `Hide` — the conversation behind a
chat tab is the host's and outlives every view of it, so its × does not delete a transcript
unasked. The two kinds of terminal pane are told apart the same way `pane_is_agent()` tells them
apart everywhere else: a pane's resolved `agent_type` matched against the harness catalogue the
host sent, so a plain shell — whose type is a program name — always reads as the plain-shell
setting. Whatever a row says, the tab's right-click menu still offers both Hide and Close, so
either ending is reachable regardless of the standing setting.

**Two rows of the Editor section decide what an agent can draw.** *Agents can draw figures* is on by default. *Agents
can open a canvas* is off by default, with a warning under it. [The chat panel](./chat.md) describes both.

**Vim mode is one switch over every text surface a document is written in.** Off by default, and
turned on either from the Editor section of settings or by clicking the status bar's mode chip. On,
the file editor and every multi-line box — the chat composer, an agent's input, a task description,
a commit message — read keys as vim commands: Normal, Insert and both visual modes, operators over
motions and text objects, counts, the unnamed register, and `/` search. `*` and `#` take the word under the cursor — the next
one along the line when the cursor sits on a blank — and match it whole, so `*` on `foo` never stops
on `foobar`; a pattern typed at `/` means exactly what was typed and still matches inside a word. Single-line fields are
untouched, because a filter is a question and not a document, and so are terminal panes, which are
not inputs at all. A buffer is focused in Normal mode and a composer in Insert, so that clicking
into the chat and typing still works the way it always has; the mode is the window's, not each
input's, because exactly one input holds focus at a time.

The caret does not change shape between modes. The component paints one fixed caret and offers no
way to ask for another, so the status bar is where the mode is reported instead — and, since a
readout the user cannot act on and a switch that does not say what it did are the same slot asked
twice, that chip is also the switch.

**The `kubiq` command is a small script Kubiq writes onto the shell's `PATH`, and the Command line
section is where it is put there and taken away.** `kubiq .` opens a folder as a project and
`kubiq README.md` opens a file, in the window that already holds it when there is one. It is a
script rather than a symbolic link because that is the only shape that reaches the running
application: on a macOS bundle the script runs `open -a Kubiq.app`, so LaunchServices hands the path
to the window that is already up. Off a bundle it starts the binary, and the single-instance
handoff in `kubiq-app` hands the path to the application running under the same config
root — a socket on Unix, a loopback port on Windows — so the new process exits at once; `D56`
records why. What the window then does with the path is what a drop on the window does — a folder
opens as a temporary project, a file outside every project opens as a guest tab (`D54`).

**Every script Kubiq writes carries a `# kubiq-target:` marker naming the build it launches, and that
line does both of the section's jobs.** Its presence is the proof Kubiq wrote the file, so **Remove**
deletes only a shortcut of Kubiq's own and never a `kubiq` the user put on their `PATH` themselves.
The path on it, compared against the running executable, is how a shortcut left behind by a moved or
replaced build is told apart from a current one — that is the `stale` case, and the button reads
**Update** in the danger tint instead of **Remove**.

**The section is one row over the list of directories the host considered.** The row is a button —
**Install**, **Remove** or **Update** — and a status line saying where the shortcut is or where one
would go, and whether that directory is on `PATH`; a directory that is not draws the line asking the
user to add it to their shell profile. Under it every candidate is listed in the order the host
considered them, each marked *missing*, *exists · on PATH* or *exists · not on PATH*, with the
chosen one ticked, so a machine none of them fit says why rather than failing quietly. The button is
disabled when no directory can be used at all. Which directory is used is never the interface's
choice: the candidates, the choice among them and every path drawn here are the host's answer, and
the interface sends one of three actions and draws what it is told. The candidates, best first, are
`~/.local/bin`, `/usr/local/bin`, `~/bin` and then any `PATH` entry under the home directory — on
Windows, `%USERPROFILE%\AppData\Local\Microsoft\WindowsApps` and then `PATH` entries under the home
directory. The one written to is the directory already holding a shortcut, else the first directory
**in the user's own tree** that both exists and is on `PATH`, else `~/.local/bin`, which install
creates. `/usr/local/bin` is listed so that a shortcut already sitting there is found and can be
removed, and is never chosen: it is root-owned on a stock machine, and choosing it would answer a
button press with a permission error while a writable directory sat one line above it. A write or a delete the
host refused surfaces as a banner over the section, in the same shape the harnesses section uses.

**The section asks every time it is opened**, for the same reason the harnesses section re-lists its
accounts: a shortcut can be moved, deleted or left behind by another build while the window is open,
and the answer costs a directory listing. Until the host answers, the section says it is looking —
which is a different thing from saying no shortcut is installed.

**On Windows, Shell integration puts *Open in Kubiq* on Explorer's right-click menu**, for a file, a
folder, and the empty space inside an open folder, for the current user only — no elevation, and no
other account's menu changes. Picking it launches `kubiq <path>`, which the handoff delivers to the
window that is up, where it lands exactly as `kubiq <path>` from a shell does. The section is the
Command line section's shape: one row with **Install**, **Remove** or **Update**, a status line —
*Not installed*, *Installed · on the right-click menu*, or *Installed — launches another build of
Kubiq* in the danger tint — the command line the entries run beneath it, and the same banner for a
write the host refused. *Stale* also covers one of the three entries gone missing, since **Update**
is what puts it back. **Remove** deletes only the entries Kubiq wrote, recognised by the marker each
carries (`D198`). The section asks every time it is opened, and appears only in a window running on
Windows; a host on another platform answers that it is not supported, and the section says so.

**The status bar's right holds the size popover, an icon-only trigger whose tooltip names the
active preset — `Size — <preset>` or `Size — Custom`.** Clicking it opens `ui::size::panel`, an
anchored menu rather than a modal — no scrim, dismissed by an outside click or by Escape through
`MenuId::Size` — holding a row of preset pills, the interface slider over `ui_scale`, the text
slider over `text_ratio`, the **text brightness** pills (the same `ui::size::brightness_pills` the
Appearance section draws), and a `Save preset…` / `Reset` pair of `kit::ghost_button`s; no number and
no unit appears anywhere in it. It works with no project open. `cmd-=` and `cmd-shift-=` move the
text-size slider one stop up and `cmd--` one down (`AppState::nudge_text_ratio`, ±0.05, clamped,
the slider follows) — the content trim pill ladder is one of the three the Size settings
section draws instead.

**An explorer row is sized from its text, not from a constant.** The row's height and the tree's
per-level indent are both derived from the size the row draws at — `kit::row_height()` and
`kit::row_indent()`, floored so the twisty and the kind icon never touch the edges and capped so the
tree does not become a column of buttons at the top of the range. A zoom therefore makes the tree
taller as well as larger, and a small size gives a genuinely denser list rather than small text in
the old box. The file picker and the ref list draw the same chrome at `kit::row_font()`, because they
are dialogs rather than a project's workspace and no project's zoom reaches them.

**The status bar reports facts, not intentions, and an absent fact is drawn as absent.** One
item is on every strip: *Update available* or *Restart to update* (*Installs on quit* once chosen),
before the size control, only while the updater has a release to take; it opens the Updates section. It reports
on whatever is on screen, so the rail mode decides which set of facts it has. In IDE mode with a
project open: the active file's project-relative path, what its save is doing when that is worth a
word, the project's branch (or detached short id, or unborn name) with ahead/behind and working-tree
totals when those exist, the vim chip, the caret's real one-based position as `Ln 12, Col 5` (KB mode and a SQL tab report theirs the same way), the file's
language, encoding and line ending, the harness and mode the composer is set to, and the active
file's text size. The vim chip is the one thing in the strip that is not only a readout: it reads
`VIM` faint when modal editing is off and the mode — or the command being half-typed over it, or
the open `/` line — when it is on, and a click toggles the same setting the checkbox does. **The
language is the second**: it is a chip, and clicking it opens a searchable picker of the viewers a
file can be drawn with — `ViewerKind::all()`, filtered by what is typed — so a file the extension
sent to the wrong viewer can be redirected without renaming it. Forcing a kind that names a
language of its own — Markdown is the one today — settles `language` the same way, so the source
underneath is highlighted as what was picked rather than as what the extension named; a kind with
no language of its own, the plain Editor included, leaves whatever is there. What is picked lasts as
long as the tab does and is written nowhere: a viewer forced on for one sitting is a way of looking
at the file now, not a fact about the file, so a tab closed and reopened starts from
`ViewerKind::of` again. A project that is not a repository
prints nothing git-related, and a branch with no upstream draws no `0/0`. The file name, the language chip and the caret
are the IDE's alone — Git, KB and every other mode show none of them — and an IDE window with no file open reports no caret or language rather than a position in nothing.
With no project open it says so and stops. On the agents screen there is no file and no caret to
report, so it counts instead, each count in its state's colour, and a count of zero is drawn as zero
rather than dropped — "no agent is failing" is a fact, and it is the one the user is checking for.
`Teams` draws no counts. The agents screen reports on the field rather than on the
project: how many columns there are, how many agents they hold, how many of them are grouped, how
many are on the bench, and the same four states over the agents in those columns. The strip reports
on what is on screen, and the bench is exactly the difference between the field and what the host
reports. On the board it counts the work instead: how
many cards are in each column, how many sub-tasks are done across the cards on screen, and how many
of them nobody can finish without the user — over the cards the filters leave, because a count that
disagrees with what is drawn is worse than none. Where Kubiq is writing is not among the facts it
reports: a non-default config root is named once in the log at startup and nowhere in the chrome,
because the strip is read while working on a file and a path that never changes is not news.

**Two entries at the strip's right are the one deliberate exception to "facts, not intentions."**
The build version (`version_label()`, `crate::version::short()` with the full string as its tooltip)
and the "Made with ♥ in Turin" attribution (`made_with_love()`) sit at the leftmost position of the
right-justified half, in every rail mode. Neither is a fact about what is on screen — a build never
changes while the window is open, and the attribution reports nothing at all — so the rule above is
about state, and this is static branding drawn alongside it, not a fact the strip forgot to gate.

**The window remembers the arrangement it was left in, and which files were open in it.** The whole
dock as it serialises itself — the tree, the axes, the sizes and which tab of each group was
displayed — the rail mode, the files open in the centre with which of them was in front, the folders
the explorer had expanded and the row it had selected all belong to a project; the palette belongs
to the interface. Both are stored by the host, which keeps them as an opaque blob it never reads, so
the schema stays the interface's own. The arrangement is remembered **per rail mode**: each mode
keeps its own record of which regions were on screen and its own dock blob, so a visit to the sink
does not undo the IDE's side panels and a visit back does not summon them where the sink was
arranging. A mode with no record of its own opens on its defaults — the centre alone, no region
open, except Git, whose refs and changes open with the mode (`D119`) — and **so does a project that
has never been arranged in the mode it is entered in**: entering a mode forces its regions to those
defaults rather than leaving whatever was on screen, so a project reached from another one never
inherits that one's edges and has them written down as its own. A blob it cannot parse is discarded and the window opens on defaults.

**A mode is keyed in that blob by its id**, `kubiq.rail.ide`, since `RailMode` became a container
(`D184`). The ten names it used to be written under are read by the decoder, so nothing was
discarded at the `5 → 6` schema step — and **an id this build has no registration for is kept, not
dropped**: a mode a second edition contributes keeps its saved arrangement across a base launch,
which is the whole reason the serialization step exists. A mode that this build retired (`RETIRED_IDS` in `ext/rail.rs`) reads as the mode that replaced it: a window left in the Space IDE opens in Spaces (`D314`). Its saved arrangement is not used, and both `hidden_modes`, of a project and of the application, drop a retired id. A leading `ubiq.` (state written before the rename) is read as `kubiq.` — rail-mode keys and dock panel names alike, through `ext::current_prefix` — and the next save writes the new spelling. Which
mode the window is in is written down when the mode is chosen rather than when the arrangement next
changes, so two modes that arrange nothing between them still reopen in the right one.

**Three panels belong to the window, not to any project or any mode, and a project or a mode switch
takes them out of the tree** (`D156`). The log console and the search panel can be opened from any
project, but neither names one, so both are swept out on a project switch *and* on a rail-mode
switch, before the incoming arrangement installs — carrying one project's results, or one mode's
open console, into a screen that has never seen either would be inheriting, not remembering. Help is
the third, and the one exception: it is swept the same way on both switches **unless follow mode is
on**, because follow's whole contract is to keep the reader's page up with wherever they are
standing, and a panel that is a means of staying with the reader cannot also be swept out from under
them. A saved arrangement that names any of the three puts it straight back — that is the difference
between *remembered* and *inherited*. When the incoming mode or project has no saved arrangement at
all, the region a swept panel just vacated is collapsed rather than left as an empty bar. The search
*results* are reset only on a project switch, because they are one project's hits and a mode switch
inside one project has no reason to lose them.

**A search result opens where it matches.** Clicking a file's name opens the file at its first hit;
clicking a hit opens it at that line, and the editor gets the keyboard (`AppState::open_search_hit()`). An open tab comes to the front of its group.
A markdown file opens in the default view mode, an open one keeps its mode, and a preview scrolls to the block of the line.

**None of the three is ever put back by a state flag.** The search panel reaches the dock through
`reveal_search()` and the console through `reveal_console()` — the titlebar's icon, the ⌘⇧F binding,
`search_for()` and the new-pane menu's *Console* row — help through its own gesture, and each
through a saved arrangement that already named it. A search still in flight is not a reason to add
the panel: entering the IDE with an unfinished search behind it used to re-add the search panel over
whatever arrangement the user had left, which is the whole reason the presence of these three is the
arrangement's business alone, and a switch is never one of the gestures that adds them.

**Layout persists; harnesses do not.** The arrangement carries a version of its own, and one written
for another version is discarded whole for the default arrangement rather than half-applied. A saved
terminal panel names its pane, so a pane the window still holds keeps its place — its group, its
split and its tab position — across the two things that rebuild the tree under it, a rail-mode
switch and a project switch. One naming a pane the window does not hold is dropped and the tree
normalises around the gap: a project reopens after a restart with its side panels and its open files
where they were, and no terminals. Restoring a mode's arrangement forces every region back to the
state that mode left it in — a region another mode shut in between is reopened, one that was shut is
closed, and a region whose every panel was dropped is installed empty rather than left holding the
last mode's — so a visit away does not leave the mode's edges silently gone. A panel the window
holds that the restored arrangement does not name is put back in its home region rather than lost —
**added there, never revealed** (`D156`): a reveal would open the region it lands in, which is a
switch rearranging the window rather than restoring what the user left, and the very next
`LayoutChanged` would write that rearrangement down as though the user had asked for it. Which
regions the restore actually settled on is read first and forced back afterwards, since adding a
leftover into a region no blob named is what creates that region, and a created region is open.

**A panel writes down what it is looking at, not what it drew.** A file panel carries its tab and
the layout its viewer was left in, a terminal panel carries its pane's id, and nothing else — never
a parsed scene, a computed diff or a rendered diagram. Each of those is a function of bytes: the host will send the file again, and the
scene, the diff and the picture are made from it again, the last of them off the workarea's cache. Every other panel is
its name and nothing more.

**An untitled buffer with real text in it survives a project close; a real file's unsaved edits do
not.** A tab has no path to reread, so an untitled buffer is kept by its display name and the
buffer's own text rather than by the tab key every other file uses — an untitled *image* capture has
no buffer and is dropped, since there is no text to carry. Reopening the project replays each one
through the same machinery `⌘N` uses, no host round trip, before the saved `active_file` is
reapplied; a tab on a real project file is unchanged, its unsaved edits still gone the moment it
closes. **A pinned file persists the same way its tab key does**, because a tab key is the
one tab identity that survives a restart at all; a pinned terminal or a pinned chat tab does not,
and neither does a typed-over tab name, because a pane's id dies with its process and a chat's is
reminted every run — a saved name or pin would only ever point at nothing.

**A project closed and reopened in one session comes back as it was left**, without asking the host.
The window keeps what a project left behind when it went, so reopening it restores the tabs and the
open folders in the frame it happens, and a restart restores them from the blob the host stored.
Whichever answer arrives first is the one used; the second is ignored, so a stored blob cannot
reopen tabs the user has since closed.

**The tree is restored a level at a time.** A remembered folder cannot be opened before its parent
has been listed, so each listing that arrives opens whatever became reachable and asks for what is
below it. A remembered folder that no longer exists is dropped rather than waited on.

**The theme toggle switches both palettes at once.** Kubiq's tokens and the component library's own
theme move together, so the editor and the chat's markdown never sit in a different mode from the
chrome around them. The toggle flips ground **inside the palette family the window is in** — a warm
dark reaches the warm light — because a family's two grounds are a pair the registry names, not an
inverse computed from a mode. Which family, which accent and how tight the grid is belong to the
interface rather than to any one project: all three are written into `InterfacePrefs` as they change
and are what a second window opens in, and so are the chrome and conversation text bases
(`chrome_font_size`, `conversation_font_size`). The project keeps one size of its own, the content
family's, set from the Size settings section's
content trim pills. The token set, the palette registry and the four axes
belong to the UI and design document, linked below.

**Project settings changed outside Kubiq are asked about, not trusted** (`D230`). A project keeps its
own agent definitions and catalog MCPs in `.kubiq/`, inside the folder its agents can write, so the
host fingerprints each one per machine and tells the window what no longer matches with
`UntrustedProjectSettings` (after `OpenedProject`, on a refused or trimmed launch, and in answer to an
approval). `OpenProject::untrusted` holds the latest list for each project, and an empty one clears it.
`ui/trust.rs::strip()` draws it above the dock for the project on screen — not a modal — as "Project
settings changed outside Kubiq", one row per item (definition or MCP, its id, *changed* or *new*) with
an *Approve* beside each and *Approve all*; the text says that approving lets a definition keep its
write access and lets an MCP's command run. `AppState::trust_project_items()` sends
`TrustProjectItems`, and the host's reply is the list still untrusted. Marking untrusted rows in the
definition and MCP lists is not built.

## Contract

**Projects cross the bus.** The catalogue belongs to the host, and the workbench holds a projection
of it: `ListProjects`, `AddProject`, `ForgetProject`, `UpdateProject`, `LocateProject`,
`OpenedProject` and `RefreshProject` going out, `ProjectList`, `ProjectAdded`, `ProjectChanged`,
`ProjectForgotten` and `ProjectError` coming back, `GetPreferences`/`SetPreferences` behind
everything the window remembers, and `GetSettings`/`SetSettings` behind how it behaves. A chosen folder reaches the host as a path in `AddProject` or
`LocateProject`; Add also carries the name and colour from project settings. The choosing itself is
the platform's, and crosses nothing. A folder dropped on the window sets `AddProject.temporary`, and
project settings reads that flag off the project it is editing to choose its own button's label,
`Create project` for a temporary project's first real save or `Save` otherwise. The full family is
[`../tech/transport-contract.md`](../tech/transport-contract.md).

**A clone is its own family, and it ends in the project family.** `ListRepos` and `ListRepoBranches`
fill the modal's two pickers, `CloneRepo` starts the work and `CancelClone` stops it; `Repos`,
`RepoBranches` and `RepoError` come back to the pickers and `ClonePending` and `CloneFailed` to the
modal. There is deliberately no clone-success message: the host registers the project, so the
broadcast `ProjectAdded` is the signal, which is why every window's picker learns about the clone
rather than only the one that asked. The two folders the settings section writes ride the Host
settings blob as `projects_root` and `ephemeral_root`, through the same `SetSettings` every other
host setting uses. The repository family is in the transport contract with the rest.

**The `kubiq` command crosses the bus as a single pair.** `CliShortcut` goes out carrying nothing but
`Query`, `Install` or `Remove`, and `CliShortcutState` comes back to every one of them — where a
shortcut is, whether it launches this build, where one would go, and the directories considered. The
interface names no directory in either direction, because which one the shell would find is a fact
about the machine's `PATH` and the host is the half allowed to look. Shell integration is the same
shape: `ShellIntegration` carries one of the three actions, and `ShellIntegrationState` answers
each with whether the platform is supported, whether the entries are there, whether they are stale,
and the command line they run.

Every chat tab speaks the conversation family, the same as a column does, which is
[`chat.md`](./chat.md)'s. The terminals have a family of their own, in
[`panes-and-terminals.md`](./panes-and-terminals.md). The file, work, plan, git and conversation
families are each named by the mode document that speaks them, and all of them in full by
[`../tech/transport-contract.md`](../tech/transport-contract.md).

## The window's areas

Every area is a module, and the window is two kinds of thing: the **chrome**, which the dock is drawn
inside and which the user cannot move, and the **panels**, which are the arrangement. The tables are
the map a change starts from.

The chrome:

| Area | Module | Sits | Size | State |
|---|---|---|---|---|
| Titlebar | `ui/titlebar.rs` | Top, full width beside the mark | `TITLEBAR_HEIGHT`, fixed | `WorkbenchState`, and the dock for the three switches |
| Project picker | `ui/project_menu.rs` | In the titlebar, leftmost | Its own popup width | `WindowRegistry`, process-wide, projecting the host's catalogue |
| Rail | `ui/rail.rs` | Left, full height | `RAIL_WIDTH`, fixed | `WorkbenchState::rail_mode` |
| Status bar | `ui/status_bar.rs` | Bottom, full width | `STATUS_BAR_HEIGHT`, fixed | Read from everything else |

The panels, each one a `PanelKind` in `state/dock.rs`:

| Panel | Module | Class | Opens in | State |
|---|---|---|---|---|
| Explorer | `ui/explorer.rs` | Edge | Left, at `EXPLORER_WIDTH` | `ExplorerState`, one per project the window holds |
| KB explorer | `ui/kb/` | Edge | Left, at `EXPLORER_WIDTH`, in `KB` mode only | `KbState`, one per project the window holds |
| Outline | `ui/outline.rs` | Free | Left, beside the explorer | One `Vec<Def>` cache (`kubiq_code::Def`) on `AppState` (`outline`, `outline_key`, `outline_gen`), rebuilt from the buffer on screen and drawn as a `uniform_list`. The folds, the hidden kinds and the switches are `outline_*` fields beside it |
| Tests | `ui/tests.rs` | Free | Left, beside the explorer | `TestsState` on `AppState` (`state/tests.rs`), one `ProjectTests` per project: the configuration view, each suite's tree with its last statuses, the runs. Drawn as a `uniform_list` of suite, module, file, test and case |
| Test results | `ui/tests.rs`, `results()` | Free | Bottom, beside the terminals | The selected node in `ProjectTests::selected` and its `TestResult`. A stack frame that names a relative path opens it at its line |
| Discovery | `ui/discovery.rs` | Centre | The centre | `DiscoveryState` on `AppState` (`state/discovery.rs`): the host's draft per project, and a chat tab per project that is not docked, drawn on the right half |
| Chat | `ui/chat/` | Free | Right, at `CHAT_WIDTH`, or wherever it is dragged | One `ChatTab` per open instance, in `OpenProject::chats` — see the chat document |
| Centre | `ui/dock/mod.rs`, `centre()` | Centre | The centre | `WorkbenchState::rail_mode`, and whatever the screen it draws owns |
| File | `ui/editor.rs` | Centre | The centre, one per open tab | The `OpenFile` its tab key names, and that file's own `Entity<EditorState>` |
| Browser | `ui/browser.rs`, `ui/web_view.rs` | Centre | The centre, one per open tab | The `BrowserTab` its key (`browser:<n>`) names, in the project's `BrowserState` (`state/browser.rs`); `app/browser.rs` holds its lifecycle and the API the MCP handler calls |
| Terminal | `ui/terminal.rs` | Free | Bottom, at `DOCK_HEIGHT` | The pane it names, and the window's emulator for it |
| Log console | `ui/logs.rs` | Free | Bottom, beside the terminals | `LogState` over the process-wide sink |
| Extension | `ext/panel.rs`, drawn by the edition's spec | Centre | The centre, one per key, only in the project and the rail mode it was opened in (`AppState::ext_places`) | The edition's own (`D265`). The dock holds only the key (`<spec id>[/<suffix>]`), which rides a saved layout as a payload. The layout gives an open panel its place back on a return in the same process. It never opens one, so none comes back after a restart. `AppState::open_ext_panel` opens one, by a gesture only, and `ExtPanelSpec::closed` hears its close. Empty in the base |

What the centre panel draws, and what each of those brings with it. In IDE mode it is only the page
saying no file is open, because the files are panels of their own:

| Area | Module | Sits | Size | State |
|---|---|---|---|---|
| Agents screen | `ui/agents/mod.rs` | The centre panel in Agents mode | Fills it; its header strip takes `TITLEBAR_HEIGHT` | `AgentsView`, over the project's `WorkProjection` |
| Agents sidebar | `ui/agents/sidebar.rs` | The agents screen, left | `AGENT_SIDEBAR_WIDTH`, fixed | The same projection, and `AgentsView::collapsed`, with `AppState::agents_scroll` |
| A column | `ui/agents/column.rs` | The agents screen, one per column in the row | Shares the row and is floored at `COLUMN_MIN_WIDTH` in `state/agents.rs`; the row scrolls sideways | The `Column` it draws, and the window's composer for that column's slot |
| New-column strip | `ui/agents/mod.rs`, `new_column_strip()` | The agents screen, past the last column | `NEW_COLUMN_STRIP`, fixed | `AgentsView::dragging` |
| A conversation | `ui/conversation/mod.rs` | Inside whichever surface hosts one — a column today | Fills what its host gives it | The `Conversation` in `AppState::conversations`, and the `ConversationView` its host passes |
| `Teams` screen | `ui/teams/mod.rs` | The centre panel in `Teams` mode (`RailMode::Teams`) | Fills it; its toolbar takes `TITLEBAR_HEIGHT` | `TeamsView`, over `AppState::teams_work`'s narrowed `WorkProjection`, as wide as `AppState::teams_span` says — the active project, or every project the window holds |
| `Teams` graph | `ui/teams/graph.rs` | The whole of the `Teams` screen below its toolbar — there is no inspector beside it | Fills it; scrolls to the extent of its cards | `TeamsView` and its `Layout` over the narrowed projection, whose width `AppState::teams_span` decides |
| `Teams` tasks drawer | `ui/teams/tasks.rs` | The `Teams` screen, under the graph | `TASKS_HEIGHT` open, its header shut | `TeamsView::tasks_open` |
| Tasks board | `ui/board/mod.rs` | The centre panel in Tasks mode, one tab per board (`PanelKind::Board(slug)` beside "Tasks") | Fills it; the row of columns scrolls sideways and each column scrolls vertically | `BoardState` over the project's `WorkProjection`, and `COLUMN_WIDTH`/`COLUMN_SHUT` |
| Task panel | `ui/board/detail.rs` | The board, right, or a centred modal when `BoardState::popup` is on | `TASK_PANEL_WIDTH`, fixed | `BoardState::selected`, `show_detail`, `editing` and `popup`, and the window's four form entities |
| Kitchen sink | `ui/sink/mod.rs` | The centre panel in Sink mode, project or no project | Fills it; its page strip takes the tab strip's own height | `SinkState`, on the window rather than on a project |
| Sink documents | `ui/sink/docs.rs` | The kitchen sink, on four of its eleven pages | Fills it | The fixture in `state/sink.rs` its page names, and the window's buffer for it |
| A2UI surface | `ui/sink/a2ui.rs`, drawn by `ui/a2ui/` | The kitchen sink, on its tenth page | Fills it; the preview half scrolls, and the model-and-actions pane sits under the editor | The live surface in `state/a2ui/live.rs` — its data model, its per-field entities and its action log — reached through `SinkState::a2ui`, over the window's `a2ui_buffer` |
| Style reference | `ui/sink/style.rs` | The kitchen sink, on its fifth page | Fills it; scrolls | `SinkState`, and the theme itself |
| Picker page | `ui/sink/files.rs` | The kitchen sink, on its sixth page | Fills it; scrolls | `SinkState::picker`, and the fixture tree in `state/sink.rs` |
| Settings | `ui/sink/settings.rs` | The kitchen sink, on its seventh page | Fills it; nav plus a scrolling body | `SinkState::settings`, and the window's settings fields |
| Project settings | `ui/sink/project.rs` | The kitchen sink, on its eighth page | A dialog-shaped panel in the page | `SinkState::project`, and the window's project-name fields |
| Script page | `ui/sink/script.rs` | The kitchen sink, on its last page | Fills it; the settings panel discloses under the chrome, the console scrolls under the two editors, and the right half switches between the reference and the declared panel | `script_buffer` and `script_prelude` on `AppState`, and `SinkState::script` — the last `ScriptOutcome`, the `OxcOptions`, and the `Live` a declared panel draws into |
| New agent form | `ui/new_agent.rs` | A modal over the whole window for starting an agent. Its `body` is also the Agent definitions editor's drill-in page (`ui/agent_definitions.rs`), and its extra-folders dialog (`folders_modal`) is the one modal over a settings page | `MODAL_WIDTH`; its body scrolls inside it | `WorkbenchState::new_agent`, or the settings page's `definition_form` — one `NewAgentForm` either way |
| Add KB source form | `ui/kb/source_form.rs` | A drill-in `detail_page` of the project's Knowledge base section, in place of its list | The settings body height | `WorkbenchState::kb_source`, one `KbSourceForm` |
| Database connection form | `ui/db/conn_form.rs` | A drill-in page of the Databases section, in place of its list. Escape is the page's Back | The settings body's height; its body scrolls inside it | `DbState::form`, one `DbConnForm` |
| About modal | `ui/about.rs` | A modal over the whole window, above the feedback modal, under its own `Layer::About` dismissal rung | `ABOUT_WIDTH` by `ABOUT_HEIGHT`, fixed; the Open source list is a `uniform_list` of `PACKAGE_ROW` rows | `WorkbenchState::about`, one `AboutState` (`state/about.rs`; `app/about.rs` mutates it), over `WorkbenchState::updates` |
| Tools dialog | `ui/devtools.rs` | A page overlay over the whole window, above About, under its own `Layer::Devtools` dismissal rung | `SETTINGS_WIDTH` by `SETTINGS_HEIGHT`, fixed; nav and body scroll (`kit::settings_split`) | `WorkbenchState::devtools`, one `DevtoolsState` (`state/devtools.rs`; `app/devtools.rs` mutates it) holding its own fields and their subscriptions; `UiSettings::devtools_clipboard` |
| File picker | `ui/file_picker.rs` | Over the whole window, wherever it was raised | `DEFAULT_WIDTH` by `DEFAULT_HEIGHT`, resized from its corner grip and floored at `MIN_WIDTH`/`MIN_HEIGHT` | `AppState::file_picker`, and the window's `picker_filter` |
| Stats screen | `ui/stats/mod.rs` | The centre panel in Dashboard mode, project or no project | Fills it; its page strip takes the tab strip's own height, and its tables scroll both ways | `StatsState`, on the window rather than on a project |
| KB document | `ui/kb/` | The centre panel in `KB` mode | A flush header naming the document, then the body fills the rest and scrolls | `KbState::doc`, the one document the explorer selected |
| Empty page | `ui/empty.rs` | The centre panel with no project open, and every rail mode with no screen | Fills it | `RailMode`, or nothing at all |

Two rules hold across the three tables. **The chrome does not move and the panels do** — the
titlebar, the rail and the status bar each take one fixed constant and are the frame the dock is
drawn inside, while a region opens at `EXPLORER_WIDTH`, `CHAT_WIDTH` or `DOCK_HEIGHT` and keeps
whatever the user drags it to from then on. And **a screen's furniture is the screen's**: `Teams`'s
tasks drawer, the agents screen's sidebar and the board's
task panel take one fixed constant each, are shown and
hidden from the screen they belong to rather than from the titlebar's switches, and leave with the
mode.

To add a panel: a `PanelKind` variant with its class, its home, its permanent name and its rule in
`is_drawn()`, an arm in `ui::dock::body`, and the area module under `ui/`. One that a saved
arrangement cannot rebuild from its name alone — as an item cannot, every file and document panel
answering `kubiq.item` — also writes a payload in `dump()` and is read back out of it in `rebuild()`. To add a
rail mode: **one registration**, not a variant (`D184`). `RailMode` is a `SlotId` newtype over the
rail container, and a mode is a `RailModeSpec` handed to `ext::rail::register` — its group, label,
note, slug, icon and `UiId`, its `Availability`, whether it needs a project, which side regions a
first visit opens, and `fn` pointers for the centre screen, the default layout, the destination,
the furniture and the on-arrival ask. What used to be "an arm in `ui::dock`'s `centre()`, and for a
mode under `APP` an arm that answers before the no-project case" is now two fields, `centre` and
`needs_project`. The base's own thirteen are registered in `ui::rail::modes`; a second edition's are
registered on `Boot.contributions.rail_modes`, which arrives seeded with the base's.

## What a window owns

A window is one `AppState`, and inside it one `OpenProject` per project open in that window. The
split between them is the feature's spine. **A project owns what is about that project** — its
explorer tree, its open files and their buffers, its panes, which of them holds the keyboard, the
furniture it was last left in, the work the host last described to it, the repository as the host
last described it, its chat tabs, and the graph's, the columns', the board's and the Git screen's own
views of those. **The window owns what is about the window** — the dock and one
panel per kind in it, the palette, the log console, and one flat map from pane id to
emulator, because an emulator does not care which list draws it.

The task panel's four fields, the board's filter, the Git screen's search and commit box and the
explorer's filter sit across that line: the entities are the
**window's**, because a text field is a component the window builds and there is one of each, while
the text in them is the **project's**, because it is about the task that project has open. So a
project switch refills them from whichever project came forward — the explorer's filter included,
which is how a window brought back to a project finds that project's own query in it rather than
the last one typed anywhere.

A project's state lives exactly as long as the window holds the project. That one rule is why
switching projects is a lookup rather than a rebuild, and why the terminals of a project nobody is
looking at keep running.

Which project the window points at is neither's: that is the registry's answer.

Four things are process-wide instead: the **palette**, so a second window opens in the mode the
first is in, the **component library's registration**, done once at boot, the **bus's hub**, so
every window reaches the one host, and the **window registry** — the projection of the host's
catalogue, and which window holds which project. The registry has to be shared: no window can
answer "where is this project open?" from a copy of its own.

The catalogue itself is not the window's and not the registry's. It belongs to the host, and
arrives as snapshots the registry replaces by id — which is why every window's picker agrees
without any of them asking twice.

A window's identity is its `WindowId`, which is its key into the registry. Everything else is that
window's alone, which is why two windows on the same project would keep two independent copies of its
tree, its tabs and its panes. The registry makes that unreachable rather than merely unlikely: a
project is open in one window at a time.

## Implementation

`AppState` in `crates/kubiq/src/app/mod.rs` is the root view. It owns the window's own state — the dock
and the panels in it, a typed-over name and a pin for any non-file tab (`tab_names`, `pinned_tabs`
— a file's own name and pin live on the `OpenFile` instead, since they are the tab keys that
persist), the console, the emulators, the component library's `TextareaState`
and `InputState` entities and the subscriptions that keep them mirrored — and a map of `OpenProject`
keyed by `ProjectId` holding everything that belongs to a project, chat tabs among them. Every
mutator ends in
`cx.notify()`, with one gate on the way: a streamed conversation chunk asks for a frame only when
some surface shows that conversation, and only once per frame — the rule *UI and design* owns.

`sync_projects()` is the one place the map is reconciled against the registry, and it is idempotent:
it drops the projects the window no longer holds through `drop_project()`, builds an `OpenProject` for
each new one, and calls `enter_project()` when the active project changed. It runs from the
`observe_global` subscription rather than from each call site, so a project taken by *another* window
reaches this one down the same path as a local change. `enter_project()` is where a project's
furniture reaches the window — the rail mode it was left in and that mode's arrangement — and it
starts no pane, which is why a window opening on nothing starts no harness. It also sets
`reset_furniture`, consumed at the top of `settle_layout()`: the two panels that are the window's
own rather than any project's — `Logs` and `Search` — are taken out of the tree before the
incoming arrangement installs, and `collapse_empty_regions()` puts away the region they just
vacated when the entering project has no saved layout to fill it back in.

**A mode and a project keep their tab order and their selected tab.** The saved arrangement of
each mode of each project holds both: the order of the tabs in every group and the tab each group
displays. Two things used to lose them on a return, and both are fixed in the restore. First,
the saved selection is an index over every saved tab, and the restore drops some tabs (a terminal
or a chat tab the window does not hold), so `rebuild()` now counts the index over the kept tabs
only. Second, a panel the saved arrangement does not name is added to its home region and joins a
group as the displayed tab. `settle_layout()` now reads the displayed tab of each group with
`dock::displayed()` before the adds and puts it back with `dock::reselect()` after them. The
order of the tabs is never changed by either step.

**A place comes back as the user left it** (`app/place.rs`). A place is a project root in one rail
mode. `settle_place()` runs first in each frame. It notes which panel has the keyboard and, when the
window has moved, the tab each dock group displayed. `return_to_place()` runs after
`settle_panels()` and displays those tabs again. The keyboard then goes back to the panel that had
it, and to the same element in it. This covers every tab kind and every region, and the lenses,
which share one saved arrangement. A tab that closed in the meantime leaves the choice to its
group. A panel the gesture itself opens or reveals keeps its group and the keyboard. A dialog or a
menu that is up keeps the keyboard. A region the user closed stays closed. A region the window
closed because the last place hides every panel in it opens again (`hidden_regions`). None of this
is written down as the user's arrangement. The memory is in the process only: after a restart the
saved arrangement gives the displayed tabs. On Windows the interface does not know that a page has
the keyboard, so there the keyboard does not go back to a page.

**Two kinds of panel belong to where they were opened.** A browser tab belongs to its project, and an
extension panel to its project and rail mode (`AppState::belongs_here`). `sweep_strangers()` takes
any other one out of the tree on each settle, so a mode with no saved arrangement does not inherit
it. The panel is kept, and its own place brings it back. A saved arrangement can name one the
process never opened there. That leaf is dropped. An agent can open a browser tab in a project that
is in the background: the tab waits in the project. `enter_project()` queues every browser tab of
the project, and one the tree does not hold joins its group behind the displayed tab
(`queue_browser_panels()`). A project that leaves the window closes the extension panels that are
open in no other place, and their specs are told (`close_ext_panels_of()`). An
edition closes a panel of its own with `close_ext_panel()`, and the spec is told as after a click on ×.

**The search is per project.** Each `OpenProject` holds its own `SearchState`: the query text, the
three options and the results. The query field is one entity for the window, and
`sync_search_field()` writes the project's text into it on the frame after a switch. A project
that never searched shows an empty field and no panel. Switching back restores its query and
results. A reply from the host lands in the project it names, shown or not. The state is not saved
to disk.

Accessors read through the active project and tolerate its absence: `open_project()`, `explorer()`,
`editor()`, `work()`, `agents()`, `teams()`, `board()`, `panes()` and `focused_pane()` each answer
for a window with no project without a caller having to check, and `work_mut()`, `agents_mut()`,
`teams_mut()` and `board_mut()` are the writing twins of the four over the work. `drop_project()` writes the project's blob, parks a copy against a
reopen in the same session, kills its panes and unloads every conversation whose harness is up. The content family's live text
size is `theme::content_base()`, a trim over `theme::TEXT_BASE` held in `InterfacePrefs`, not the
project; `set_trim()` is how it changes, reconfiguring every already-open emulator in
every project the window holds through `redress_terminals()`, debounced behind `settle_metrics`, so
a zoom reaches panes that are on screen with no project open required. `toggle_editor_wrap()` flips a project's wrap and brings every open buffer into line, and
`remember()` writes the explorer's filter down with the rest of the view prefs, alongside a
project's untitled buffers as `prefs::Scratch` entries — by display name and the buffer's own text,
an untitled image capture dropped rather than carried — and its pinned files' tab keys;
`restore_files()` replays each scratch entry through `push_untitled()`, the same machinery `⌘N`
uses, before reapplying `active_file`. `remember()` also writes the chat tabs, as what each was
attached to, and **only where the attachment is a persistent conversation** — the host keeps no
other, so remembering one would revive a tab over an agent that is gone — the rule is
`features/chat.md`'s. It reads that mark off the project's work projection, so while
`work.agents` is empty it leaves `prefs.chats` untouched rather than writing an empty list: a
project is opened by asking for its preferences and its work in two independent round trips, and a
`remember()` landing between them would read the missing projection as "nothing was persistent" and
throw away a tab the blob was right about — the same guard `settle_persistent_chat` makes. The tab menu's handlers are `open_tab_menu()`,
`pick_tab_menu()`, the four `close_editor_tabs*` helpers — each of which skips a pinned file
outright, at the one place every bulk close routes through — `save_file()`, `open_rename_tab()`,
`toggle_tab_pin()` and `dismiss_tab_menu()`. `ui::tab_menu::rows(kind, pinned, restartable,
formattable)` is read by both the frame that draws the menu and the pick that resolves it, so
Pin/Unpin and a suppressed Close row never disagree about what row an index means. **Format** (after
Save) is offered only on a JSON, YAML or XML text tab (`tab_formattable`); `format_editor_tab()`
pretty-prints through `state/format.rs` (2-space indent) as one `replace_all` — one undo step,
dirtied, never saved — and on a parse error leaves the buffer alone and raises a `Files`
notification. YAML re-emit drops comments; JSON Lines is not offered.

`open_project_window` in `crates/kubiq/src/app/mod.rs` is the only place a window is created, so the
first window and "open in a new window" reach the same code. It seeds the registry, allocates the
window's letter — before the window exists — and each window owns its
own `AppState`. `focus_window` brings one to the front; `window_closed`, called from `main.rs`, drops
a closed window's slot so everything it held returns to history.

`WindowRegistry` in `crates/kubiq/src/state/windows.rs` is the process-wide half, held as a GPUI
global. It holds the projection — `replace_all` for a `ProjectList`, `apply` for one snapshot,
`forget` for a `ProjectForgotten` — and one `WindowSlot` per live window — its letter, the projects
open in it, and which of them it is pointed at. `register`, `open_in`, `activate` and `close` are the
four mutations. None of them closes anything: `open_in` answers whether the project existed to be
opened, and the others answer nothing, because a window emptied of projects is a window on the empty
state. `groups` computes the picker's three lists for one window, and `window_count` is what
`AppState::several_windows()` asks before drawing a letter anywhere. Every `AppState` subscribes with `observe_global`, so a move in one window
redraws the picker in all of them, and reads go through `WindowRegistry::read` rather than
`default_global`, which would notify the observers on a plain read and spin the frame. The registry
is pure logic and is tested without a frame in `crates/kubiq/tests/windows.rs`, which seeds it the
way the host does.

`state/when.rs` renders a row's relative time at draw time from `last_opened_at`, and
`state/prefs.rs` is the schema inside the opaque blob the host stores — one `ModeLayout` per
arrangement in the `ViewPrefs::modes` map, each carrying its region flags and a dock blob,
keyed by `RailMode::layout_slot()` — beside the files and folders a project reopens with, its untitled buffers (`scratch:
Vec<Scratch>`, a display name and the buffer's text) and pinned files (`pinned_files`), the point
size field kept for a downgrade's sake (`content_font_size`, parsed and ignored — it is where the
`4 -> 5` migration takes `InterfacePrefs.content_trim` from, the value of the most recently opened
project), whether its editors wrap (`editor_wrap`) and the text in
its explorer's filter (`file_filter`) — each new field `#[serde(default)]`, so a field costs the
schema nothing, `scratch` and `pinned_files` included. `ModeLayout::default_for` is what a mode with
no entry opens on: every region flag `false`, in every mode, because no region is furniture — `D94`.
**Nothing overrides that.** A right region the user left closed stays closed until the user's own
click reopens it. `AppState::settle_persistent_chat` (see the chat document) runs after a project's
layout settles and, if that project holds a persistent agent, attaches its seed chat tab to that
agent — but it queues the panel as `PanelEdit::Open`, which joins the group in the right region
without touching whether that region is on screen, so the tab is waiting there whenever the user
does open it rather than opening it for them.
The number is `3`, because one value in the blob carries a meaning that moves with the build: a
`rail_mode` of `Agents` names the column screen, and an older blob wrote it for the graph. That is
the one case a default cannot rescue — nothing is missing, and the value means something else — so
the blob is discarded whole, and `ui::dock::LAYOUT_VERSION` follows the number so the arrangement
inside it goes with it.

`crates/kubiq/src/ui/shell.rs` assembles the frame and nothing more: the mark and the titlebar in one
row, then the rail beside `AppState::dock()`, then the status bar, and — when one is up — the
project-settings overlay, the application-settings overlay, the login modal, or one of the window's
own menus over all of it: the tab menu, the new-pane menu, the new-agent menu and the titlebar's
overflow menu. Those are painted here rather than by the surface that opened them, because more than one surface
opens them and what there is to offer is the window's answer, not a page's — the new-agent menu is
`ui::agents::new_agent_menu`, raised by the agents screen's `+`, the IDE chat strip's and the
kitchen sink's bench alike. The onboarding dialog and its highlight callout are painted here too,
before the help-target layer ([`onboarding.md`](./onboarding.md)). The New agent modal is painted here too, on the same terms and above
the settings overlay: it is opened from the workbench, and a question left under an open page is a
question the user cannot see. The mark is drawn by `rail::mark`
in that first row so it sits in the corner above the rail rather than inside it. It fixes no
arrangement — everything between the chrome is the dock's.

`ui/dock/` is the adapter. `state/dock.rs` is the policy over the tree and draws nothing:
`PanelKind` names a panel — a pane id for a terminal, a tab key for a file, a knowledge-base
document's own tab key for a `Kb`, nothing at all for the rest — `class()` says which regions it may
sit in, `home()` where it opens and where one put back goes, `name()` is the permanent key a saved
layout is rebuilt from, `tab_key()` is the tab a file panel draws and `kb_key()` the tab a `Kb`
document panel draws — kept apart because every caller of `tab_key()` means "one of the project's
open files" and would find nothing among the documents — `is_drawn()` is the hidden-not-removed
rule, and `closable()` says whose tab offers a close. `is_drawn()` is asked against one `Visibility` — everything the window knows about itself
that a panel could care about — so a new rule is a field on that struct rather than another argument
threaded through the dock. All of it is pure logic and is tested without a frame in
`crates/kubiq/tests/dock.rs`, which is also what makes the cost of renaming a panel visible at the
moment somebody edits the string. `ui/dock/mod.rs` holds `WorkbenchPanel` — a `PanelKind`, a weak
`AppState` handle and a focus handle, and nothing else — whose render delegates through `body()` to
the area functions that already exist, so adding a panel is an arm of a `match` rather than a new
owner of state. `default_layout()` is the arrangement a window opens in — the IDE tree, or Git's refs / history /
changes / diff when that mode is what is being rebuilt — `add()` and `remove()` are
how a terminal's and a file's panel join and leave, `holds()` is what stops a panel a restored
arrangement already carries being added a second time, `enforce_placement()` puts back a panel
dropped where its class forbids, and `restore()` rebuilds a saved arrangement or answers that it
could not. `dump()` writes an item panel's payload through `file_payload()` and `rebuild()` reads it
back through `key_from_payload()`. That pair keeps the shape on disk in one place. A file and a
knowledge base document are both `PanelKind::Item(ItemKey)` (`state/item.rs`), saved under the one
name `kubiq.item`. The key tells the two apart: `ItemKey::is_doc()` answers for a document's tab key.
`rebuild()` also reads the two names used before the merge, `kubiq.file` and `kubiq.kb.doc`, as an
item, so an arrangement saved by an older build restores.
`ui/dock/skin.rs` implements the component library's
three renderer traits and draws every pixel the library would otherwise style: the tab strip at the
same height as `ui::kit::tab_strip`, the active tab marked on its bottom edge, the dot beside a tab,
the close wherever the panel allows one — through `ui::dock::close_panel()` rather than the group,
because the component library refuses to give up a region's last panel and Kubiq collapses the
emptied region instead — the drop indicator and the strips that resize a region —
and, at the right end of a tab strip whose group holds a terminal or the console, the `+` that asks
the host for a new pane and the chevron that asks for the menu of what else it could reach. The
control is the `NewPane` value `AppState::for_project` hands the skin: one closure per half, plus a
third — `AppState::is_pane_region()` — that answers whether a group is the pane region's, because a
group says which node it is and nothing about where it sits, and the control has to stay on the
strip of a region the user has emptied. The `+` is drawn only while that window holds a project. The
chevron crosses the same seam a tab's right-click does, and for the same reason: a tab's right-click
crosses it through the `with_tab_menu` builder and its `TabMenuRun` type, in
`crates/kubiq/src/ui/tab_menu.rs` — the one module every kind of tab's menu is painted from. The
skin cannot name `AppState`, so the tab's `PanelKind` and the click's point are handed across rather
than a file's key alone, and the window paints the menu over the dock. Kubiq writes no drag, no drop
geometry and no layout serialisation.

`AppState` holds the dock's half of that. `dock()` hands it to the shell; `regions_open()` and
`toggle_region()` are the titlebar's three switches, both going through the dock rather than a flag
beside it; `panel()` builds a kind's panel the first time it is asked for. Opening an empty region
is the gesture that fills it: the bottom starts a pane; the right in IDE opens a fresh chat tab and
in Git the changes panel; the left in Git opens the refs explorer. An empty left in IDE is the
exception, since the explorer panel is in the tree the moment IDE mode is entered, so opening a
closed left reveals it rather than spawning anything. The titlebar offers the left and right
switches in IDE and in Git (`WorkbenchState::has_side_panels`). `new_terminal()` is the titlebar's
own New terminal shortcut: it calls `toggle_region()` when the bottom is shut, and spawns a pane
itself only when the region was already open or was reopened onto panes still in it, so opening
onto true emptiness is never given two panes by two different callers. `reveal_pane_region()` is
the runner's version of the same errand and deliberately not `toggle_region()`: the pane it is
clearing the way for is what fills the region, so opening it must not spawn a shell beside that
pane. It switches to the IDE when the mode has no pane region (`RailMode::has_pane_region`), then
*queues* the open — `settle_pane_region()` answers it at the end of the frame, after
`settle_mode()` has forced the incoming mode's own regions and after `hide_emptied_regions()` has
had its say, because both would otherwise shut the region again in the same frame. A chevron beside it opens
the same new-pane menu the terminal `+` offers, with its shells and runnable tools. `open_new_agent_direct()` is
the titlebar's New agent shortcut: the `+` menu's first row with both the menu's first stage *and*
its `aim_start()` left out, so `Message::ConversationStarted` takes its unaimed arm and
`reveal_agent_for_mode()` places the answer. `open_teams_add_agent()` is
the Teams toolbar's, and the one that can aim somewhere other than the active project:
`pick_teams_create_menu()` answers its `MenuId::TeamsCreate` menu, at the `TeamsCreateStage::AgentProject` stage, by index into
`window_projects()`, and `start_teams_agent()` writes the chosen project into
`AppState::new_agent_project` *after* `aim_start()` has run, because `aim_start()` begins by
clearing the aim and the project is part of it. `take_startable_new_agent()` reads that override in
place of `project(cx)`, filtered against the projects the window still holds — a project let go
between the form going up and the user confirming it falls back to the active one rather than
sending a `StartConversation` with nowhere to land — and spends it at send time, so the next form
does not inherit it. A panel reaches the dock
through a `Window` and a message does not come with one, so both halves of a panel's life queue and
are drained in `render`: `settle_visibility()` builds each panel's `Visibility` and pushes
`is_drawn()` into it, along with the layout a file panel writes into its payload — pushed rather
than read back, because the dock asks both while `AppState` is mid-update — then `settle_layout()`
rebuilds a saved arrangement and puts the layouts it carried back on the files, then
`settle_panels()` drains the `PanelEdit` queue. `sync_file_panels()` squares the dock's file panels
with the incoming project's open files when the window changes which project it is pointed at,
because the files are a project's and the panels are the window's — and does the same for the
knowledge base's open documents (`KbState::docs`) in the same pass, on the same reasoning: `Kb`
panels for a project just left are queued to close, and one for each of the incoming project's
already-open documents is queued to open. That is the same
device the pending focus and the arrived files already use. A `DockEvent::LayoutChanged`
subscription enforces placement, then `hide_emptied_regions()` closes an edge region the change just
emptied — its last panel closed, or dragged to another region — before the layout is written down,
so what is remembered is what is on screen. It tells that apart from a region a caller just opened
empty on purpose (the left, above) through `region_had_content`: the flag it ticks per region on
every change, so the auto-hide only fires on the edge from holding something to holding nothing, not
on an emptiness that was already there. A restore is the one place that edge is armed by hand:
`settle_layout()` ends in `collapse_empty_regions()`, because the arrangement a project switch
installed is final and an open region it left empty is one the project on screen has no use for —
except a region the pending-panel queue is about to fill, which `collapse_empty_regions()` reads
off `pending_panels` and leaves unarmed, so a region a queued panel opens onto is never closed
before that panel lands. `layout_blob()` is what the subscription writes. A rail-mode switch is the same queue:
`set_rail_mode()` writes the outgoing mode's arrangement down through `remember_view()`, then hands
the incoming mode's saved blob to `pending_layout`, or — for a mode never arranged — queues its
`ModeLayout::default_for` flags as `pending_regions`, which `settle_mode()` forces on the frame. A
start is the same thing said by the host: the window opens on the IDE's default tree and learns
which mode the project was left in only when `Preferences` arrives, so `apply_preferences()` hands
that mode's blob to `pending_layout` and, for a mode never arranged, its `default_for` flags to
`pending_regions` and Git's own panels to `queue_git_furniture()` — a project left in Git opens on
Git's screen, side panels and all, rather than wearing the IDE's regions.

**The Explorer, IDE, KB, DB, Storage and API modes are lenses of one arrangement** (`inbox-unified-explorer` §5). A lens is
a rail mode whose `RailModeSpec::lens` is `Some(LensSpec)` (`ext/rail.rs`): an `admits` filter over
panel kinds and the node kinds it is home for. The base's six are in `ui/rail.rs`'s `lens`
module. Explorer admits every kind a lens governs. It is first in the rail's PROJECT group (`ctrl-1`)
and the mode a new project opens in (`ViewPrefs::default`). It was called All once. The saved id `kubiq.rail.all` (`RENAMED_IDS` in `ext/rail.rs`) and the link slug `?lens=all` (`parse_lens`) still read as Explorer. Its centre is the editor's, like IDE's
(`RailMode::is_editor`). IDE admits the file explorer, the outline, search, references and every item and database
tab. KB admits its explorer, the outline and documents. DB admits its explorer, the jobs, its tabs
and query files (`ItemKey::is_query_file`). API admits its explorer and its request tabs. Every lens writes its arrangement under the IDE's entry
(`RailMode::layout_slot`), so a switch between two lenses rebuilds nothing. `enter_rail_mode()`
skips the restore and calls `arrive_in_lens()`, which queues the lens's left furniture when the
window holds none. The tab the lens displayed comes back as in every other place
(`return_to_place()`). `PanelKind::is_drawn()` asks the lens filter for every kind
`is_lens_governed()` names, so a refused tab is hidden, not closed, and comes back in a lens that
admits it. In a lens the centre page steps aside for the open tabs the lens admits, and for no
others. A full mode draws no lens-governed panel. The arrangements KB and DB saved before the merge
are read once, by `adopt_legacy_lens_tabs()`: their tabs are queued into the shared arrangement
(`dock::kinds_in` lists a blob's panels), and the two entries are removed. An admin page saved there
under its old name opens its admin tab on that page (`dock::admin_pages_in`), as in a restored
layout. With two pages of one connection, the page its group displayed wins, and otherwise the
first.

**A hidden tab with unsaved changes stays visible as a mark** (§5.2). `AppState::tab_dirty()` says a
tab holds changes a close would lose: a file or a document with unsaved edits, or a table, object
or admin tab with a pending batch. `AppState::settle_hidden_marks()` runs after the visibility pass
and writes, per tab group, the hidden dirty tabs its strip lists (`skin::HiddenMarks`, shared with
the skin). A group with no tab on screen is not drawn, so its hidden dirty tabs go on the first
drawn group: the centre's first, else the first in any region (`dock::groups`). With no drawn group
at all, they go to `AppState::hidden_unplaced`, and the status bar draws the same mark. The skin
draws one `● N` mark at the right of the strip, in the warning colour. A press hands the tabs across the
`HiddenTabsRun` seam to `AppState::open_hidden_tabs()`, and `ui::tab_menu::hidden_overlay` lists
them by path. A pick calls `open_in_home_lens()`: `home_lens()` chooses the enabled lens whose
`home_for` names the tab's node kind, else the first enabled lens that admits the tab, else Explorer
(§8.2). The window moves to that lens and reveals the tab.

**One explorer draws every root a lens shows** (§6.1). `LensSpec::roots` names the root kinds
(`state/node.rs`'s `RootKind`: `Files`, `Kb`, `Data`, `Queries`, `Storage`, `Apis`). `ui::explorer::render_sections` draws one
section per kind. A setting per section decides whether it shows (`UiSettings::explorer_sections`,
`state/explorer/sections.rs`'s `SectionShow`). The settings page lists one row per section under
File explorer, each with `Auto`, `Show` and `Hide`. `Auto` is the default: the Databases and
Queries sections show only while the project draws the DB mode, and the Storage section only while
it draws the Storage mode. `Show` shows the section while its mode is off too. `Hide` never shows
it. The setting does not add a section to a lens that does not name it.

**A project has its own switch for each section of the Explorer lens** (`ViewPrefs::explorer_sections`,
`AppState::toggle_section`). Project settings, General, draws them as a strip of pills under the modes,
**Explorer sections**. The switch and the mode are independent: a project can hide the KB mode and keep
the Knowledge base section, or show the Storage section with the Storage mode off. The project's choice
comes before the app-wide setting. A section with no choice follows that setting. The last section on
stays on. The other lenses do not read it. The strip is not drawn while a project is created. The
lens asks for what each section on screen lists, whatever the modes are (`ask_sections_on_arrival`).

One section draws
alone, as its panel did before: `ui::explorer::render`, `ui::kb::render` or
`ui::db::explorer::render`. Several draw one above the other, each under a heading that folds it
(`ExplorerSections::is_folded`, `AppState::toggle_root_fold`). **The open sections share the panel's
height by a weight each** (`ExplorerSections::weight`, `1.0` when not set). A weight is a ratio,
not a pixel height, so a window resize keeps the proportions. A 6-pixel edge at the bottom of an
open section, with a border line always drawn and an accent line under the pointer, moves it against the next open section (`ui::explorer::section_edge`,
`ExplorerSections::drag_edge`). The drag keeps the pair's total height, and each section keeps at
least 48 pixels. The folds and the weights are one global record in the interface preferences
(`InterfacePrefs::explorer_sections`), kept per lens (`sections::lens_key`, the rail mode's id).
A section folded in the Explorer lens can be open in the DB lens. A lens with no entry reads the
flat record older builds wrote. Every project draws the same sections the same size, and a
restart keeps them. A fold is written at once. A drag is written when it
drops on the explorer. The workspace sections of the Explorer lens fold but do not resize. The
tab is titled for what it shows
(`ui::explorer::title`). The Explorer lens asks for what its sections list on arrival, as their own
lenses do. The IDE asks for the connections too, because it
admits the database tabs and a restored one waits for them. Entering a project runs its mode's
`on_enter` as a mode switch does, so a project that opens in a lens asks for what that lens lists.
Each ask is sent only while the host has not answered (`loaded`). A layout that names `kubiq.kb.explorer` or `kubiq.db.explorer` restores the one explorer.

**A lens filters the project files with its leaf rule** (§5.3). `LensSpec::leaves` takes a row's
project-relative path, whether it is a folder, and the KB folder sources inside the project
(`ui::explorer::kb_folders`, which reads `\` as `/` on both sides). The DB lens draws folders and
`.sql` files in any letter case (`state::item::is_query_path`, which `ItemKey::is_query_file` also
asks). The KB lens draws its in-project KB folders, the folders above them and the documents in
them. It draws the project files section only when the project holds such a folder. The IDE and
All lenses draw every file. `AppState::settle_explorer_leaves()` gives the tree the filter of the
lens on screen each frame (`ExplorerState::leaves`), and `drawn_rows()` and the keyboard's
`visible_rows()` both apply it. So the rows drawn, the rows the arrows walk and the index a scroll
is told are one list.

**A link and Reveal in Explorer choose a file's lens by one rule** (§8.2).
`AppState::lens_for_file()` takes the path, whether it is a folder, and the link's `?lens=`. The
first enabled lens that shows the node wins: the named lens, the current lens, the home lens of the
node kind (`Folder`, `File`, or `QueryFile` and then `File`), then Explorer. From a full mode the current
lens is skipped. A lens shows a file when it draws the project files root, its leaf rule passes the
path, and it admits the file's tab. `navigate()` asks it for `View::Ide` and `View::Explorer`.
`select_file()` and `select_file_temporary()` ask it too while a lens is on screen, so a file never
opens as a hidden tab. The KB lens draws project documents it does not admit, so a click on one
moves to the lens the rule chooses, normally the IDE.
Reveal in Explorer on a file tab is an explorer link, so it lands the same way, and
`reveal_explorer()` unfolds the project files section. Reveal on a knowledge-base tab keeps the
current lens when that lens draws the KB root and admits the tab, and moves to KB otherwise.

**An item tab draws a breadcrumb over its body** (§6.2). `ItemKey::crumbs()` gives the root's
label, then one crumb for each segment of the path. The root of a project file is "Files", of a
query store file "Queries", and of a KB document the source's name. `ui::item::breadcrumb` draws
the row (`theme::BREADCRUMB_HEIGHT`), with the last crumb in the text colour. A guest file has no
breadcrumb. A press calls `AppState::reveal_crumb()`, which takes the path Reveal in Explorer takes
for the source: a project path is an explorer link, a KB path goes to `reveal_kb_key()`, and a
query path goes to `reveal_query_file()`. That one keeps a lens that draws the Queries section,
else moves to the tab's home lens (`AppState::land_for()`), and unfolds the section. A crumb is not
a menu of its siblings. The database object tab has no breadcrumb.

**⌘P searches every source the lens on screen draws** (§8.3). The explorer's filter field is the
one field. `state::quick_open::scope()` reads its text: `f:` searches project files, `k:` KB
documents, `t:` tables and views, `q:` query store files, and `*` every source. With no prefix the
field searches the roots the explorer draws (`ui::explorer::roots`). The Explorer lens is the exception:
with no prefix it searches the project files alone (`AppState::quick_scope`), so the field stays the
tree filter there, as in the IDE lens. When the scope is the project files alone, the field stays
the tree filter. Any other scope, and any prefix, puts a flat hit list in
place of the sections (`ui::explorer::quick_list`), under a heading per source. Only what the window
holds is searched: the file tree and the KB trees as far as they are listed, the database tree's
loaded tables and views, and the query store listing. A needle under three characters finds
nothing. With no project files section (the KB lens with no in-project folder) the field sits at
the top of the explorer. Down and Tab step the hit cursor (`WorkbenchState::quick_cursor`), Enter
opens the hit under it, and Escape clears the field. `AppState::pick_quick_hit()` clears the field
and opens the hit (`open_quick_target()`): a file through `navigate()` and so `lens_for_file()`, a
document through `click_kb_row()`, a table through `open_db_node_table()`, and a query file through
`open_query_file()`. Each of the last three first keeps a lens that draws the source and admits
the tab, else moves to the tab's home lens (`land_for()`). There is no `o:` prefix and no bucket
search, because the window has no object store source yet.

**The workspace is a third axis beside the lens and the node** (§11, Phase 2 batch A). A link to a
project file or folder may name a workspace after the project: `kubiq://<project>@<workspace>/files/<path>`.
`Destination::workspace` holds it, and `state/nav/text.rs` prints and reads it. The stable spelling
is the workspace's root id, and the main workspace's root id is the project's own. A branch name is
read too, with its `/` written `%2F` (`feat%2Fstorage`). A store query, the KB and the databases
are project-scoped, so a workspace on their links is not a link. `AppState::navigate()` resolves the
name (`resolve_workspace()`: a root id of the project, else a branch in the host's rows, an open
root's head or the catalogue's records), switches to that workspace through `switch_workspace()`,
then arrives as before. A link with no workspace lands in the workspace on screen. A linked
workspace's own id still names that workspace, as links written before Phase 2 did.
`AppState::link_text()`, which **Copy link** uses, writes a file link of a linked workspace as
`<project>@<root id>`. `NodeUri` carries the same slot. Project files and query files in the
project follow the workspace pill, because each root has its own tree. The in-project KB folders
follow it too: `ui::explorer::kb_folders()` reads the KB sources against the main workspace's
folder, so the KB lens's leaf filter names the same relative folders in every workspace. KB sources
outside the project, the connections and the query store are the project's. The item breadcrumb's
root reads `Files ⎇ <branch>` while the item reads from a linked workspace or from one not on screen.

**An item tab keeps the workspace it reads from** (§11). Each root keeps its own arrangement, so a
tab normally reads from the root on screen. **Open in ⎇ <name>** on a project file's tab opens the
same path as a tab of this arrangement that reads from another open root: `ItemKey::workspace`
names that root, and the tab is `PanelKind::Item` of that key. The buffer lives in that root's
editor (`AppState::read_in_root()`), so the bytes arrive and the save goes through the root's own
`ReadProjectFile` and write. No message changed. That buffer is a backing buffer
(`OpenFile::backing`): it is not a tab of that root, so a switch to the root opens no panel for it
(`sync_file_panels()`) and the root's `open_files` does not write it down. Opening the same file
from that root makes it a tab of the root. `PanelKind::tab_key()` answers `None` for such a
tab, so the panel sync and the file activation of the root on screen leave it alone. A mode switch
and an arrangement restore keep it all the same (`settle_layout()`). The tab wears
the branch mark: its title reads `⎇ <branch> · <name>`, with a tooltip, and its git colour comes
from that root's tree (`AppState::item_branch_mark()`, `root_label()`). Its right-click menu is
**Hide**, **Close** and **Save**, then the workspace rows (`AppState::tab_workspace_rows()`, after a
separator): **Follow** re-points it to the same path in the workspace on screen
(`follow_item()`), and one **Open in ⎇ <name>** row stands for each other open root. Follow refuses
with a toast when the shown tree lists the folder and the file is not in it
(`explorer::is_listed_absent`). A tab of the root on screen offers the Open in rows only. Hide
takes the tab alone and keeps the backing buffer with its edits (`hide_foreign_item()`). Close
also drops the backing buffer, and refuses with a toast while it has unsaved edits
(`close_foreign_item()`). ⌘S writes it to its root (`save_foreign_item()`). A save that cannot go
out says why in a toast. A breadcrumb crumb reveals the path in the tab's root
(`reveal_crumb()`). The saved layout writes `workspace` beside the tab's `key`
(`ui::dock::item_payload`). A payload with no `workspace`, as every older layout wrote, is a tab of
the root on screen. A restored tab whose root is not open opens that root in the background
(`AppState::open_root()`, `ensure_item_root()`) and reads its file there
(`settle_foreign_items()`). A tab whose root the window cannot open, for example a removed
workspace, says so in place of its buffer (`item_root_unavailable()`). A link that names a
workspace no root answers to lands in the workspace on screen and says so in a toast
(`navigate()`). "Open workspaces" are the roots the window holds: the one on screen and those kept
in the background after a switch.

**In the Explorer lens each open workspace is a root** (§11, batch B). With two or more open
workspaces, `ui::explorer::render_sections()` draws a files section per workspace
(`AppState::explorer_workspace_roots()`, the one on screen first), each under a `⎇ <branch>`
heading that folds it (`WorkbenchState::folded_workspaces`, memory only). The shown workspace's
section is the explorer as before, with its header, filter and menus. The section of another
workspace draws that root's tree read only (`workspace_section()`): a press on a folder opens it in
that root (`toggle_folder_in()`), a press on a file opens a tab that keeps that workspace
(`open_in_workspace_section()`, the batch A tab), and the right-click menu offers **Open** and
**Compare with ⎇ <shown>** on a file (`workspace_row_menu_rows()`). The filter reaches the shown
workspace's section only. The shared sources follow under one `SHARED` label, each under its own
heading as before. With one open workspace, and in every other lens, the explorer is unchanged.

**Compare with ⎇ <name>** opens a diff of a project file against the same path in another open
workspace. A file row of the shown tree offers one row per other open workspace after **Open diff
vs HEAD** (`ExplorerMenu::compare_with`, `ExplorerAction::CompareWith`). A file tab of the shown
workspace offers the same rows in its right-click menu. A tab of another workspace offers
**Compare with ⎇ <shown>** only (`item_compare_targets()`). `AppState::open_compare()` opens the
file in the shown workspace if it is not open, reads it in the other root (`read_in_root()`), and
opens a tab of `Subject::Compare(<other root>)`, key `compare:<root id>:<path>`, title
`<name> · compare`, in the shown workspace's editor. `settle_compares()` waits for both buffers,
then computes the diff in the window (`devtools::diff::line_diff`, the other workspace's text as
the old side) and draws it with the diff viewer. A side that fails fails the tab with its reason. A
side whose workspace the window cannot open, for example a removed one, fails the tab too.
No message changed.

**The bar menus are one list each, and the list carries its own actions** (`T-267`).
`crate::ui::menus` is that list: a `MenuEntry` holds a label, an icon, a tooltip, an `enabled` and
a `visible` predicate, an optional nested `submenu`, and the closure the row runs. One walker —
`menus::overlay` — turns a `Vec<MenuEntry>` into the `kit::context_menu` every one of them is
drawn with, and `menus::flatten` is what an index means: invisible rows dropped, a submenu
laid out under its parent. Reordering a menu is moving a line and removing a row is commenting one
out; nothing reads a row list twice, so a row and the action behind it cannot drift apart.

Each of the five — new-project, new-pane, overflow, remote and hidden-agents — keeps the same
three-verb shape (`AppState::open_*_menu`, `pick_*_menu`, `dismiss_*_menu`) and the same
`MenuId` + anchor-point device: `WorkbenchState::overflow_menu`, `remote_menu` (no `pick_remote_menu`: it has no
indexed pick, its overlay is `ui::overflow_menu::remote_overlay`), `new_pane_menu`,
`new_project_menu` and `hidden_agents_menu` each hold the point their chevron opened at. The run
chevron shares the device (`WorkbenchState::run_tool_menu`, `MenuId::RunTool`) but is not one of the
four: its overlay is the run picker above, a filter field and not a flat list. Every
`pick_*_menu` is one call to `AppState::pick_menu_row`, which resolves the index against
`menus::entries` — the very list the overlay drew — and runs what it finds; a heading, a hairline
or an index past the end does nothing. The overlays (`ui::overflow_menu::remote_overlay`,
`ui::new_pane_menu`, `ui::new_project_menu`, `ui::hidden_agents_menu`) are a `let Some(at)` and one
call each, painted from the window root beside the tab menu, for the same reason: the titlebar
draws the chevron but does not own what the menu offers. The overflow menu is the exception. The
titlebar's right strip draws it as its More panel, because the panel also holds the controls the
strip has no room for. Its rows still come from `menus::entries`.

**A bar menu is an extension container** (`D177`, `D178`), the third after the settings nav and the
rail. `ext::menu` holds a `MenuBlockSpec` — an id, the menu it belongs to, and an
`fn(&AppState, &App) -> Vec<MenuEntry>`. A *block* rather than a row is the registered thing
because a menu's rows are not a fixed list: the shells are the machine's, the hidden agents are
whatever is running. The base registers exactly four blocks, one
per menu, and a second edition inserts, reorders or removes blocks on the
`kubiq_app::Contributions::bar_menus` registry it is handed — with every base builder in
`ui::menus` `pub`, a replacement block that wants the base's rows minus one calls it and filters.

**The run picker has a container of its own: the runner kinds** (`ext::runner`). A discovered tool
carries the id of the runner source that found it, and a `RunnerKindSpec` per id says what the
picker calls the kind and which icon marks its rows. The base seeds `make`, `just` and `mise`;
a runner no kind was registered for is drawn with a generic icon, not dropped. The registry is
`kubiq_app::Contributions::runner_kinds`, installed beside the other three before the first window.

**A drone-served project's carriers are a container too: the origin carriers** (`ext::origin`). An
`OriginCarrierSpec` gives a carrier's kind — what a project origin's `via` names — the targets the
project dialog's Remote panel lists beside the SSH profiles, which saved remote it claims as one of
its drones (so a folder picked on that drone becomes a local project pinned to it), and the hook that
launches or adopts the drone when such a project opens. The base registers none; the registry is
`kubiq_app::Contributions::origin_carriers`. [`drone.md`](./drone.md) owns what an origin is.

The rest is one module per area: `rail.rs`, `titlebar.rs`, `project_menu.rs`, `status_bar.rs`,
`size.rs`, `explorer.rs`, `editor.rs`, `terminal.rs`, `empty.rs`, `chat/`, `agents/`, `teams/`
and `board/`, with `work.rs` beside them for the one thing all three of the last draw. The project picker is
its own module rather than a `Picker`, because a project row carries actions and a confirmation and
is not just a value. The clone modal is `ui/clone.rs` on `kit::modal_sized`, over `state/clone.rs`
(`CloneState`, `CloneMode`, and the notes `stage_note()` and `clone_error_note()` turn a stage or an
error into a line) with `app/clone.rs` carrying the traffic and linking `receive_repo()` into the
`app/wire.rs` chain. It reuses the kit and nothing else: `kit::menu::Picker` for the connection and
for the branch, `kit::field` for the filter and the URL, `kit::check_box` for ephemeral and shallow,
and `app/projects.rs`'s own `choose_folder()` for the destination. `state/navigator.rs`'s `rows()`
short-circuits on `parse_repo_url` the way it already does on a `kubiq://` link, into a `Group::Clone`
of one row; `NavRow` carries an optional `action` that `app/nav.rs`'s `press_navigator()` checks
before it looks a destination up. `AppState::project_holds` takes `cx` and its `Holds` carries
`ephemeral`, which is what raises the discard confirmation on the picker's row, and `agents`, which
is every conversation `Conversation::running` answers yes for — a live harness, not an unloaded or
ended transcript. That ephemeral flag is read off `ProjectSnapshot::ephemeral` rather than worked out
from the record: the host answers with the same test it deletes by, so the warning and the deletion
cannot disagree.
The indexing level is `ui/settings.rs`'s `index_level_choice()` for the application-wide default
and `ui/sink/project.rs`'s `index_row()` for a project's override, both drawn with `choice_pill`;
`app/settings.rs::set_index_level` and `app/projects.rs::set_project_index` are the traffic, the
second sending an `UpdateProject` carrying only an `IndexChange`. The host resolves the two into
one answer in `coordinator.rs::index_level` and acts on it in `settle_index`, which is called
whenever either could have moved. The index itself is `crates/kubiq-host/src/index/`: one thread
owning one open index per project, fed by the same walk content search runs and by the watcher's
own batches, handing out a read handle that carries no writer. It lives in a host-owned `index/`
directory beside the interface's `ui/` workarea, which Forget and the orphan collector already
remove.

Project settings' General page carries the rail's badge override: a three-character field,
`AppState::project_initials_input`, clamped as it is typed rather than only on Save. Empty is "no
override" and leaves the badge on the name's own first letter, the way it always read; a value
wins outright, in both the header's own preview mark and — once saved — the rail's badge in
`ui/rail.rs`'s `project_badges()`. `fill_project_form` prefills it from `ProjectRecord::initials`
on open; `commit_project_settings` sends it as `Message::SetProjectInitials` alongside the
`UpdateProject` for an existing record. A project still being created has no record yet for an
override to belong to, so the field is not prefilled and nothing is sent for it until the project
exists and is edited again.

The same dialog's own search excludes are `ui/sink/project.rs`'s `search_excludes_row()`: one
removable row per pattern, an `Add folder…` button that raises the native chooser and relativizes
the chosen folder against the project's own root (a folder outside it, or the root itself, is
silently dropped), and a field that commits a typed gitignore-style pattern — `*.log`, `**/build`
— on Enter. Every add or remove, and the explorer's own `Exclude from search` / `Add to search`
menu picks, all go through `app/projects.rs::set_project_search_excludes`, which sends the whole
list in one `UpdateProject` and applies the snapshot at once rather than waiting on the host's
echo.

The same dialog's Hidden entries row is `ui/sink/project.rs`'s `hidden_row()`. It lists the project's
hidden names and patterns, each with a remove button, and a field adds one. It sends the whole list
in one `UpdateProject.hidden` through `app/projects.rs::set_project_hidden()`, at once, the same way
the excludes go. The list changes what the explorer draws. Search and the index do not read it
([IDE mode](./workbench-ide.md) states the rule).

**The dialog is also where a project says which repositories inside it are its business.**
`repos_row()` draws a Repositories section under the excludes: the project's own repository first,
always managed and with no switch beside it — it is the repository the project *is* — and then one
row per repository the last working-tree walk found inside it, each with a tick box and a
`submodule` tag where the outer repository pins it. A nested repository starts **ignored** (`D112`):
ticking it sends the whole list through `app/projects.rs::set_project_managed_repos`, the same
immediacy the excludes get, and the host redoes the observation at once so the tree and the Git
screen follow without a restart. The rows come from the window's own `OpenProject::git_repos` — what
a walk found, not what the shared record says — so the section tells a project this window holds
without showing that it has to be opened before it can be listed.

An ignored repository is not drawn faintly or filtered late: the host never opens it, so it has no
status to carry. Its folder gets no branch chip, no badge of its own, and not even the untracked
mark the outer repository would otherwise give it, because the folder of every repository found is
dropped from the outer repository's account either way. `ExplorerState::apply_git` takes only the
managed ones into `git_repos`, which is the boundary it draws a branch on and the place inherited
status stops. The row of such a folder draws the branch icon only, and the branch name is in the
icon's tooltip, so the folder's name keeps the width.

Project settings is `ui/sink/project.rs`: the sink draws it on the page, the
shell paints the same dialog over the window when a project is being created or edited. Application
settings is `ui/settings.rs`: the titlebar's gear raises it, `state/settings.rs` holds the overlay
and the Ui-layer schema, and a toggle sends `SetSettings`. Its Command line section is
`ui/settings.rs`, `command_line()` — the row and its button — over `candidate_list()`, the
directories the host considered; `app/settings.rs` is the traffic, `ask_cli_shortcut()` out and
`apply_cli_shortcut()` back, with `set_settings_nav()` asking a `Query` whenever the section is
opened. `SettingsState::cli` in `state/settings.rs` holds the answer, and it is `None` until one
arrives, which is what lets the section say it is looking rather than say there is no shortcut. Its
Assistance section is `assist()`, and it reads the same way for the
same reason: `SettingsState::assist` is `None` until `Assist` answers, so the chip says it is
checking rather than say there is no backend. The backend choice is `assist_provider_picker()`, a
`Picker` — Off, On-device, then one entry for each provider configured below — and the On-device
entry is the only one `AssistInfo::switchable()` gates, drawn disabled with a reason unless the
backend is available or off by the user's own choice. It is the only one, because a machine whose
local model is not there must still be able to switch *away* from it: gating the row would strand a
user on a backend that cannot answer. One `setting_row` follows it — `Name conversations`, a
`check_box_if` on `AppState::toggle_auto_name_conversations`, which writes the Host layer like the
provider row above it because the host is what does the reading. It is disabled, with a reason,
while `assist` is `Off`, since a naming runs through that provider and nothing else, and the control
that would make it run is the row directly above, so nothing is trapped by it. No second provider
picker: a naming is the fast model's work at whichever backend is selected. The sentence under the
row is the host's own, and the interface authors no sentence about a platform. The
half that knows anything about a path is the host's `crates/kubiq-host/src/cli_shortcut.rs`:
`handle()` takes the action, `candidates()` and `install_dir()` decide where, `script()` writes the
launcher, `marked_target()` reads the marker line, and `state()` is the answer all three actions
share. Its tests cover the three things that would be silent if they broke — the script is written
marked and executable, a bundle is launched through `open -a` where a bare binary is exec'd, and
remove takes Kubiq's own file and leaves a foreign `kubiq` alone. Shell integration mirrors it: the
section is `shell_integration()` in `ui/settings.rs`, registered under `ids::SHELL_INTEGRATION`
only when `cfg!(windows)`; `ask_shell_integration()` and `apply_shell_integration()` in
`app/settings.rs` are the traffic, `SettingsState::shell` holds the answer, and the host half is
`crates/kubiq-host/src/shell_integration.rs` (behind `desktop`) — `install()`, `remove()`, `marked()`
and `state()` over a caller-supplied `Software\Classes` key, so its tests write under a throwaway
key rather than the user's real menu. Shared primitives are in `ui/kit/`;
the conventions behind that split are `tech/ui-and-design.md`'s.

The providers are a `record_list` titled "API providers", one `ai_provider_row()` each: the name
and the kind, a badge saying whether a key is filed and another saying no model is chosen, and Test,
Edit and Remove icon actions. The section bar carries the primary `Add provider…`. Add and Edit
drill into `ai_provider_detail()`, one `detail_page` for both, with its boxes drawn by `text_field`.
Remove is a `delete_control` in its footer, confirmed in place, because the record's key goes with
it. An add asks for kind, name, endpoint and key
alone. Writing the record is what files the key and makes the host list that provider's models, so
an add has no model question to ask and needs none: by the time Edit opens there is a list to choose
from. Each of the two model rows is a `model_row()` — a box, then a `model_picker()` over what the
provider answered, then one Refresh, the only place `ListAiModels { refresh: true }` is sent. **The
box is the field and the picker fills it**, rather than the picker being the only way in, because a
provider that will not list its models must still be usable: Azure OpenAI addresses deployments
rather than models, and a listing can fail at a proxy or on a key scoped to inference alone. An
empty smart box means the fast model, which is what its picker's first row writes. The key box is empty every time the form opens, because
the host never sends a key back and this half has none to draw; on an edit that same blank box is
the only way to say keep the one that is filed. A provider with a key and no model is a real record
in between, and its row is where that reads.

`ai_test_group()` is the reason a suggestion streams at all. It sends `SuggestSubject::ProviderCheck`
for the fast or the smart model — a `choice_group` picks which, the Smart option disabled with a
reason where no smart model is configured — and appends each `SuggestChunk` to the answer it draws,
so a user who has just typed a key watches a first token arrive instead of a spinner, which is the
whole of what the test is for. The `Suggestion` that ends the id replaces the accumulated text with
the host's trimmed whole. A failure is a `status_line`. Leaving the page or pressing Run again sends
`CancelSuggest` for the id in flight, so a provider nobody is watching stops being read.

`app/settings.rs` carries that traffic: `set_assist_provider()`, the
`open_ai_provider()`/`save_ai_provider()`/`close_ai_provider()`/`remove_ai_provider()` group,
`refresh_ai_models()` and `run_ai_test()` out, and `receive_assist()` in `app/wire.rs` back, which drops any suggestion whose id is not the
one the interface minted before it asked. `GetAssist` goes once on attach and again whenever the
provider changes, because availability is asked and never inferred (`D84`); `GetAiProviders` goes on
every arrival at the section, so a provider written from another window is drawn without a restart.
A refusal is an `AiProviderError` in the Assistance section's own scoped banner rather than a dialog
of its own, because nothing was changed on the way to failing.

Vim mode is split the way the rest of the window is not: a pure command set in `state/vim/`
(`step.rs` for the dispatch, `motion.rs`, `object.rs` and `search.rs` under it) that takes a `&str`
and a byte range and answers with a list of `Effect`s, and one driver in `app/vim.rs` that connects
it to a real input. The engine names no gpui at all, which is what lets `tests/vim.rs` drive the
whole command set with plain strings and no window. The driver registers
`App::intercept_keystrokes` — not `observe_keystrokes`, which fires after dispatch and cannot
consume anything — resolves the focused input through the component's `WindowExt::focused_input`,
and applies the effects through `set_selected_range` and `replace`. Undo and redo are the exception:
the component's undo stack is not reachable, so those two go back out as its own actions.

State types live under `crates/kubiq/src/state/`: `workbench.rs` for the rail mode, the open menu, the
project settings dialog, the application settings overlay, what was typed into the picker's and the
explorer's filters, and the menus that came later — `MenuId::Size` for the status bar's size
popover, `WorkbenchState::size_presets` for the pill row it and the Size settings section share and
`WorkbenchState::size_prompt` for the `SizePrompt::Save` / `Rename { name }` naming question both
raise, `MenuId::ViewerKind` for the file-kind chip beside it, `MenuId::Tab` with the tab's `PanelKind` and anchor in
`WorkbenchState::tab_menu` for a tab's right-click, `MenuId::NewPane` with its anchor
in `WorkbenchState::new_pane_menu` for the new-pane control's chevron, `MenuId::Overflow` with its
anchor in `WorkbenchState::overflow_menu` for the titlebar's own chevron, `MenuId::HiddenAgents`
with its anchor in `WorkbenchState::hidden_agents_menu` for the narrow chevron beside New agent —
all four with their rows in `ui::menus` rather than here, because a row carries the action behind
it — and `MenuId::Kb` with its row
in `KbState::menu` for the KB explorer's right-click — its own id rather than `MenuId::Explorer`
reused, because both panels can be on screen and only one menu is open; `settings.rs` for the Ui-layer
schema, the overlay's nav, and how a blob is read;
`explorer.rs` for the tree, the list, the keyboard and the right-click menu, drawing through the
shared chrome in `ui/kit/files.rs`; `editor.rs`
for the open files; `logs.rs` for the console's filter; `work.rs` for one project's work as the host
describes it; `agents.rs` for the columns' view of that work, `teams.rs` for the graph's;
`board.rs` for the board's.

`state/work.rs` is the projection and nothing else: the sessions, agents and tasks of one project as
the window last heard the host describe them, and a flag saying whether it has heard at all. The
records are `kubiq_proto::work`'s own, carried across the bus rather than rebuilt beside it.
`replace_all()` takes a `WorkList` whole; `apply_task()` and `apply_agent()` replace on id and answer
whether the record was new, which is what tells the arrangement there is something to find a place
for; `forget_task()` answers whether there was anything to drop. Replacing on id is the property the
whole family rests on — a projection that appended on a re-send is the duplicate-card bug. The
questions the two screens ask of the records live here too, because the host has no use for them:
`members()` is the agents serving a task, `now()` picks the one it speaks through, `pulse()` reduces
everything happening in a task to the state its card's edge carries, and `count()` is what the status
bar counts by bucket. The free `fraction()` and `tokens_label()` are two values a card prints, worked
out at draw time for the reason `state/when.rs` renders how long ago something was rather than
storing it.

`state/file_picker.rs` is the picker itself, and nothing in it reads a disk. `PickerRequest` is the
whole of what a caller says — owner, title, root, prefilter, kind, count, commit and modality — and
`FilePickerState::open` roots the forest it was handed at the requested folder, opens the top of it
and holds the rest: the view, the filter, which folders are open, what has been picked in pick order,
and the size the corner drag has put it at. `rows()` is the only thing the screen reads, and it
arranges the same set two ways. The forest is handed in rather than fetched — `PickerNode` is the
shape a `DirListing` becomes — which is what lets the sink raise a picker with no project open, and
it can also grow after the picker is open: `set_forest` replaces the whole top level on a re-root,
and `fill_node` gives one folder real children once an answer for it lands. `PickerNode::dir_unfetched`
is the placeholder a folder holds until then — `needs_load()` tells it apart from one already
listed, and `expanded_needing_load()` is what a caller asks to know which open folders still owe a
listing. `readable`, `hidden` and `truncated` ride on every node for the same reason `size` does:
an entry a source could not open draws dim with no twisty and does not accept a click,
`show_hidden`/`set_show_hidden` is the toggle that keeps a dotfile like `.config` reachable while
keeping one off by default, and a folder's own truncation is a row's mark rather than a silent
under-count. `crate::app::host_browse` is the one caller that fills a forest this way today, over a
remote host's filesystem before any project exists on it — see the Behaviour section above and the
host browse family (`tech/transport-contract.md`) — walking the tree straight from an already-loaded
explorer's `forest_from_explorer` still needs none of it. A child's path joins with the separator
its parent uses, since the host runs Windows or Unix independently of this window; the host strips
the verbatim prefix before a path ever reaches the wire (`crates/kubiq-host/src/host_path.rs`).

`AppState` holds `file_picker: Option<FilePickerState>`, `picker_filter` and `picker_scroll`, because
exactly one dialog may be up per window and the field above its rows is one of the window's like every
other. `open_file_picker` empties that field, raises the dialog and gives the field the keyboard;
`press_picker_key` hands one key to `FilePickerState::press` and acts on the `Pressed` that comes
back — scrolling the cursor into view, committing, dismissing, or answering false so the key goes on
to whoever else wants it. `ui::file_picker::key_bindings` is where the keystrokes are named, and it
is called from `install_key_bindings` **after** `gpui_component::init`: the library's input binds the
arrows, `enter` and `escape` for itself at the deepest node in the tree, so each key is bound twice —
once for the dialog, once for the field inside it — and the second predicate wins the tie by being
registered later.

`click_picker_row` asks the picker what the click meant and commits on the spot when the request said
a single pick is final on it; `commit_file_picker` and `cancel_file_picker` take the dialog down and
route the answer by `PickerRequest::owner` — the sink's page, the composer's attachments (taken as
`picked_with_sizes()`, so a tag knows how big its file is without anything reading a disk), and
`PickerOwner::HostProject`, which sends `AddProject` to the host `AppState::host_browse` names
rather than writing back into any field of the picker's own, and `PickerOwner::KbFolder`, which
folds the chosen folder into the "Add source" form instead of sending anything — a source is
committed when that form is confirmed, as one whole-list `SetKbSources`. `ui/file_picker.rs` draws it, painted
from `ui/sink/mod.rs` for the same reason the modal is: where a dialog is asked for is not where it
is painted. `crates/kubiq/tests/file_picker.rs` asserts every rule above with no frame at all, over
the sink's own fixture tree.

A row keyed by a ULID takes its element id from `ui::eid`, or `ui::eid2` for a row two ids deep like
a step inside a task, because a ULID is not a `u64` and the tuple form the rest of the window uses
cannot carry one. That convention is
[`../tech/ui-and-design.md`](../tech/ui-and-design.md)'s.

`state/nav.rs` is the value and everything pure about it: `Destination`, `View`, `Locus`,
`same_place()` which compares everything but the locus, `persistable()` which is false only for a
chat, `label()`, the `History` stack with `record()`, `back()`, `forward()` and `peek()` over a
`Fate` predicate the caller supplies, the `Bookmark` record — serialised with its destination as
text, so what keeps an old bookmark readable is the parser rather than a set of serde variant names,
and one that no longer parses is dropped alone rather than costing the blob — and `resolve_anchor()`.
`state/nav/text.rs` is the `kubiq://` form: `Display`, `FromStr`, and `resolve_relative()` for a link
written inside a document, where `..` pops because a document holds paths a human wrote while the
host only ever holds paths it handed out; `split_line_suffix()` reads a `:line[:col]` suffix and
`file_link()` an absolute path or `file://` URL. `AppState::follow_link` (`app/editor.rs`) is the
one link policy: a file link goes through `project_relative` to `navigate()`, or to
`open_guest_file` plus `reveal_ide` for its line; a web link raises `FileDialog::OpenUrl` unless
`WorkbenchState::url_choice` holds an unexpired answer (`BROWSER_REMEMBER`, an hour). A link of a space goes
through `open_space_link()`, which keeps its answers by instance and site (`D346`). `app/nav.rs` is the router. `current_destination()` matches
the rail mode, reads the screen's own selection and asks `where_locus()`; `navigate()` resolves the
project — handing the whole destination to another window's `AppState` and raising that window when
it is the one holding the project — sets the rail mode, calls one `reveal_*`, and keeps the
project's recents, which is why they are kept in exactly one place. `settle_nav()` runs once a frame
from `Render` beside `settle_board()` and is the single push site, with no `cx.notify()` of its own
or the frame spins. `reveal_ide()` brings a tab forward through `PanelEdit::Reveal`, turns a markdown tab's layout from
Preview to Source when the locus names a `Line` or a `Span` — not for `open_search_hit()`, and not for an `Anchor`, a
heading slug that the preview draws. `reveal_in_preview()` scrolls a preview to the block of the locus. It drives the buffer's `set_selected_range` — the
same call every vim motion scrolls its caret in with — stashing `pending_goto` for a file whose
bytes have not landed. `app/editor.rs` applies that goto once the contents arrive, after any
reload restore rather than folded into it, so the asked-for line wins the caret instead of being
scrolled back by the restore. `mark_bookmarks()` runs on the same arrival,
re-stamps what moved and lights what it found through one `TextDecorationCollection` per buffer.
`open_task_chat()` in `app/board.rs` is a `navigate()` call.
`ViewPrefs` carries `bookmarks` and `recents`, both defaulted and written through `store_prefs()`;
`graph_scroll` on `AppState` is the tracked handle a `Viewport` locus reads and writes.
`state/navigator.rs` builds the rows in a free `rows()` naming neither `AppState` nor a window, and
`ui/navigator.rs` draws them `deferred` and `anchored` off the titlebar's field, with the key
context and every handler on the **field**, because the keyboard is in the input inside it and a
deferred panel is nowhere on the focus path. The list hangs from a zero-sized absolute box at the
field's bottom-left corner rather than from wherever the layout put the deferred child: `anchored`
reads its position from that, so the list drops just under the field with its left edge on the
field's, instead of landing in the middle of the centred row and covering the text being typed. `ui::on_link()` is the one handler
`ui/viewer/markdown.rs`, `ui/conversation/mod.rs` and `ui/board/form.rs` each hand to their
`TextView`. `crates/kubiq/tests/nav.rs`, `tests/nav_text.rs`, `tests/bookmarks.rs` and
`tests/navigator.rs` assert all of it without a frame.

## Failure

| What happens | Result |
|---|---|
| A filter matches nothing | The panel says nothing matches; the filter field keeps what was typed. Hits still filling in the background appear as their listings land |
| Every edge region is closed | The rail, titlebar and status bar remain; the centre region fills the dock |
| A region is closed while it holds the console | The console goes with the region and comes back where it was left. Nothing leaves the tree |
| The console's tab is closed | It leaves the arrangement, and the new-pane menu's `Logs` row is what brings it back |
| The user empties a region by closing its last panel or dragging it out | The region closes itself; the titlebar's switch for it reads as closed |
| A project's saved arrangement leaves an edge region open with nothing in it | The region is collapsed as the restore settles, the same as one the user just emptied |
| The user opens an empty side region from the titlebar | It fills with the mode's own furniture for that side — Git's refs or changes, KB's documents, Tasks' task, Agents' list — or, where the side is the chat's home in that mode, with a fresh chat tab attached to nothing |
| The user opens an empty side region a mode has no furniture for | It stays open and empty — whatever was there was dragged away on purpose |
| A panel is dropped in a region its class forbids | It is moved back to its home region on the same edit, so the drop reads as refused |
| A saved arrangement is from another version, or is unreadable | It is discarded whole and the window opens on the default arrangement |
| A saved arrangement names a pane the window still holds | The pane comes back where it was — its group, its split and its tab position |
| A saved arrangement names a pane the window does not hold | The panel is dropped and the tree normalises around the gap. Layout persists; harnesses do not |
| A saved region's every panel was dropped | The region is installed empty, at the size and open state the blob says. The tab strip is still where a pane is opened from |
| The pane region is opened with nothing in it | A pane is started in it, the platform's default shell, as a bare click on `+` would |
| The last project in a window is closed | The window stays, on the empty state. Its harnesses are killed with the project, and what it remembered is written down |
| A project with terminals or running agents is closed | The row asks first, and closes only on a second, explicit click |
| A project with live HTTP publishes is closed | The window sends `StopPublish` with no id, and the host stops every publish of that root. A sibling workspace keeps its own (`D260`) |
| An ephemeral project is closed | The row says the clone will be discarded and closes only on a second, explicit click. The host deletes the folder when it forgets the record |
| A clone is cancelled, or fails | The modal names the reason and stays open with what was typed. The partial destination is removed, and no project appears |
| A repository URL is pasted that is `ssh` | The clone runs over ssh with the agent and the keys in `~/.ssh`. When no key is accepted, the modal says so and says that a key with a passphrase must be loaded in the agent. When the host is not in `~/.ssh/known_hosts`, the modal says to connect once with `ssh` |
| A connection's provider has no repository listing | The modal says the provider is unsupported. A pasted URL still works, because it needs no connection |
| The repository listing is cut short | The modal says so, and a filter that matches nothing against a cut-short listing asks the provider to search rather than claiming there is nothing |
| A project open in another window is opened here | It leaves that window, which stays open on the empty state if it held nothing else. Its panes and its conversations move with it, still running; a pane the user had detached arrives detached, and the scrollback does not survive the move |
| More than 26 windows are open | The 27th and beyond are named `#`; nothing else changes |
| The last window is closed | The application quits. Closing one of several does not |
| A rail mode has no screen | The empty page names the mode and says it is not built |
| A screen over the work is opened with no project | The centre draws nothing. All four are views of one project's work and there is none; the rail, titlebar and status bar stay |
| A project's folder is deleted, renamed or unmounted | The next probe marks the row; the record stays and the window keeps its last screen |
| A marked project is located again | The record keeps its id, colour and history; only its path moves |
| A folder already in the catalogue is added again | The picker points at the project that is there; no duplicate appears |
| The catalogue is empty | The window stays open on the empty state, which offers to add a project |
| The catalogue file is corrupt | It is preserved under a timestamped name, the session starts empty, and one error says so |
| The catalogue cannot be written | Changes hold for the session and one error says they are not durable |
| A window's view state is corrupt or from another schema | It is discarded and the window opens on defaults |
| A vim operator is abandoned with Escape | The half-typed command is dropped and nothing is deleted |
| Escape is pressed in Normal mode with nothing half-typed | Vim does not claim it, so the modal the textarea sits in still closes |
| A vim count runs past the end of the buffer | The cursor stops at the last line and the count is spent |
| `ciw` is pressed where there is no word | The operator is cancelled and the cursor does not move |
| Vim mode is switched off mid-command | The mode and the half-typed command are both reset, so switching it back on starts in Normal |

## Related docs

- [`workbench-ide.md`](./workbench-ide.md) — IDE mode: the explorer, the editor tabs and the viewers
- [`workbench-db.md`](./workbench-db.md) — DB mode: connections, the explorer, table and SQL tabs
- [`workbench-git.md`](./workbench-git.md) — Git mode: refs, history, changes and the diff
- [`workbench-agents.md`](./workbench-agents.md) — Agents mode: the columns, the bench and the New agent form
- [`workbench-teams.md`](./workbench-teams.md) — `Teams`: the graph, its arrangements and the tasks drawer
- [`workbench-tasks.md`](./workbench-tasks.md) — Tasks mode: the board, its cards, the task panel and the plan
- [`workbench-sink.md`](./workbench-sink.md) — Sink mode: the kitchen sink and its fixtures
- [`panes-and-terminals.md`](./panes-and-terminals.md) — what a terminal panel actually is
- [`chat.md`](./chat.md) — the chat tabs, which survive every mode switch
- [`onboarding.md`](./onboarding.md) — the first-run walk over the shell, and its restart in the overflow menu
- [`stats.md`](./stats.md) — the Dashboard the rail fills the centre with, and the usage meter
- [`../tech/ui-and-design.md`](../tech/ui-and-design.md) — the tokens and the component conventions
- [`../tech/architecture.md`](../tech/architecture.md) — who owns which state, and why the interface holds no truth
- [`../tech/decisions.md`](../tech/decisions.md) — `D47`, why the agents and the work are two screens
- [`../backlog.md`](../backlog.md) — what the shell still lacks

## Next steps

- Keyboard navigation for the rail and the tabs.
- Make the titlebar's command field run a command — the navigator and the palette are still
  unbuilt.
