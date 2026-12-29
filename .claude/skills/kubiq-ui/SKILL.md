---
name: kubiq-ui
description: Reference for working on Kubiq's GPUI interface (crates/kubiq) — the render model, theme tokens, the kit primitives, where every state/app/ui module lives, and the rules a screen must follow. Use when building, restyling or debugging any screen, panel, modal, control, colour or layout in the UI crate.
---

# Kubiq UI development

The interface is `crates/kubiq` — GPUI (Zed's retained-mode GPU framework) plus the
`gpui-component` widget set. This skill is the working reference; the owning document is
`_docs/tech/ui-and-design.md`, and the screen inventory is `_docs/features/workbench.md`, which
names the per-mode document each screen has of its own.

## Before you touch anything

1. **Read `_docs/tech/ui-and-design.md`.** It owns the token set and the surface shape. This
   skill summarises it; it does not replace it.
2. Add `_docs/features/workbench.md` if you are adding a screen area, panel or rail mode;
   `_docs/features/panes-and-terminals.md` for pane focus/resize/chrome;
   `_docs/features/chat.md` for chat tabs and message renderers.
3. Your change updates the documents it touched, in the same commit. `just docs-touched` names
   them.

## The three layers

| Layer | Path | Rule |
|---|---|---|
| `state/` | `crates/kubiq/src/state/` | Data plus small mutators. **Renders nothing.** Names no process, path or file descriptor. |
| `app/` | `crates/kubiq/src/app/` | `AppState` — the root view, the only owner of state. Every mutator ends in `cx.notify()`. |
| `ui/` | `crates/kubiq/src/ui/` | The element tree. Names no coordinator, process, path or descriptor. |

`crates/kubiq` does **not** depend on `crates/kubiq-host`. Everything crossing that line is a
message in `crates/kubiq-proto/src/messages.rs`. `just ui` enforces it.

## Hard rules

- **No literal colour outside `theme.rs`.** Every colour is a token accessor with a value in
  *both* palettes. `theme::fade` is the one allowed transform; a fixed-alpha fill is a `_soft`
  token, not a `fade` at the call site. Content colour (a scene's stroke, an image's pixels,
  the 16 ANSI colours) is data, not a design decision — it passes through.
- **No radii.** Surfaces are square. A coloured **left edge** (`ACCENT_EDGE` wide, `kit::slab`)
  is what identifies a surface — accent for what the user acts in, a status colour for something
  reported, the project colour for the window.
- **The edge collapses onto its container's edge** — no left/top/bottom inset on a surface that
  carries one. Containers yield; right padding is the only judgement call.
- **Chrome is flush**: a chrome-row control takes the row's full height, no margin, separated by
  a 1px rule rather than a gap. Content pads; chrome does not.
- **Screen areas are free functions**, not views: `fn(&AppState, &mut Context<AppState>) -> impl
  IntoElement`. A helper called in a loop returns `AnyElement` (Rust 2024 capture rules make
  `impl IntoElement` borrow the context).
- **The kit knows nothing about the workbench.** A `ui/kit/` function that names `AppState` has
  stopped being a primitive. Bridge with `ui::handler` / `ui::indexed`.
- **`gpui-component` first.** Reach for its `Icon`, `Kbd`, `Badge`, `Editor`, `Textarea`,
  `Scrollbar`, markdown view and dock before writing anything. `ui/kit/` holds only the gap.
- **Every new kit primitive gets a specimen** on the style reference, `ui/sink/style.rs`, in the
  same change.
- **Spacing from the framework's scale**; layout sizes are constants in `theme.rs`.
- **Status is shown by colour from the status group**, never by wording alone.
- **An error message is impersonal and terse: `<what failed>: <cause>`** — e.g. `Keychain not
  supported: <why>`. No "this install cannot…", no "you", no consequence sentence.
- **A row is one line.** Use `kit::elided` — it truncates and carries the whole string as a
  tooltip, which is why it takes an element id.
- **A message never speaks for a thing.** `<Name> requires permission:` and then the permission, never "wants",
  "asks" or "says". Text of an author is a labelled field with no quotation marks (`_docs/_meta/authoring.md` §8).
- **An icon-only or otherwise unlabelled action always carries a tooltip.** No control's meaning
  may live in its icon alone. `kit::icon_button` takes the `tip` as a required argument, so the
  compiler enforces it. `icon_button_if` adds `enabled`. Known gap: `G444` (`_docs/backlog.md`).
- **A button strip is a `kit::ToolStrip`** (`ui/kit/strip.rs`), never a bare row of buttons. What
  does not fit moves into its More panel: a button becomes a row, a split button one row with a
  cascading chevron, a picker or stepper moves whole (`inline`), a group rule becomes a menu rule.
  Two strips in one bar share the shortfall and never overlap. Rules: "A button strip gives way
  gracefully" in `_docs/tech/ui-and-design.md`.
- **A side panel defaults to the dock (`PanelKind`, `state/dock.rs`).** Only a panel meaningful in
  exactly one rail mode stays out of it — brought inline by that mode's own render function instead
  of given a `PanelKind`, so it can never be dragged loose or left on screen after the mode
  changes. `PanelKind::Browser` is the one editor tab that is a raw webview (`ui/browser.rs`); a webview is a native view over the window, so an overlay that must cover it goes through `ui::shell::overlaid`. In a presentation (`app/present.rs`) `ui::shell` draws that page in place of the dock and the furniture around it.
- **A settings row has at most one quick verb, then its Edit.** The row's Edit pencil
  (`row_action(.., RowAction::Edit, ..)`) opens the drill-in. The one quick verb is a labelled
  `kit::row_verb` ("Test", "Clone", "Disconnect", "Forget") and stands before the Edit. Delete of a
  record with a drill-in lives only in the drill-in footer (`delete_control`). A record with no
  drill-in (a scanned folder, a grant, a saved host, a certificate) keeps one row delete that
  confirms in place. The Harnesses list is the exception (`D300`): every entry has the same five icon
  verbs (refresh, sign in, sign out, hide, edit). Anything else a row could do (Clone of a profile, Forget a secret) goes into
  the drill-in. `RowAction` fixes the icon and tooltip of the other icon verbs: `.tip(..)` rewords
  one, `.enabled(false)` greys one out. A list's Add is an icon+label `primary_button` in the
  `section_bar`, or at the right of a `record_list` header. The verbs column keeps
  `theme::SETTINGS_ROW_VERBS` on every row, so the chips line up.
- **One tag style and one state style.** A row's type or origin (`stdio`, `Installed`,
  `Inherited`, `Read-only`, `Pinned`) is `kit::type_tag`: a muted badge, never coloured. A state
  (`Signed in`, `Attached`, `Off`, `No secret`) is `kit::state_chip` with a status colour. Both start
  with a capital.
