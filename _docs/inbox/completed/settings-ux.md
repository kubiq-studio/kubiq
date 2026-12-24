---
id: wip-settings-ux
title: Settings dialogs — the UX restructure plan
kind: wip
status: current
summary: The plan that brings the application and project settings dialogs to one shell, two save models, one record pattern and one feedback model — the audit matrix, the defects to fix first, the kit primitives, the section-by-section migration, the message rewrites and the guardrails that keep it that way. Layout and controls change. What is stored and what is sent on the bus does not.
read_when: you are restructuring a settings section, adding a kit primitive for settings, rewriting a settings message, or reviewing a settings screen with ux-shots
updated: 2026-12-24
verified: 2026-12-22
code_anchors: [crates/kubiq/src/ui/settings.rs, crates/kubiq/src/ui/kit/settings.rs, crates/kubiq/src/ui/kit/controls.rs, crates/kubiq/src/ui/sink/project.rs, crates/kubiq/src/ui/catalog.rs, crates/kubiq/src/ui/tools.rs, crates/kubiq/src/ui/policy.rs, crates/kubiq/src/ui/tasksrc.rs, crates/kubiq/src/app/projects.rs]
depends_on: [feat-workbench, tech-ui]
review_cycle: monthly
---

# Settings dialogs — the UX restructure plan

> **Status, 2026-12-24.** Every phase is built (§10). Open: `G520`, `G528` and `G530`. The audit in §2 and §3
> describes the tree before the change. [`../features/workbench.md`](../../features/workbench.md) owns the rules.

Paths are under `crates/kubiq/src/` unless stated. Rows marked **Studio** name code in
`kubiq-studio/crates/kubiq-studio/src/`, which the Studio edition fixes against the kit this plan
adds. The design decisions D1–D13 are binding.

## 1. Purpose and how to verify

Each settings section picked its own layout, save model, delete model, heading and feedback surface.
This plan moves every section to one pattern set. **The functional behaviour stays the same.** A
migration changes layout and controls, never what is stored, what is sent on the bus, or which action
a control calls. A replacement control (a `choice_group` for two check boxes) maps to the same fields.

Verify each step with `just ux-shots --only settings-,project-,studio- --size 1440x900 --size 1024x640`
(one section: `--only settings-<id>`. Empty states: `--empty`). The fixture is `_tools/ux/fixture/`
(long names, error states, missing paths). `_tools/ux/README.md` is the how-to. Compare the contact
sheets before and after. The kitchen sink (`ui/sink/style.rs`, `ui/sink/settings.rs`) draws every new
primitive. `just verify` passes.

## 2. Findings summary

Codes: **M** modal editor over the dialog · **I** editor inline in the list · **H** hand-rolled rows
(no `list_row`) · **X** delete immediate, no confirm · **O** text overflows or collides ·
**C** growing set drawn as chips/pills · **T** untipped icon button · **E** shared `settings.error`
· **W** wordy or internal message · **S** silent blur-commit · **F** fixed-width field ·
**L** loading not `kit::loading` · **G** disabled control with no reason.

| Section | Layout now | Save now | Delete now | Issues | Target |
|---|---|---|---|---|---|
| Appearance | form, theme editor modal | auto, editor "Done" | theme: footer, no confirm | M X C T W | form + theme drill-in |
| Size | form, presets twice | auto | preset text "Delete", no confirm | X W | form, one preset list |
| File explorer | form | auto | – | W | form |
| Editor | form, 3 Title-size sub-headings | auto, mission term blur | – | S F | form, `form_group`s |
| Search | form | auto, globs blur | – | S F W O | form, `text_field(Fill)` + status |
| Harnesses | 4 stacked lists, 4 modals | auto / modal | identity: `confirm_modal` | M H E O G W | tabs + record lists |
| Agent definitions (app) | list + modal form | modal Save | row + `confirm_modal` | M H E O | record_list + drill-in |
| Agent definitions (project) | 3 rows + 2 lists + modal | auto / modal | row + `confirm_modal` | M H E O G W | same renderer as app |
| Skills (app, project) | 3 ghost Adds + list + modals | auto / modal | row, immediate | M H X O W | record_list + drill-in |
| MCP servers (app, project) | 2 ghost Adds + list + modals | auto / modal | row, immediate | M H X O (chip over verbs) | record_list + drill-in |
| Tools (app, project) | list + inline editor | inline Save (left) | row, immediate | I H X T O F W | record_list + drill-in |
| Isolation | form + radio cards + grant chips | auto, home blur | chip ×, immediate | X S O G | form, `choice_group`, grant rows |
| Policies | 4 grouped lists + 3 modals | modal Save | row + `confirm_modal` | M H C O (name over badge) | grouped record_list + filter |
| Assist | form + providers as setting_rows | auto / modal | row + modal | M H C O E G W | form + record_list |
| Connectors | 3 stacked lists, 3 row shapes, modals | modal | row + `confirm_modal` | M H E O (row past edge) | tabs + record lists |
| Remote (app) | `tab_strip` + record lists + drill-ins | drill-in footer | Forget / drone mode: row, immediate | X W | reference — section_bar only |
| Command line / Shell | one row + candidates | button | Remove primary, no confirm | O F L W | form + status_line |
| Feedback | form, Save among Clear/Test | explicit Save, no Cancel | – | O F L W | form, blur-commit + Test |
| Updates | form, actions at bottom | auto | – | G | form, reason banner on top |
| Experimental, Browser (app), Diagrams, Cells | form | auto | – | local `pills()` copies | form, `choice_group` |
| General (project) | form, no title, `label_line` blocks | footer Save + auto mix | excludes: row, immediate | Description lost, T O F W | draft form (D3b) |
| Tasks (project) | lanes + boards | auto, mission blur | board: row, no confirm | S O W | form + boards record_list |
| Remote (project) | form + in-page Save | in-page Save + footer Save | – | C F W, two Saves | draft form (D3b) |
| Knowledge base | 2-line rows + modal | auto, filter blur | row, immediate | M H X O F | record_list + drill-in |
| Databases | rows + modal | modal Save | ad-hoc inline confirm | M H O L W | record_list + drill-in |
| Task sync (base) | one long form | "Save binding" at bottom | Unbind immediate | C T W, `greyed()`, 2 primaries | draft form (D3b) |
| Browser (project) | form | auto | Clear history / Reset: immediate | X G W | form + toast |
| **Studio** Task sync ADO | wizard of highlight rows + own search box | auto on click | – | W (A7, wrong section) O G, 2 H1s | form, pickers |
| **Studio** Remote RDP | `list_header` + `list_row` + drill-in | drill-in footer | `delete_control` | status chips crowd the row | reference — section_bar only |

### Cross-cutting incongruities

1. **Two shells.** The project dialog has no `max_w` (`ui/sink/project.rs:217-222`), a literal
   `px(52.)` header (`:283`), a dialog-wide footer, and never calls `clear_detail_back`. The app dialog has none of these.
2. **Five save models.** Auto, silent blur, inline Save, modal Save, drill-in footer. The project
   footer "Save changes" shows on every section but commits only name, colour and initials (`ui/sink/project.rs:2544-2644`).
3. **Editors as modals over the dialog** in eight sections. Tools edits inline (`ui/tools.rs:89-108`).
   Only Remote, RDP and drone modes drill in.
4. **Delete has three models.** Footer `delete_control`, row + `confirm_modal`, row immediate. The
   immediate ones destroy data: KB source, MCP server, tool, skill, saved host, drone mode, grant.
5. **Add has seven placements** (primary/ghost × top/bottom/right). Screens 24, 32, 42, 49, 30.
6. **Five feedback surfaces.** `settings::error_banner` (shared state), its copies in `ui/catalog.rs:49`
   and `ui/policy.rs:50`, `board::form::refusal`, bare danger text, per-row words. No toast.
7. **Seven heading styles.** `heading`, `section_label`, `list_header`, `form_group`, `group_head`
   (`ui/catalog.rs:77`), `sub_heading` (`ui/tasksrc.rs:1446`), `label_line` (`ui/sink/project.rs:2646`).
   General has no page title (screen 40). Studio Task sync has two (screen 47).
8. **Overflow.** About 25 names, paths, URLs and errors sit in `flex_none` cells or fixed widths
   without `kit::elided`. Pill rows do not wrap (`ui/settings.rs:1223`). Screens 26, 28, 29, 30, 48.
9. **Choice idioms.** Pills, cards with a dot, Picker, highlight rows, cycle buttons
   (`ui/policy.rs:746-777`), `toggle_pill` for exclusive sets (`ui/tasksrc.rs:787-840`), `choice_pill`
   as multi-select (`ui/tools.rs:285-319`). `Picker` search is wired in two places only.
10. **Disabled looks live.** `.opacity(0.5)`/`0.4` on buttons with dead listeners (67 sites).
    Disabled nav rows, harnesses and the "On-device" pill give no reason.
11. **Nav.** Search scrolls away with the nav (`ui/settings.rs:151`). The selected row is off-screen
    for the last six app sections (screens 32–37). Icons repeat: Isolation = Policies, globe ×3, book ×2, network ×2.
12. **Height.** `detail_page` uses the unclamped height (`ui/kit/settings.rs:450-452`, `theme.rs:352`).
    In a short window its pinned footer scrolls away.
13. **Notes are rationale.** Many notes run 4–7 lines in a 290px column (screens 17, 21, 47).

## 3. Defects to fix first (P0)

Each fix keeps the stored data and the bus traffic unchanged. Each one lands before Phase 1.

| # | Defect | Where | Fix |
|---|---|---|---|
| P0-1 | Description is never saved. The form clears it on open. No `about` field exists on the record. | `ui/sink/project.rs:1489-1523`, `app/projects.rs:1167-1192`, `:1256-1257` | Remove the field, `project_form_about` and the `label_line` "Description" special case (`ui/sink/project.rs:2664`). Decided: the field goes, see §9. |
| P0-2 | Project Remote: the footer "Save changes" drops the drone draft. Two Saves show at once. | `ui/sink/project.rs:1865-1870`, `app/projects.rs:1167` | Until Phase 2 removes the footer, `commit_project_settings` calls `save_project_drone` when the Remote draft is dirty. Hide the in-page Save. |
| P0-3 | MCP auth chip draws over Sign in / Edit / Delete on a long-id row. | `ui/catalog.rs:838-928` | Elide the id (`kit::elided`), `min_w(0)` + `flex_1` on the text column, `flex_none` on the verbs column. |
| P0-4 | KB `Failed { error }` text sits in a `flex_none` cell on the name line and runs out of the dialog. | `ui/sink/project.rs:1278-1284` | Move the error to a wrapping line under the row. |
| P0-5 | Connectors row: account text runs over the verbs and past the dialog edge. The status chip is lost. | `ui/settings.rs:5737-5860` | Elide label and account. Verbs `flex_none`. Cert origin `w(200)` → elided (`:5913`). |
| P0-6 | Assist "Suggestions" pills run past the dialog edge. | `ui/settings.rs:1841-1885` | Wrap the row now. Phase 3 makes it a Picker. |
| P0-7 | Policy name runs over its "Local" badge and the "Default" label. | `ui/policy.rs:310-314`, `:285-299` | Elide the name. Badge and check box in a `flex_none` column. |
| P0-8 | One `settings.error` feeds Harnesses, Agent definitions, Assist, Connectors and the project Agent definitions. Dismiss id is `app-settings-account-error-dismiss`. | `ui/settings.rs:2306`, `:2829`, `:1775`, `:4720`, `:3116`, `:3135` | Key the error by section (`SettingsSection`). Each banner reads and dismisses only its own key. |
| P0-9 | **Studio** ADO messages name "Settings › Connections" (the label is "Connectors", Experimental tier) and leak "A7". Base Task sync has the same wrong name. | Studio `ado.rs:327`, `:332`, `:338`, `:437`, `ui/tasksrc.rs:1023` | Rewrite per §7. A pointer is a button that opens Connectors. When Experimental is off, the button turns it on first or the text says "Turn on Experimental settings". |
| P0-10 | `detail_page` height ignores the clamped dialog height. The project dialog does not subtract its footer. | `ui/kit/settings.rs:450-452`, `theme.rs:349-354` | Pass the body height the shell measured (§4 row 14). |
| P0-11 | Immediate delete of records that hold data: KB source (a clone or a wiki), MCP server, tool, skill, saved host (Forget), drone mode, grant. | `ui/sink/project.rs:1240-1300`, `ui/catalog.rs:366-372`, `:879-928`, `ui/tools.rs:179-195`, `ui/settings.rs:5090-5098`, `ui/drone_modes.rs:218-225`, `ui/settings.rs:2228-2290` | Wrap each in `kit::inline_confirm` in the row now. Phase 3 moves the record ones to the editor footer. |
| P0-12 | Footer status "The path cannot be changed" is not a status. | `ui/sink/project.rs:2598` | Drop it. Phase 2 removes the footer. |
| P0-13 | Unbind, Clear history and Reset profile act at once. Reset at 0.4 opacity stays clickable. | `ui/tasksrc.rs:1040-1092`, `ui/browser_settings.rs:142-147`, `:193-197` | `inline_confirm` on each. Reset disabled with a reason. |
| P0-14 | Leaving a dirty drill-in by nav switch skips the discard guard. Cancel, × and outside click drop the project draft with no prompt. | `app/settings.rs:450-466`, `app/projects.rs:1160` | Consult `detail_may_leave` in `set_settings_nav` and in both close paths. |
| P0-15 | Tools Save with an empty name or command does nothing and looks enabled. Project Save with an empty name too. | `app/settings.rs:1019-1022`, `app/projects.rs:1167` | Disable Save with a reason tooltip. |
| P0-16 | Experimental off while the nav stands on a hidden section leaves a blank body. | `ui/settings.rs:700-706` | Fall back to the first visible section. |
| P0-17 | Untipped icon buttons: dialog close, theme edit gear, Tools Browse/Clear, palette button, swatches, Task sync unmap ×. | `ui/settings.rs:137-142`, `ui/sink/project.rs:267-280`, `ui/themes.rs:44-49`, `ui/tools.rs:363-381`, `ui/sink/project.rs:1395-1442`, `ui/tasksrc.rs:704-711` | Add tooltips ("Close (Esc)", "Edit theme", "Choose folder", "Clear folder", "Custom colour", the colour name, "Unmap"). |
| P0-18 | Project Remote "Folder on that machine" is a bare `Input` with no frame. | `ui/sink/project.rs:1823-1827` | `kit::field`. |