- **When the UI waits for data, show `kit::loading(id, Some("Loading …"))`.** It is the one
  spinner: a small accent dial with an optional faint label. Never write a second spinner or a
  bare "Loading" text note. A whole section that waits uses `kit::section_loading(id, label)` (same
  loader with the tree-row inset). A root row (connection, bucket, KB source) ends with
  `kit::root_status(id, RootStatus)`: spinner, green dot, red triangle or locked, with a tooltip. First user: the Resume tab of the new-agent dialog.
- **A settings page that manages records is a list page with a drill-in editor** (see below). Never
  an editor inline in a list, never a modal over the settings overlay.

## Settings pages: tabs, lists, drill-in editors

Furniture in `ui/kit/settings.rs` and `ui/kit/controls.rs`. The owning description is
`_docs/features/workbench.md` ("Every settings page follows one set of rules"). The reference
implementations are the Remote section (`ui::settings::remote_section`, `ext::remote`) and the
Agent definitions section (`ui/agent_definitions.rs`, one renderer for both dialogs). The history of
the restructure is `_docs/inbox/completed/settings-ux.md`. `just settings-lint` checks the rules that a grep can
check.

| Use | Signature | When |
|---|---|---|
| Dialog frame | `dialog(spec: DialogSpec, window, split: impl FnOnce() -> AnyElement)` | the frame of both settings dialogs: header (`SETTINGS_HEADER_HEIGHT`, close "Close (Esc)"), size clamped to the window less `SETTINGS_DIALOG_MARGIN`. It publishes the body height with `theme::set_detail_height` |
| Nav and body | `settings_split(prefix, search: Option<AnyElement>, groups: Vec<NavGroup>, body, window)` | `NavGroup::new(items).label(..).selected(ix)`. The search is pinned above the nav scroller. The selected row scrolls into view |
| Nav row | `nav_item(id, icon, label, selected, enabled, on_click)` → `NavItem` | `.disabled_reason(&str)` gives the tooltip of a disabled row. A nav row shows no count |
| Section top | `section_bar(id, title, count: Option<usize>, tabs: Option<AnyElement>, filter: Option<AnyElement>, primary: Option<AnyElement>)` | the pinned bar of every section: title, count, `tab_strip`, filter (`settings_search`), the ONE primary action at the right |
| Section page | `section_page(id, bar, body: Vec<AnyElement>)` | the bar pinned, the body scrolling under it, sized to the dialog's body height |
| Draft form page | `form_page(id, bar: Option<AnyElement>, body, footer)` with `draft_footer(id, save, ready, reason, on_cancel, on_save)` or `discard_confirm(id, on_discard, on_keep)` | a section that is one draft form (project General, project Remote, Task sync). Save is disabled with the reason while `ready` is false |
| Records | `record_list(id, ListHeader { title, count, filter, add }, rows, empty)` | records: filter above `RECORD_LIST_FILTER_ABOVE` (7), rows in a scroller of their own. A section with one list (or one list per tab) uses `ListHeader::untitled(count, filter)` and puts the title and count on the `section_bar`. A titled header is a sub-heading, only when the section has two or more groups of the same records (own and "From the application") |
| Row | `list_row(id, title, detail, chips, actions)`, `list_row_with(.., sub: Option<AnyElement>)`, `list_row_marked(id, mark: Option<Icon>, ..)` | one line, `SETTINGS_LIST_ROW` high, elided, one `row_verb` then the icon `row_action`s in a column of at least `SETTINGS_ROW_VERBS`. `sub` wraps under the row (a `status_line`). `mark` is a glyph before the title, for a list of several kinds (Harnesses) |
| Drill-in editor | `detail_page(id, crumbs: &[&str], on_back, banner, body, footer)` with `detail_footer(id, ready, reason, delete, on_cancel, on_save)` and `form_group(label, rows)` | anything edited in a form: Add or Edit drills in, replacing the tab content. Never inline in a list, never a modal over settings. A page that uses `form_group` puts every row in a group, so every group has the same space and rule |
| Row verb and tag | `row_verb(id, label, enabled, reason, on_click)`, `type_tag(text)`, `state_chip(label, colour, 1.0)` | the row's one labelled quick verb; a type tag; a state |
| Confirm in place | `delete_control(id, what, confirming, on_ask, on_confirm, on_keep)`, `row_delete_confirm(id, what, on_yes, on_no)`, `inline_confirm(id, text, yes, no, danger, on_yes, on_no)` | Delete (footer, left), a row's delete, Back-with-changes. Every destructive verb answers in place |
| Plain settings | `heading(title, note)`, `setting_row(label, note, control)`, `setting_row_status(label, note, control, status: Option<(Status, &str)>)` | settings read together in one column. `setting_row_status` shows "Saved" or an error under a text setting |
| Result | `status_line(kind: Status, text)` | a row or field result: "Saved", a test verdict, a validation. Wraps, under the row |
| Section note | `section_note(text)`, `plain_error(raw) -> String` | the muted note under a section bar (two sentences at most). `plain_error` maps a raw host error to a plain sentence at the UI edge. `section_banner` and the error status lines use it. `detail_footer` shows its `reason` beside the buttons while Save is off |
| Section notice | `banner(id, kind: Status, text, on_dismiss: Option<OnClick>)` | a section error under the section bar. State is `SettingsState::errors: HashMap<SettingsSection, Notice>` |
| Secret | `secret_row(id, label, note, state: SecretState, status, verbs: SecretVerbs)` | a key or token edited on its own. Never commits on blur |
| Create mode | `requires_record(on_open_general)` | project create mode: "Create the project first." and a button to General |
| Toast | `AppState::toast(kind: Status, text, cx)`, drawn by `kit::toast_layer` | fire-and-forget result (Copied, History cleared). It shows at the bottom of the window |
| Waiting | `loading(id, label)` | where the result will appear |
| Choice | `choice_group(id, options: &[(&str, Option<&str>)], selected: usize, enabled: bool, on_pick: Fn(usize, ..))` | 2-5 named options, or two or three states with their own names. Wraps. Never a cycle button. A disabled group puts the reason in each option tip |
| Pill row | `pill_row(children)` | the wrapping row every choice and tag list sits in |
| Text entry | `text_field(id, &Entity<InputState>, width: Width, window, cx)`, `text_field_with(.., build)` | `Width::Fill` (up to `TEXT_FIELD_MAX`), `Fixed(px)` or `Grow`. Focus is read from the state. `build` sets `.readonly(true)` or `.mask_toggle()`. The value is in the body size, the size of the row label. A field under its label is `Width::Fill`. A field beside its label in a setting or hint row is `Fixed(theme::SETTINGS_CONTROL_WIDTH)` |
| Pickers | `Picker`, `MultiPicker` | an open or growing set, or more than about 7 options. Search turns on above `AUTO_SEARCH_ABOVE` (8). A `PickerStyle::Field` picker in a setting row sits at the right in a `theme::SETTINGS_CONTROL_WIDTH` column, unless the row needs the full width |
| Booleans | `check_box(id, checked, on_click)`, `check_box_if(id, checked, enabled, reason, on_click)` | a boolean in a `setting_row`. No switch control |
| Multi-select | `toggle_pill`, `toggle_pill_if(id, label, colour, active, enabled, reason, on_click)`, `check_label(id, label, checked, enabled, on_click)` | a small closed set. `check_label` also selects list rows |
| Buttons | `primary_button_if(id, icon, label, enabled, reason, on_click)`, `ghost_button_if(..same..)`, `icon_button(id, icon, tip, active, on_click)`, `icon_button_if(id, icon, tip, enabled, on_click)` | a disabled button stays visible, in the disabled tokens (`theme::disabled_fill`, `disabled_text`), with the reason as its tooltip |
| Long text | `elided` | every name, id, path, URL, command, pattern or error in a row |

Save models: immediate (check box, choice group, picker apply on change; a text setting commits on
Enter/blur with a "Saved" `status_line`) or draft (`detail_page`, `form_page`). Never both for one
value. The project dialog has no dialog-wide footer. A secret edited on its own never commits on
blur: the row shows "Set"/"Not set" with "Change…" and "Clear", and "Change…" opens a masked field
with Cancel and Save. Nav rows show no count. The project has no description field.

Buttons: icon-only for row verbs and small tools, always with a tooltip (`icon_button`,
`row_action`). Text buttons in bars and footers. One primary per view. A disabled button stays
visible, drawn disabled, with the reason in its tooltip (`*_button_if`, `toggle_pill_if`) — never
`.opacity(0.5)`. A line that must keep a flagged shape carries `// settings-lint: allow`.

Messages: an error says what failed and on what. A note is at most two sentences, says what the
setting does, and names no `Gnn`/`Dnn`/internal id. A pointer to another section is a button with
its nav label. A status line is a sentence: a capital first letter and a full stop ("No credential
stored."). One fact has one phrasing everywhere.

Verbs: an Add is "Add <noun>" ("Add policy", "Add connection"), never "New …" or "Connect…". An
Add that opens the drill-in of the new record has no ellipsis. An ellipsis marks only a verb that
opens a step outside the page before it acts: a system file dialog ("Add folder…"), an import page
("Import…"), a secret field ("Change…"). A section's secondary actions ("Import…", "Search
registry", "Check now") stand in the `section_bar` beside the primary, not in the body.
`just settings-lint` checks the badge, the Add ellipsis and the quick-verb rules.

Recipe for an editor: on open call `AppState::detail_begin(values)` with the form's flattened
values. Back (and Escape, nav switch, close, outside click) calls `detail_may_leave(values)` and
closes only on `true`. Otherwise the `settings.detail.confirm_back` banner is up: draw
`inline_confirm` with Discard → close, Keep → `detail_keep`. The footer's Delete uses
`detail_ask_delete` / `settings.detail.confirm_delete`. Save is disabled with a reason until the
form is ready. Delete belongs in the editor, not on the row, wherever a row has one. The project
dialog's leave guard is `AppState::leave_project_settings(ProjectLeave, window, cx)`: Escape,
close, outside click and nav rows go through it. It asks a drill-in's Back first, then raises the
footer question when General's or Remote's draft is dirty. In the Remote
section a block declares `detail` beside `render`. A `Some` replaces the whole tab. A section error
goes in `SettingsState::errors` under the section's `SettingsSection` key and draws through
`banner`.

### Review checklist

Run `just ux-shots --only <section> --size 1440x900 --size 1024x640` and check each shot. The codes
are the design decisions of `_docs/inbox/completed/settings-ux.md` §8.

| D | Check |
|---|---|
| D1 | One header, pinned nav search, selected nav row visible, distinct icon, a disabled row has a reason. |
| D2, D5 | `section_bar` on top. At most one primary button. Notes are at most two sentences, the rest in `label_hint`. |
| D3 | Simple settings apply on change. Text commits on Enter or blur with "Saved" or an error. Forms are drafts with a pinned footer. A dirty draft asks before it goes. |
| D4 | `record_list` → drill-in. No inline editor, no modal. Delete in the footer. Every destructive verb confirms in place. A row has at most one quick verb (`row_verb`) and its Edit. A count shows once: on the bar for one list, on the sub-headings for two or more groups. |
| D5 | Icon-only buttons have a tooltip. Disabled buttons stay visible and say why. |
| D6 | `status_line` under the row, scoped `banner`, `toast`, `kit::loading`. Nothing else. |
| D7-D9 | Peer groups are tabs. `choice_group` for 2-5 fixed options. A list that can grow (SSH hosts, sign-in methods, Kubiq connections, database and storage kinds) is a searchable `Picker` (`ui::choice_dropdown`), never buttons. No cycle buttons. `check_box` for booleans. |
| D10 | Errors say what failed and on what. No ids. Pointers are buttons with the nav label. Status lines are sentences. Adds read "Add <noun>". Secondary actions are in the bar. |
| D11b | Type tags are `type_tag`, states are `state_chip`. Drill-in fields have one width rule. Field values are in the body size. Every `form_group` has the same spacing and rule. |
| D11, D12 | Long text is elided or wraps. The verbs column is `flex_none`. Pills wrap. At 1024×640 nothing passes the edge and the footer stays pinned. |
| D13 | Before and after shots exist. Stored data and bus messages are unchanged. The kitchen sink draws any new primitive. |

## GPUI gotchas that bite

- **The source compiles on two engines** (`gpui-fast`, `D340`). Put a call that they spell
  differently in `ui/engine.rs`. A match on `ScrollDelta` needs a `Pages` arm under the feature. A
  test file that names `gpui` starts with the `extern crate gpui_fast as gpui` line.
- **A measurement that changes the layout needs `kit::settle`.** Both engines drop a `refresh` or a
  `notify` that comes during a frame. Call `settle` only when the result changes, never in both
  directions of a test that can alternate.
- **A filling pane needs `flex_1` *and* `min_h(px(0.))`** (or `min_w`). One without the other is
  the standard refuses-to-shrink bug.
- **Scrolling needs `.id(...)`** — `.overflow_y_scroll()` does nothing without one. A scrollbar
  is an absolutely-positioned *sibling* of the scroll area, never a child. Wrap each view that
  scrolls down in `kit::scroll_area` (`ui/kit/scroll.rs`), which does both and owns the handle. For
  a `list()`, add `kit::list_scrollbar` as a sibling in a `relative` parent.
- **A ULID-keyed row takes `ui::eid` / `ui::eid2`.** `ElementId`'s tuple form carries a `u64`;
  hashing a ULID into one collides silently. Enum-discriminant rows keep the tuple form.
- **A canvas layer fills its parent absolutely** and takes no click; one sized to its content
  paints into a strip at the top.
- **A key binding against a field must be registered late.** The library's input binds
  `up/down/left/right/enter/escape` in the `Input` context — the deepest node, and depth breaks
  ties. Bind each key twice: for your context, and for `YourContext > Input`, which matches at
  the same depth and wins by being registered after. `app::install_key_bindings` runs after
  `gpui_component::init` for exactly this. A handler with no answer calls `cx.propagate()`.
- **A panel may not read `AppState` outside a render** — the dock asks for visibility mid-update;
  the window pushes the answer instead.
- **Exactly one menu is open at a time** — a single `Option<MenuId>` on the workbench state. A
  trigger *opens*, never toggles.
- **A row's own margin is invisible to `gpui::list`.** The list measures each row with
  `element.layout_as_root(..)`, which reports the border box, and a root element's margin is not
  part of that — so `.mb(..)` on a virtualized row silently contributes zero height and rows pack
  flush. Use padding (`.pb(..)`) for gaps between virtualized rows. Real example: `render_row` in
  `crates/kubiq/src/ui/board/mod.rs`.

## Overlays

| Shape | Drawn by | Is |
|---|---|---|
| Modal | `kit::modal` | One question. `MODAL_WIDTH`, ≤`MODAL_MAX_HEIGHT`, body scrolls, `surface_raised`, coloured left edge (`accent`, or `danger` for the irreversible), over `scrim`. Painted at the window origin via `deferred`+`anchored`, dismissed by outside click and its own close, scrim occludes the mouse. |
| Confirm / prompt | `kit::confirm_modal`, `kit::prompt_modal` | Built on `modal`. Never hand-roll these. |
| Sized modal | `kit::modal_sized` | Fixed-size flex body instead of a scroller — for a modal hosting a live `TerminalView` (harness login), so `flex_1`/`min_h(0)` resolves against a real height. |
| Locked modal | `kit::modal_locked` | `modal_sized` with no × and no outside click; the footer must always offer a way out. Only the onboarding dialog (`ui/onboarding/mod.rs`) uses it: `Layer::Onboarding` (between `Dropdown` and `HelpTarget`) exists only while the dialog is visible, and `cancel_dialog` swallows Escape there. A highlight step hides the dialog and takes no rung. |
| Dialog | `ui/file_picker.rs` | A modal with work in it: corner-grip resize clamped to `state/file_picker.rs`'s four sizes, drag tracked on the full-window layer, outside-click dismissal is the caller's choice. |
| Page overlay | `ui/settings.rs`, project settings | `SETTINGS_WIDTH`×`SETTINGS_HEIGHT` until the user drags the corner (`UiSettings::settings_size`), a nav; switching sections must not change the panel size. Furniture from `ui/kit/settings.rs`. |
| Anchored list | `ui/navigator.rs`, `kit::menu` | **Not** a modal: `anchored()` with no `.position()`, child of its trigger, no scrim, no outside-click dismiss. Key context and handlers go on the **field**, not the panel. |
| Anchored panel | `kit::popover`, `ui/size.rs` | The same anchored surface holding **controls** rather than rows. A `MenuId` is what opens it, so Escape already peels it and it takes no `Layer` rung; `on_dismiss` is its outside click. |

**Escape is the window's, not the modal's.** `AppState::cancel_dialog` in `app/shell.rs` reads
the paint order top-down and peels **one** layer. A modal raised in `ui::shell` without a rung in
that list is a modal Escape walks past — `crates/kubiq/tests/dismiss.rs` asserts this.

## Adding a screen area

1. State in `state/` — data plus mutators, and no component-library type **unless the widget's
   state is the model**. That is the whole rule, and several modules qualify: `state/editor.rs`,
   `state/search.rs` and `state/a2ui/live.rs`, which holds one `Entity<InputState>` per bound field
   plus its `Subscription`. A type held for convenience rather than because it *is* the model does
   not qualify.
2. A field on `AppState` (or `OpenProject` if it belongs to a project), and a mutator ending in
   `cx.notify()`. Any `InputState` the window needs is an `Entity` field with its subscription
   pushed onto `_subscriptions`.
3. `ui/<area>.rs` as `fn render(&AppState, &mut Context<AppState>)`. Hang off `shell.rs` for
   chrome, or give it a `PanelKind` and an arm in `ui::dock::body` for a panel.
4. `gpui-component` first; a second caller wants the same thing → `ui/kit/` + a specimen.
5. Tokens, constants, no radii, coloured left edge.

## Reference files

- [`reference/file-map.md`](reference/file-map.md) — every module under `state/`, `app/`, `ui/`
  and `tests/`, with what it holds.
- [`reference/kit-and-theme.md`](reference/kit-and-theme.md) — every token accessor, every
  layout constant, and every `kit` primitive with where it lives.

## Seeing what you drew

A window can photograph itself: `Window::render_to_image()` re-renders the last painted scene
offscreen at device pixels and returns an `RgbaImage` — no screen-recording consent, nothing over
the window in the picture (`D244`; GPUI is patched to offer it outside `test-support`,
`vendor/README.md`). It is what the capture button and `⌘⇧2`/`⌃⇧2` use (`app/capture.rs`, opens
`capture-{n}.png` in a tab) and what the feedback modal's *Take screenshot* attaches. Use it as the
fast loop on a UI change: capture, look, adjust — in both palettes. A webview is a native view the
scene lacks; on macOS it is pasted in from a WebKit snapshot, elsewhere the capture falls back to
the operating system's (`G483`). **From a shell with no display, run `just shots`**: it draws the
real window headless (`HeadlessAppContext`, wgpu on Mesa's software Vulkan), dark and light, into
`target/shots/`, and prepares a bare Linux container first (`_tools/headless-shots.sh`). The scene
is `crates/kubiq/tests/capture.rs`: add host messages to `seed` and a `shot`/`crop` to `capture` to
photograph the state you changed. Read the PNGs back to check the change. Operations:
`_docs/tech/operations.md`.

**On macOS**, `just shots` cannot run. Run the real app on an isolated config root (`KUBIQ_CONFIG_DIR=$(mktemp -d)`, never `_data/config`), capture its window with `screencapture -l`, and kill its PID. Steps: "Screenshots on macOS" in `_docs/tech/operations.md`.

## Verifying

`just verify` (= `check clippy test host ui docs-lint`) is what a change has to pass. `just ui`
alone checks the crate boundary; `just fmt` before committing. UI tests live in
`crates/kubiq/tests/` and are state-level — they drive `AppState` and assert on state, not pixels.