## 4. Phase 1 — kit primitives

All live in `ui/kit/settings.rs` unless stated. Each one gets a sink entry in `ui/sink/style.rs`
(primitive) and a use on the sink settings page `ui/sink/settings.rs` (composition), with state on
`state::sink`. Reuse first: `list_header`, `list_row`, `detail_page`, `detail_footer`,
`delete_control`, `inline_confirm`, `form_group`, `label_hint`, `elided`, `loading`, `Picker`,
`MultiPicker`, `tab_strip`, `check_label`, `toggle_pill`, `choice_pill` already exist.

| # | Primitive | File | Signature sketch | Replaces | Sink fixture |
|---|---|---|---|---|---|
| 1 | `section_bar` | `kit/settings.rs` | `section_bar(id, title, count: Option<usize>, tabs: Option<TabsSpec>, filter: Option<&Entity<InputState>>, primary: Option<AnyElement>)` — pinned, the body scrolls under it | `heading` as page title, Remote's scrolling `tab_strip`, free-standing Adds | bar with all slots, bar with title only, narrow width |
| 2 | Nav search slot | `kit/settings.rs` | `settings_split(prefix, search: Option<AnyElement>, groups: Vec<NavGroup>, body)`. Search pinned above the nav scroller. Optional group labels. Scrolls the selected row into view on open. Nav 210 → 180 below the breakpoint (D12). | `ui/settings.rs:151` search inside the scroller, `settings_search` (moves into the kit) | 25 rows, selected row last |
| 3 | `nav_item` reason | `kit/settings.rs:218` | `.disabled_reason(&str)` → tooltip | silent faint rows | disabled row with reason |
| 4 | `record_list` | `kit/settings.rs` | `record_list(id, header: ListHeader{title, count, filter, add}, rows: Vec<AnyElement>, empty: AnyElement)`. Filter slot shown above ~7 rows. Inner list `flex_none` + `max_h` + own scroller. | hand-rolled rows in 12 files, `list_header` without filter | 3 rows, 40 rows + filter, empty |
| 5 | `list_row` verbs column | `kit/settings.rs:346` | text column `min_w(0)` + `flex_1`, chips elided, verbs column `flex_none`. Optional sub-line (wrapping) for a status. | P0-3/5/7 collisions | long id + chip + 4 verbs |
| 6 | `status_line` | `kit/settings.rs` | `status_line(kind: Status{Pending,Ok,Warning,Error}, text)` — wraps, sits under a row or field | coloured `note`s, KB/DB state words, `state_chip` stacks, Task sync test text | four kinds, a 3-line error |
| 7 | `banner` (scoped) | `kit/settings.rs` | `banner(id, kind, text, on_dismiss)`. State is per section: `HashMap<SettingsSection, Notice>`. | `settings::error_banner`, `catalog::error_banner`, `policy` copy, `board::form::refusal` in settings | warning + error, with and without dismiss |
| 8 | `toast` | `kit/overlay.rs` + `state/overlay.rs` | `toast(kind, text)` queued on the window, auto-dismiss ~3 s, bottom of the dialog | nothing (Clear history, Reset profile, Copied are silent) | one of each kind |
| 9 | `choice_group` | `kit/controls.rs` | `choice_group(id, options: &[(&str, Option<&str> /*tip*/)], selected, enabled, on_pick)`. Wraps. Owns spacing. | `pill_row` (`ui/settings.rs:1223`), local `pills()` in archify and cells, Isolation cards, mode tiles, Direction/Authority `toggle_pill`s | 2, 3, 5 options, disabled option with reason, narrow |
| 10 | `text_field` | `kit/controls.rs` | `text_field(id, &Entity<InputState>, Width::Fill \| Width::Fixed(px), cx)` — focus read from the state, `kit::field` frame, max width ~420 | `field(.., false)` hard-wired focus, `framed_active` (`ui/sink/style.rs:1078`), bare `Input` | fill, fixed 64, focused |
| 11 | Blur-commit status | `kit/settings.rs` | `setting_row(..).status(Option<(Status, &str)>)` draws a `status_line` under the row. "Saved" clears after ~2 s. | silent blur commits | one Saved, one Error |
| 12 | `icon_button` with tip | `kit/controls.rs:244` | `icon_button(id, icon, tip: &str, active, cb)` — tip required. `icon_button_if` adds `enabled`. | 114 call sites, untipped ones | – (compile check) |
| 13 | Button enabled + reason | `kit/controls.rs:463`, `:789` | `ghost_button(..).enabled(bool).disabled_reason(&str)`, same on `primary_button` | `.opacity(0.5)`, `.opacity(0.4)`, `greyed()` (`ui/tasksrc.rs:1485`), `check_box_disabled` (`ui/tools.rs:34`) | enabled, disabled with tip |
| 14 | `detail_page` clamped | `kit/settings.rs:415` | height = the shell's measured body height (passed in or read from a thread-local set by the shell), not `settings_detail_height()` | constant height | page in a 640-high dialog |
| 15 | `requires_record` | `kit/settings.rs` | `requires_record(on_open_general)` → "Create the project first." + button "Open General" | seven local sentences, two blank pages | as drawn |
| 16 | Picker auto-search | `kit/menu.rs:49`, `:636` | search field turns on above 8 options without `.search(..)` | per-caller wiring | 5 and 30 options |
| 17 | `pill_row` wrap | `kit/controls.rs` | `pill_row(children)` with `flex_wrap` + gap. Used by `choice_group` and tag lists. | 4 duplicates | 12 pills, narrow |

Project dialog support for drill-ins: the project shell calls `clear_detail_back()` every frame,
as the app shell does (`ui/settings.rs:64`).

## 5. Phase 2 — the shell

One function, `kit::settings::dialog(spec)`, draws both dialogs. Effort M.

1. **Size (D12).** `min(820×scale, viewport − 24)` × `min(560×scale, viewport − 24)`. The project
   dialog gains `max_w`. The body never scrolls horizontally.
2. **Header (D1).** `SETTINGS_HEADER_HEIGHT` for both. Project: colour mark, the project's name, the
   elided path on the second line. Close = `icon_button` "Close (Esc)".
3. **Nav (D1).** Pinned search, group labels from the registry groups, the selected row scrolled into
   view, disabled rows with a reason. No counts on nav rows: remove the Knowledge base and Task sync
   counts (`nav_item`'s count argument goes). New glyphs for Policies, Remote, Task sync, Browser, Knowledge
   base and MCP servers (`kubiq-icons` skill).
4. **Body.** Every section starts with `section_bar`. No section draws its own page title.
5. **No project footer (D3).** Delete `ui/sink/project.rs:2544-2644`. Name, colour and initials move
   into General's draft form. Every other project setting applies on change.
6. **Create mode.** General's footer button is "Create project". Other sections draw `requires_record`.
7. **Leave guard.** `detail_may_leave` (`app/settings.rs:3280`) covers every draft and runs on Back,
   Escape, nav switch, close and outside click. It asks "Discard unsaved changes?" in the footer.

## 6. Phase 3 — section migrations

Order: shared renderers first (one change fixes two dialogs), then the record sections with data at
risk, then the long forms, then the simple forms. Each step ends with its own ux-shots run. A
section's message rewrites are its rows in §7.

### 6.1 Tools — app and project (`ui/tools.rs`) · M

- Target: `record_list` + drill-in `detail_page` + `detail_footer`. No inline editor.
- Steps: rows through `list_row` (name and command elided, mono), Add in the section bar
  ("Add tool"), editor body = `editor_form` without its own buttons, Delete in the footer.
  Project level lists the application tools under a group label "From the application", read-only.
- Controls: "Wait on exit" + "Wait on error" → `choice_group` "After exit": Close · Keep on error ·
  Keep open. It maps to the same two booleans. Platforms `choice_pill` → `toggle_pill`s.
  Folder Browse/Clear → tipped `icon_button`s. Fields → `text_field(Fill)`. Save disabled with a reason when name or command is empty.

### 6.2 Skills and MCP servers — app and project (`ui/catalog.rs`) · L

- Target: `record_list` per section, one primary Add. Registry browse, Add source and the MCP form
  become drill-in pages (D4). The MCP sign-in panel (`:947-1018`) becomes a `status_line` under the row.
- Steps: Skills Add = primary "Add skill…" that opens a drill-in with three choices (folder,
  directory, repository browse). MCP Add = primary "Add MCP server…" with "Search registry" as a
  ghost button in the same bar. Filter in the header above 7 rows. `catalog::error_banner` → scoped `banner`.
- Rows: one layout for own and inherited rows. Inherited rows sit under "From the application" and
  carry an "Inherited" chip. A scanned folder row keeps a row Delete with `inline_confirm`.
  A skill with an editor deletes in the footer.
- Overflow: ids elided (`:346`, `:396`, `:857`, `:1047`). One error marker on the status chip.

### 6.3 Agent definitions — app and project (`ui/settings.rs:2822-3431`, `ui/sink/project.rs:2190-2542`) · L

- Target: one renderer for both levels. `record_list` + drill-in editor (replaces `definition_form`
  modal, `ui/settings.rs:4082-4170`). Delete in the editor footer (replaces `confirm_modal`).
- Steps: Add = primary "Add agent" in the section bar at both levels. Project option rows
  (use global agents, list local, sync local) move under the list in a `form_group` "Options".
  "Sync" text verb → a tipped `icon_button`. Enable/Disable → a check box column on the row.
  "Clone to project" → `RowAction::Clone`. Inherited check boxes are drawn disabled with a reason when
  "Use the global agents" is on. Editor model, MCP and skill sets use `Picker`/`MultiPicker`.
- Overflow: id and local folders elided (`ui/settings.rs:3281`, `:3425`, `ui/sink/project.rs:2512-2525`).
  One colour rule for role badges (one token per role in `theme.rs`).
- Naming: section "Agent definitions", button "Add agent definition", heading uses the same noun.

### 6.4 General — project (`ui/sink/project.rs:1380-1672`) · M

- Target: draft form (D3b) for identity (name, colour, initials) with a pinned footer Cancel + Save
  (Create mode: "Create project"). Storage, index, excludes, repos and modes stay immediate, under
  `form_group` "Storage and search" and "Modes" below the identity group.
- Steps: `label_line` blocks → `setting_row` / `label_block`. Path read-only `text_field(Fill)` with
  the full path in the tooltip. Swatches tipped with the colour name. Mode tiles → `toggle_pill`s
  (the last one on is drawn disabled with reason "One mode stays on."). Storage and index →
  `choice_group`. Storage move status stays a `status_line` (the reference example).
- Excludes: a tag list (pattern chips, elided) + `text_field` + "Add" ghost. Row Delete confirms in place.
- Overflow: repo `rel_path` and exclude pattern elided (`:745`, `:1150`).

### 6.5 Remote — project (`ui/sink/project.rs:1712-1872`) · S

- Target: draft form, pinned footer (P0-2 becomes structural). Saved status as a `status_line`.
- Controls: "Reached through" pills (`:1784-1809`) → searchable `Picker` grouped by SSH profile and
  carrier target. Lifetime stays a `choice_group`. Folder → `text_field(Fill)`.
- Pointer: "No SSH profiles yet." + button "Open Remote" (app dialog, Remote section).

### 6.6 Knowledge base — project (`ui/sink/project.rs:1215-1355`, `ui/kb/source_form.rs`) · M

- Target: `record_list` + drill-in (replaces the `source_form` modal). Delete in the footer, with
  `inline_confirm` naming what goes ("Remove this source? A cloned repository is deleted from disk." if the remove deletes it).
- Rows: name + elided origin. State as a chip (pending, locked, failed). Error as a `status_line`.
  Per-row filter and "Change password" move into the drill-in.
- Gate: `requires_record` replaces the blank page (`:1224-1226`).

### 6.7 Databases — project (`ui/db/settings.rs`) · M

- Target: `record_list` + drill-in (replaces `conn_form` modal). Delete in the footer with
  `delete_control` (replaces the ad-hoc confirm with the accent button, `:157-180`).
- Rows: `describe()` elided (`:233`). "read-only" chip uses a neutral token, not warning.
  "not saved" → "No password saved". Test result stays a `status_line`. `kit::loading` for `:68`.
- Gate: `requires_record` replaces the blank page (`:44-46`).

### 6.8 Task sync — base (`ui/tasksrc.rs`) · L

- Target: draft form (D3b). The page is one `detail_page`-like body with pinned footer: Unbind left
  (inline confirm), Cancel + "Save binding" right. Save disabled with the reason "Fill every required field." (`:1080`) — lift `greyed()` into button reason (§4 row 13).
- Sub-headings (`sub_heading`, `:1446`) → `form_group`s: Source, Filter, Lanes, Fields, Behaviour.
- Controls: Direction, Authority `toggle_pill` → `choice_group` (`:787-806`, `:824-840`).
  MultiChoice facet values → `MultiPicker` with search (`:518-545`). Every `Picker` (`:1383-1413`)
  gets search by default (§4 row 16). Unmap × → tipped `icon_button`.
- One primary: Save. Test becomes ghost, its result a `status_line` under the filter.

### 6.9 Studio — Task sync ADO (Studio `ado.rs:111-680`) · M

- Target: one `section_bar` "Task sync". Remove the second H1 ("Where this project syncs from").
  Connection, collection and project become `form_group` rows with a `Picker` each (search on). The
  hand-rolled highlight rows and the raw search box (`:580-595`) go away. The base Task sync page
  stays below a divider.
- Check: ghost button with `enabled` + reason (`:494-504`). Fault as `status_line` (`:773-781`).
- Overflow: connection label and collection line elided (`:467-475`).

### 6.10 Application record sections

| Section | Effort | Changes |
|---|---|---|
| Policies (`ui/policy.rs`) | L | One `record_list` with group labels (Local, Imported, isol8 user, Built-in) and a filter (74 built-ins). Editor, viewer, import and clone become drill-ins. Footer: Delete (local only), Cancel, Save. "Requires" pills (`:654-685`) → `MultiPicker` with search. Access and Match cycle buttons (`:746-777`) → `choice_group`s. "Default" → an aligned check box column. Bar: primary "New policy", ghost "Import…". |
| Connectors (`ui/settings.rs:4713-6050`) | L | Tabs Connections · Certificates · App registrations (D7), each a `record_list`. Connect, app and certificate forms become drill-ins. One primary per tab. Label, account, issuer and client id elided (`:5913-5931`, `:5999`). "pinned" chip in a neutral token. Test result as `status_line`. Forget certificate confirms in place. |
| Harnesses (`ui/settings.rs:2300-2815`, `:3148-3960`) | L | Tabs Installed · Registry · Identities. `list_row` rows. Command, login, capabilities and account dialogs become drill-ins (`:3964+`, `:4183+`). Text verbs → tipped `icon_button`s or into the drill-in. Disabled harnesses carry the reason. ACP switches move to their tool's Installed row (`:2359-2371`). Registry Add and Remove are actions: a text verb on the row ("Add", "Remove"), never a check box or a selection, with the result as a `status_line` (`:2524-2525`). Identities: primary "Add identity…" (was "Add harness"). `kit::loading` for `:2391`. |
| Assist (`ui/settings.rs:1741-2020`) | M | `record_list` "API providers" in place of `setting_row`s. Provider form, test and remove become a drill-in (`:6255`, `:6887`, `:6589`). "Suggestions" pills → `Picker`. "On-device" and "Name conversations" (`:1790-1802`) drawn disabled with a reason. "no key is stored" → warning `status_line` under the row. `kit::loading` for `:1746`. |
| Remote (app) and **Studio** RDP (`rdp/section.rs:305-560`) | S | Keep the structure. Tabs move into the `section_bar`, title "Remote". Forget host and Delete drone mode confirm in place (P0-11). "Active host" → `setting_row`. Drop the "saved" word on rows. RDP: section bar, one status chip + tooltip. |
| Isolation (`ui/settings.rs:2063-2291`) | M | Home cards → `choice_group` (tips carry the notes). Named home → `text_field` + status. Grant chips → rows (path elided, access `choice_group` Read · Read-write, Delete confirms in place). Duplicate → "Already granted: <path>." Unsupported → check box disabled with a reason. `label_block` stacks → `setting_row`s. |

### 6.11 Simple forms — app and project · S each

| Section | Changes |
|---|---|
| Appearance | Palette + custom themes → one `Picker` "Theme" (search, grows). Ground, Text brightness → `choice_group`. Accent swatches tipped. Theme editor modal → drill-in. Theme Delete in its footer with confirm. Notes → `label_hint`. |
| Size | One preset list (`record_list`, Rename in drill-in, Delete confirms). Trims → `choice_group` (wraps). Reset → ghost in the section bar. Sliders show the value. |
| File explorer | "Choose…" / "Clear" framed ghost buttons. "Clear" disabled at default with reason. |
| Editor | "Closing a tab", "Board" → `form_group`s. Mission term → `text_field` + blur status. |
| Search | Globs → tag list (as excludes, 6.4). Index → `choice_group`. Notes → `label_hint`. |
| Command line / Shell | Install/Update primary at the row's right edge. Remove → ghost + `inline_confirm`. Candidates → `list_row`s, paths elided. `kit::loading` for `:2892`, `:2979`. No literal backticks in UI text. |
| Feedback | URL override → `text_field(Fill)` + blur commit + status (D3a). Key override → the secret flow (§6.12). Clear override → tipped `icon_button` per field. Test → ghost, result `status_line`. Warnings → `status_line` (warning). `kit::loading` for `:1046`. Key read-out "none · not set" → "No key". |
| Updates | Disabled reason → `banner` under the section bar. Download / Restart → primary beside "Version". |
| Experimental | No change. |
| Browser (app, project) | Clear history, Reset profile → `inline_confirm` + `toast` "History cleared." / "Profile reset.". Reset disabled with reason when not private. |
| Tasks (project) | Boards → `record_list` (name elided, Delete with confirm, disabled with the existing reason). Mission term → `text_field` + status. Board refusal → scoped `banner`. |
| Diagrams, Cells | Local `pills()` → `choice_group`. |

### 6.12 Secrets — one edit/update flow · S

A secret (the Feedback key override, a KB wiki password, a DB password, a connector token) never
commits on blur and is never shown. One flow everywhere:

1. **Read state.** The row shows the state only: "Set" or "Not set", with the source badge where one
   exists. Verbs: "Change…" (or "Set…" when empty) and, when set, "Clear" with `inline_confirm`.
2. **Edit state.** "Change…" swaps the row for a masked `text_field(Fill)` with Cancel and Save.
   Save is disabled with a reason while the field is empty. Escape cancels.
3. **Result.** Save writes the secret and returns to the read state with a `status_line` "Saved." or
   the error. Leaving the section with an open edit asks "Discard unsaved changes?" (D3b).

Inside a drill-in editor (a DB connection, a KB source) the password is a field of that form and
saves with the footer's Save. The flow above is for a secret edited on its own. Replaces the KB
"Change password" modal and the blur commit of the Feedback key.

## 7. Phase 4 — messages sweep

Rules (D10): an error says what failed and on what. A note says what the setting does in at most
two sentences. No design rationale, no internal ids. A pointer is a button named by the nav label.
Line numbers are the tree on 2026-12-12.

| File:line | Current | Proposed |
|---|---|---|
| `ui/settings.rs:779-781` | "…On Windows and X11 this switch is the only thing standing between the application and a screenshot." | "Shows the capture button in the titlebar. On Windows and X11, turn it off to block screenshots of Kubiq." |
| `ui/settings.rs:1104-1106` | "No feedback destination is configured: this build was compiled without one…" | "Reports cannot be sent. Set a URL and a key." |
| `ui/settings.rs:1113` | "A key is set but no URL: reports cannot be sent until one is." | "Add a URL to send reports." |
| `ui/settings.rs:1122` | "Leave empty to keep the current override, or the compiled default if there is none." | "Empty keeps the current URL." |
| `ui/settings.rs:1210` | "The test failed" | "Test failed: <reason>." |
| `ui/settings.rs:1366-1368` | "Saving is on the size control at the right of the status bar…" | "Choose a preset. Save the current size from the size control in the status bar." |
| `ui/settings.rs:1509` | "The host's own default" | "Default" |
| `ui/settings.rs:1717-1721` | 4-sentence index note | "Off: every search reads all files. Full text: faster search. Full text + symbols: also Go to definition." |
| `ui/settings.rs:1948-1949` | "No providers. Assistance runs on this platform's own model, or on nothing at all." | "No API providers. Add one to use a hosted or local model." |
| `ui/settings.rs:1969` | "no model chosen · Edit picks one" | "No model selected." |
| `ui/settings.rs:1979` | "the kind's own endpoint" | "Default endpoint" |
| `ui/settings.rs:2361-2365` | 4-sentence ACP switch note | "Adds <tool>'s ACP connection as a separate harness. The native connection reports more." |
| `ui/settings.rs:2911` | "No directory on this machine can hold the command." | "Cannot install: no writable folder on PATH." |
| `ui/settings.rs:2915` | "{path} — launches another build of Kubiq" | "Out of date: {path} opens a different Kubiq build." |
| `ui/settings.rs:2923-2925` | "would be written to {target}" | "Installs to {target}." |
| `ui/settings.rs:2986` | "This host has no file-manager menu Kubiq can join." | "Not available on this system." |
| `ui/settings.rs:2999` | "Installed — launches another build of Kubiq" | "Out of date: it opens a different Kubiq build." |
| `ui/settings.rs:3168` | "Add one to sign in — the harness runs its own login…" | "No identities. Add one to sign in to a harness." |
| `ui/settings.rs:4901-4903` | "Nothing here while experimental settings are off." | "Turn on Experimental settings to manage remote hosts." + button "Open Experimental" |
| `app/settings.rs:2090` | "The only harness installed here is a tool's ACP wire, and it is switched off…" | "Turn on <tool> ACP in Harnesses to add an agent definition." + button |
| `app/settings.rs:2093` | "The harness installed here cannot hold a conversation…" | "Agent definitions need a chat harness. Install one in Harnesses." |
| `ui/tools.rs:82` | "No tools yet. Add a build, a watcher, or a shell with flags — the `+` menu offers them beside the shells." | "No tools. Add one to run it from the + menu." |
| `ui/tools.rs:326` | "Where this runs instead of the project's own folder. Chosen on the machine the host runs on…" | "Folder to run in. Default: the project folder. The path is on the host machine." |
| `ui/tools.rs:422-423` | "Keep the pane open only when the command exits with an error. Redundant, and disabled…" | Gone: the `choice_group` option tip says "Keep the pane open if the command fails." |
| `ui/sink/project.rs:889` | "Kubiq's config folder keeps the project's tasks and settings out of the project entirely…" | "Config folder: outside the project. In the project: in .kubiq/, which you can commit." |
| `ui/sink/project.rs:893` | "…Switching moves them: nothing may be running in the project…" | "Where this project's tasks and settings are kept. Stop all agents and terminals in the project before you switch." |
| `ui/sink/project.rs:931` | "The data is where it was — {error}." | "Move failed: {error}. Your data did not move." |
| `ui/sink/project.rs:1007` | "What Kubiq remembers about this project, overriding the application setting…" | "Overrides the application setting. Off: every search reads all files." |
| `ui/sink/project.rs:1392` | "Set when the folder was chosen. It cannot be changed here." | "Read-only." |
| `ui/sink/project.rs:1544` | "Up to three letters for the rail's badge…" | "Up to 3 letters for the rail badge. Empty: taken from the name." |
| `ui/sink/project.rs:779`, `:800` | "Every git repository the last walk found inside this project…" | "Git repositories in this project. Tick one to show it in the explorer and on the Git screen." |
| `ui/sink/project.rs:2598` | "The path cannot be changed" | removed (P0-12) |
| `ui/sink/project.rs:2216` | "Every definition written under the application's own settings, and nothing else…" | "Offer every application agent definition. Untick to choose them one by one." |
| `ui/sink/project.rs:2257` | "Also list the agents the harnesses read from this project's own folders…" | "Also list agent definitions from this project's harness folders, marked Local." |
| `ui/sink/project.rs:2273` | "Keep every agent in every harness folder this project has…" | "Copy agent definitions between this project's harness folders. The newest copy wins." |
| `ui/sink/project.rs:2444` | "A setup saved here is offered when an agent starts in this project…" | "Offered only in this project. Forgetting the project deletes them." |
| `ui/sink/project.rs:971`, `:1717`, `:1900`, `:2236`, `:2346`; `ui/browser_settings.rs:139` | seven variants of "name this folder first" | "Create the project first." (from `requires_record`) |
| `ui/sink/project.rs:1103` | "What this project calls a mission, overriding the application-wide word…" | "This project's word for mission." |
| `ui/sink/project.rs:1998` | "A hidden lane still holds whatever work is in it…" | "A hidden lane keeps its tasks." |
| `ui/sink/project.rs:2018` | "The default board keeps missions, agents and sync…" | "A named board is a simple kanban with its own tab. Missions, agents and sync use the default board." |
| `ui/sink/project.rs:1744` | "A project that runs on a drone keeps its row here…" | "Run this project's folder and terminals on another machine through a drone." |
| `ui/sink/project.rs:1821` | "An absolute path as that machine spells it…" | "Absolute path on the remote machine." |
| `ui/sink/project.rs:1775` | "No SSH profiles yet — add one in application settings." | "No SSH profiles." + button "Open Remote" |
| `ui/sink/project.rs:1341` | "The sources this project's documents are read from…" | "Where this project's documents come from: a folder, a git repository or a Kubiq wiki." |
| `ui/catalog.rs:198` | "Skills only agents started in this project can carry…" | "Skills for agents in this project. A skill here replaces an application skill with the same id." |
| `ui/catalog.rs:743` | "Servers only agents started in this project can be given…" | "MCP servers for agents in this project. A server here replaces an application server with the same id." |
| `ui/catalog.rs:1024` | "Registering Kubiq at the authorization server…" | "Registering…" |
| `ui/catalog.rs:1025` | "Trading the code for a grant…" | "Finishing sign-in…" |
| `ui/db/settings.rs:51` | "The connections this project's databases are reached by — PostgreSQL, MySQL…" | "Database connections for this project. Passwords stay on this machine." |
| `ui/db/settings.rs:66` | "Keychain not supported: {why}" | "Passwords cannot be saved on this machine: {why}" |
| `ui/tasksrc.rs:136` | "Bind this project's board to a board somewhere else. Everything below the provider…" | "Sync this project's board with an external tracker." |
| `ui/tasksrc.rs:146` | "Nothing is bound. Pick a provider above and this page fills in…" | "Not synced. Pick a provider to start." |
| `ui/tasksrc.rs:946` | "What answers for this board. Which providers are offered is what this build ships with…" | "The tracker to sync with." |
| `ui/tasksrc.rs:1018` | "This build holds no connector family that can authenticate this provider…" | "This build cannot sign in to this provider." |
| `ui/tasksrc.rs:1023` | "No connection for this provider yet. Settings › Connections is where one is made…" | "No connection for this provider." + button "Open Connectors" |
| `ui/tasksrc.rs:1027` | "This binding names a connection this build does not hold…" | "Connection not found. Pick one to sync again." |
| `ui/tasksrc.rs:781` | "Pull is the default and stays the default…" | "Pull only reads from the tracker. Two-way also writes to it." |
| `ui/tasksrc.rs:819` | "A switch, not a merge, and consulted only when both sides changed the same field…" | "When both sides changed a field, this side wins. The other value goes into a comment." |
| `ui/tasksrc.rs:269` | "Lit where the provider accepts the write and the direction allows it…" | "Highlighted: writes this tracker accepts." |
| `ui/tasksrc.rs:651` | "Runs the filter against the board, read-only, and reports what came back…" | "Run the filter (read-only) and show what matches." |
| **Studio** `ado.rs:327` | "…Re-authenticate it in Settings › Connections." | "The credential expired. Re-authenticate it in Connectors." + button |
| **Studio** `ado.rs:332` | "No credential is filed for this connection. Azure DevOps needs a personal access token with the work-item scope (`A7`)." | "No token saved. Add a personal access token with the Work Items scope." |
| **Studio** `ado.rs:338` | "The probe did not answer. Check the instance URL and the token in Settings › Connections…" | "Azure DevOps did not answer. Check the URL and the token in Connectors." + button |
| **Studio** `ado.rs:437` | "…Add one in Settings › Connections — a personal access token with the work-item scope." | "No Azure DevOps connection. Add one in Connectors." + button |
| **Studio** `ado.rs:349-353` | 4-sentence heading note | "Sync this project's tasks with an Azure DevOps project." |
| **Studio** `ado.rs:545-549` | 3 sentences about provider calls | "Set by the connection. Use another connection for another collection." |
| **Studio** `ado.rs:582-583` | "…the projects endpoint has no name filter, so the search is over what was already fetched." | "Filter the projects in this collection." |

A "+ button" pointer whose target is Experimental tier turns Experimental on, or says "Turn on
Experimental settings first." (§9).

## 8. Phase 5 — guardrails

### Review checklist (each migrated section)

| D | Check |
|---|---|
| D1 | One header, pinned nav search, selected nav row visible, distinct icon, disabled row has a reason. |
| D2, D5 | `section_bar` on top. At most one primary. Notes at most 2 sentences, the rest in `label_hint`. |
| D3 | Simple settings apply on change. Text commits on Enter/blur with "Saved" or an error. Forms are drafts with a pinned footer. A dirty draft asks before it goes. |
| D4 | `record_list` → drill-in. No inline editor, no modal. Delete in the footer. Every destructive verb confirms in place. |
| D5 | Icon-only buttons have a tooltip. Disabled buttons stay visible and say why. |
| D6 | `status_line` under the row, scoped `banner`, `toast`, `kit::loading`. Nothing else. |
| D7–D9 | Peer groups are tabs. `choice_group` for 2–5 options, Picker above ~7, no cycle buttons. `check_box` for booleans. |
| D10 | Errors say what failed and on what. No ids. Pointers are buttons with the nav label. |
| D11, D12 | Long text elided or wrapped. Verbs column `flex_none`. Pills wrap. At 1024×640 nothing passes the edge and the footer stays pinned. |
| D13 | Before/after shots attached. Stored data and bus messages unchanged. |

### Sink fixtures and ux-shots

- Every row of §4 has an entry in `ui/sink/style.rs`. `ui/sink/settings.rs` draws one record
  section and one draft form end to end: list → drill-in → dirty → discard prompt.
- Before Phase 1, keep one baseline run at both sizes outside `target/`. After each section, run
  `--only settings-<id>` or `project-<id>`. After Phases 2 and 4, run the full set, then `--empty`.

### Tour steps to add (`app/tour.rs`)

The tour photographs the first scroll of each section only. New steps open a drill-in or a state:
`settings-tools-edit`, `project-tools-edit`, `settings-agent-definitions-edit`,
`settings-mcp-servers-edit`, `settings-skills-add`, `settings-policies-edit`,
`settings-policies-import`, `settings-connectors-certificates`, `settings-connectors-apps`,
`settings-harnesses-registry`, `settings-harnesses-add`, `settings-harnesses-edit`, `settings-assist-provider`,
`settings-remote-ssh-edit`, `settings-nav-bottom` (nav scrolled to the end),
`settings-delete-confirm` (an `inline_confirm` open), `project-general-dirty` (changed name, discard
prompt on close), `project-kb-edit`, `project-db-edit`, `project-task-sync-bound`,
`project-create-tools` (Create mode, `requires_record`).

### Lint and grep checks

A script in `_tools/`, run by `just verify`, fails on a hit under `crates/kubiq/src/ui/`:
`.opacity(0.4|0.5)` on a button chain · `px(52.)` · `field(` with a literal `false` focus ·
`confirm_modal(` or `modal(` in settings files · `Settings › <label>` where the label is not a nav
label · `(A7)`-style, `Gnn` or `Dnn` ids in settings string literals · `framed_active` outside
`ui/sink/`. The `icon_button` signature (§4 row 12) enforces the tooltip at compile time.

Update the `kubiq-ui` skill §"Settings pages" with the new primitives and this checklist.

## 9. Decisions and open questions

Decided (2026-12-12):

1. **Description.** Removed (P0-1). No project description is stored.
2. **Nav counts.** None. No nav row shows a count (§5, step 3). A record list keeps its count in
   its own header.
3. **Secrets.** A secret uses the edit/update flow of §6.12, never a blur commit.
4. **The kitchen sink.** Out of scope. Integrations and Documentation (`SectionGate::SinkOnly`) stay
   as they are. The sink still draws the new kit primitives (§8).
5. **Harness registry Add/Remove.** An action: a text verb on the row (§6.10, Harnesses).

6. **Pointer to a hidden section.** A pointer button opens the target section. Where the target is
   Experimental tier and a button exists, the button opens Experimental (Remote: "Open Experimental").
   Where no button exists, the text says "Turn on Experimental settings".
7. **Size "Save preset".** It stays on the status bar. The Size page does not get the action.

## 10. Implementation status

Written against the tree on 2026-12-12. Every phase is built except the items below. The rules and
the kit signatures are in `features/workbench.md` ("Every settings page follows one set of rules")
and in the `kubiq-ui` skill.

| Phase | State | What remains |
|---|---|---|
| P0 defects | Done. The project Description field is gone. | None. |
| 1 Kit primitives | Done: `section_bar`, `section_page`, `record_list`, `status_line`, `banner`, `toast`, `choice_group`, `text_field` and `text_field_with` (read-only, mask), `secret_row`, `requires_record`, `icon_button` with a required tip, `*_button_if` with a disabled reason, the pinned nav search, `form_page`, `draft_footer`, Picker auto-search. Every primitive has a sink fixture. | The toast is drawn at the bottom of the window, not inside the dialog (`G528`). |
| 2 Shell | Done: `kit::settings::dialog` draws both dialogs. The nav has group labels and no counts. The project dialog has no footer. | None. |
| 3 Sections | Done: Tools, Skills, MCP servers, Agent definitions (`ui/agent_definitions.rs`), Policies, Databases, Knowledge base, Connectors, Harnesses and Assist are record lists with drill-ins. Project General, project Remote and Task sync are draft forms. Simple forms and the secrets flow follow the plan. | The Agent definition editor chooses MCP servers and skills from checklist dropdowns, not a `MultiPicker` (`G520`). |
| 4 Messages | Done for the rows of section 7 in the base. | None in the base. |
| 5 Guardrails | Done: `just settings-lint` runs in `just verify`. The tour has the new steps. The `kubiq-ui` skill carries the primitives and the checklist. | `clippy -D warnings` fails on lints in `kubiq-runbook` and `kubiq-archify` (`G530`). |

The two `settings_container` tests carry the new expected section lists. The
plan stays until the rows above close. Then delete this document.
