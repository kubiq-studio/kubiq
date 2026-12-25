//! The file tree panel.
//!
//! Tree and list are the same set the host has named, arranged twice — the same two arrangements
//! the file picker draws, through the same chrome in `ui::kit::files`. What is different is what
//! a row can carry: git colour, a leading mark, a badge, a loading or truncated note, and a
//! right-click menu. The picker ticks and confirms; this panel opens and decorates.

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, DragMoveEvent, ExternalPaths, Focusable,
    InteractiveElement, IntoElement, KeyBinding, MouseButton, MouseDownEvent, ParentElement,
    Render, Rgba, SharedString, StatefulInteractiveElement, Styled, Window, div, point,
    prelude::FluentBuilder, px,
};
use gpui_component::InteractiveElementExt;
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, Size};

use kubiq_proto::files::Unwatched;

use crate::app::{AppState, MIN_QUERY};
use crate::state::RailMode;
use crate::state::explorer::sections::lens_key;
use crate::state::node::RootKind;
use crate::state::{ExplorerKey, ExplorerView, Follow, GitStatus, MenuId, Row};
use crate::theme;
use crate::ui::eid;
use crate::ui::empty::empty_panel;
use crate::ui::kit::{
    ContextItem, KubiqIcon, StripItem, StripRow, ToolStrip, badge, context_menu, disclosure,
    elided, elided_with, file_row, filter_bar, kind_icon, mono, panel, panel_header, section_label,
    twisty, view_switch,
};
use crate::ui::store::listing::DraggedObjects;

/// The roots the explorer draws a section for: the lens on screen's, in `RootKind::ALL`'s order.
/// A full mode draws no explorer, so this answers the files alone there.
///
/// Each section follows its setting (`UiSettings::explorer_sections`). On `Auto`, the databases'
/// and the queries' sections show only while the project draws the DB mode, which is opt-in, and
/// the storage and API sections only while it draws the Storage and the API mode. `Show` drops
/// that condition and `Hide` removes the section. In the Explorer lens, the project's own choice
/// comes first (`AppState::section_on`).
///
/// The KB lens draws the project files only when the project holds a KB folder, because the leaf
/// filter leaves nothing else under the project row.
pub fn roots(app: &AppState, cx: &App) -> Vec<RootKind> {
    let Some(lens) = lens_on_screen(app) else {
        return vec![RootKind::Files];
    };
    let shows = |root: RootKind| match app.workbench.rail_mode {
        RailMode::EXPLORER => app.section_on(root, cx),
        _ => app.section_default(root, cx),
    };
    lens.roots
        .iter()
        .copied()
        .filter(|root| shows(*root))
        .filter(|root| {
            *root != RootKind::Files
                || lens.roots != [RootKind::Files, RootKind::Kb]
                || !kb_folders(app, cx).is_empty()
        })
        .collect()
}

fn lens_on_screen(app: &AppState) -> Option<&'static crate::ext::rail::LensSpec> {
    app.workbench
        .rail_mode
        .spec()
        .and_then(|spec| spec.lens.as_ref())
}

/// The folder a KB source's path is read against: the main workspace's folder. Read against that,
/// the relative folders are the same in every workspace, so the leaf filter follows the workspace
/// pill (§11).
pub fn kb_root(app: &AppState, cx: &App) -> Option<String> {
    app.project(cx).and_then(|project| {
        crate::state::WindowRegistry::read(cx)
            .project(app.project_of(project, cx))
            .map(|entry| entry.record.path.clone())
    })
}

/// The project's KB folder sources that sit inside the project, as project-relative paths. The
/// empty path is a source on the project folder itself.
pub fn kb_folders(app: &AppState, cx: &App) -> Vec<String> {
    let Some(root) = kb_root(app, cx) else {
        return Vec::new();
    };
    let Some(kb) = app.kb(cx) else {
        return Vec::new();
    };
    let folders: Vec<&str> = kb
        .sources
        .iter()
        .filter_map(|source| match &source.status.source.origin {
            kubiq_proto::kb::KbOrigin::Folder { path } => Some(path.as_str()),
            _ => None,
        })
        .collect();
    folders_inside(&root, &folders)
}

/// The folders that sit inside `root`, relative to it (`state::kb::relative_in`).
fn folders_inside(root: &str, folders: &[&str]) -> Vec<String> {
    folders
        .iter()
        .filter_map(|path| crate::state::kb::relative_in(root, path))
        .collect()
}

/// The explorer's tab title: the one section's own name, or "Explorer" over several.
pub fn title(app: &AppState, cx: &App) -> &'static str {
    match roots(app, cx).as_slice() {
        [RootKind::Kb] => "Documents",
        [RootKind::Data] => "Databases",
        [RootKind::Storage] => "Storage",
        [RootKind::Apis] => "APIs",
        _ => "Explorer",
    }
}

/// The one explorer (`inbox-unified-explorer` §6.1): a section per root the lens on screen shows.
///
/// One section draws alone, exactly as its own panel did. Several draw one above the other, each
/// under a heading that folds it, and a folded section draws its heading only.
///
/// The filter field sits in the project files section. With no such section it sits at the top.
/// While the filter searches more than the project files (`state::quick_open`), a flat hit list
/// replaces the sections.
pub fn render_sections(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let has_project = app.project(cx).is_some();
    if has_project && let Some(hits) = app.quick_hits(cx) {
        return quick_list(app, hits, window, cx);
    }
    let roots = roots(app, cx);
    let workspaces = app.explorer_workspace_roots(cx);
    if !workspaces.is_empty() && roots.contains(&RootKind::Files) {
        return workspace_sections(app, &workspaces, &roots, window, cx);
    }
    let own_field = has_project && !roots.contains(&RootKind::Files);
    if let [root] = roots.as_slice()
        && !own_field
    {
        return section(*root, app, window, cx);
    }
    let mut column = panel();
    if own_field {
        column = column
            .key_context(CONTEXT)
            .child(filter_field(app, window, cx));
    }
    let single = roots.len() == 1;
    let sections = &app.workbench.explorer_sections;
    let lens = lens_key(app.workbench.rail_mode);
    for root in roots.iter().copied() {
        // One section under the field draws alone, with no heading to fold it.
        let folded = !single && sections.is_folded(lens, root);
        if !single {
            column = column.child(section_heading(root, folded, cx));
        }
        if !folded {
            // The open sections share the free height by their weights.
            let mut body = div()
                .relative()
                .flex_basis(px(0.))
                .min_h(px(0.))
                .flex()
                .flex_col()
                .child(section(root, app, window, cx));
            body.style().flex_grow = Some(if single {
                1.0
            } else {
                sections.weight(lens, root)
            });
            body.style().flex_shrink = Some(1.0);
            // The edge under an open section moves it against the next open one.
            if !single && sections.open_below(lens, &roots, root).is_some() {
                body = body.child(section_edge(root));
            }
            column = column.child(body);
        }
    }
    if !single {
        let lead = if own_field { SECTION_FIELD } else { 0.0 };
        column = column
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<SectionEdge>, _, cx| {
                    let SectionEdge(above) = *event.drag(cx);
                    let shown = self::roots(this, cx);
                    let lens = lens_key(this.workbench.rail_mode);
                    this.workbench.explorer_sections.drag_edge(
                        lens,
                        &shown,
                        above,
                        lead,
                        f32::from(event.bounds.top()),
                        f32::from(event.bounds.size.height),
                        f32::from(event.event.position.y),
                    );
                    cx.notify();
                }),
            )
            .on_drop(cx.listener(|this, _: &SectionEdge, _, cx| {
                this.remember_interface();
                cx.notify();
            }));
    }
    column.into_any_element()
}

/// The filter field's height above the sections (`state::explorer::sections::FIELD`).
const SECTION_FIELD: f32 = crate::state::explorer::sections::FIELD;

/// The edge under an open section, as a drag payload: its own type, so no other drop target
/// answers it.
#[derive(Clone, Copy)]
struct SectionEdge(RootKind);

/// What follows the pointer while an edge is dragged: nothing, the edge itself moves.
struct NoGhost;

impl Render for NoGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// The handle at the bottom of an open section's body. A drag moves the edge.
///
/// It is the last child of the body, so it paints above the section's content and takes the
/// pointer first. A line in the border colour always shows. The line turns to the accent under
/// the pointer.
fn section_edge(root: RootKind) -> impl IntoElement {
    div()
        .id(SharedString::from(format!(
            "explorer-section-edge-{}",
            root.label()
        )))
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .h(px(6.))
        .border_b_1()
        .border_color(theme::border())
        .occlude()
        .cursor(gpui::CursorStyle::ResizeUpDown)
        .hover(|this| this.bg(theme::accent_soft()).border_color(theme::accent()))
        .on_drag(SectionEdge(root), |_, _, _, cx: &mut App| {
            cx.new(|_| NoGhost)
        })
}

/// One root's section body: the panel each root used to have.
fn section(
    root: RootKind,
    app: &AppState,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    match root {
        RootKind::Files => render(app, window, cx),
        RootKind::Kb => crate::ui::kb::render(app, cx),
        RootKind::Data => crate::ui::db::explorer::render(app, cx),
        RootKind::Queries => crate::ui::db::queries::render(app, cx),
        RootKind::Storage => crate::ui::store::explorer::render(app, cx),
        RootKind::Apis => crate::ui::api::explorer::render(app, window, cx),
    }
}

/// The explorer's filter field, which ⌘P puts the caret in. A prefix widens or narrows what it
/// searches (`state::quick_open`).
fn filter_field(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    // Whether what is typed is long enough to be searching for anything. Read off the field
    // rather than off the applied filter, so the text stops being faint on the keystroke that
    // clears the floor rather than when the walk behind it lands.
    let searching = app.quick_scope(cx).needle.chars().count() >= MIN_QUERY;
    filter_bar(
        // Under the three-character floor nothing is being searched for yet, and the query
        // says so by drawing faint rather than by a message the user has to read.
        Input::new(&app.file_filter)
            .appearance(false)
            .text_color(match searching {
                true => theme::text(),
                false => theme::text_muted(),
            }),
        div().flex().flex_none().items_center().gap_1().child(
            mono("\u{2318}P", theme::text_faint())
                .text_size(theme::font(theme::Family::Content, theme::Role::Micro))
                .px_1()
                .bg(theme::surface_raised()),
        ),
        app.file_filter.read(cx).focus_handle(cx).is_focused(window),
    )
    .into_any_element()
}

/// The cross-source hit list (`inbox-unified-explorer` §8.3): the field, then the hits under a
/// heading per source. A press opens the hit. Down and Tab in the field step the cursor, Enter
/// opens the hit under it, and Escape clears the field.
fn quick_list(
    app: &AppState,
    hits: Vec<crate::state::quick_open::Hit>,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let font = f32::from(theme::font(theme::Family::Content, theme::Role::Dense));
    let cursor = app.workbench.quick_cursor;
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut last_root = None;
    for (ix, hit) in hits.iter().enumerate() {
        if last_root != Some(hit.root) {
            last_root = Some(hit.root);
            rows.push(
                div()
                    .flex_none()
                    .h(px(theme::scaled(22.0)))
                    .px_2()
                    .flex()
                    .items_center()
                    .text_size(theme::font(theme::Family::Chrome, theme::Role::Micro))
                    .text_color(theme::text_faint())
                    .child(hit.root.label())
                    .into_any_element(),
            );
        }
        let icon = match hit.root {
            RootKind::Files | RootKind::Queries => Icon::new(IconName::File),
            RootKind::Kb => Icon::new(KubiqIcon::ModeKb),
            RootKind::Data => Icon::new(IconName::LayoutDashboard),
            RootKind::Storage => Icon::new(KubiqIcon::ModeStorage),
            RootKind::Apis => Icon::new(KubiqIcon::ModeApi),
        };
        let name = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_none()
                    .text_color(theme::text())
                    .child(hit.label.clone()),
            )
            .child(elided(
                ("quick-open-detail", ix),
                hit.detail.clone(),
                theme::text_faint(),
                px(font),
            ));
        let line = crate::ui::kit::tree::tree_line(
            ("quick-open-row", ix),
            0,
            ix == cursor,
            font,
            crate::ui::kit::tree::Disclosure::Leaf,
            icon.with_size(Size::XSmall).text_color(theme::text_muted()),
            name,
        )
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.pick_quick_hit(ix, window, cx);
        }));
        rows.push(line.into_any_element());
    }
    // Under the floor nothing is searched yet, so an empty list is not "nothing matches".
    let nothing = hits.is_empty() && app.quick_scope(cx).needle.chars().count() >= MIN_QUERY;
    panel()
        .key_context(CONTEXT)
        .on_action(cx.listener(|this, _: &ExplorerFocusTree, _, cx| {
            this.step_quick_cursor(cx);
        }))
        .on_action(cx.listener(|this, _: &ExplorerEnter, window, cx| {
            let at = this.workbench.quick_cursor;
            this.pick_quick_hit(at, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ExplorerDismiss, window, cx| {
            this.file_filter
                .clone()
                .update(cx, |state, cx| state.set_value("", window, cx));
        }))
        .border_r_1()
        .border_color(theme::border())
        .child(filter_field(app, window, cx))
        .child(crate::ui::kit::scroll_area(
            "quick-open-bar",
            div()
                .id("quick-open")
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .children(nothing.then(|| empty_panel("Nothing matches")))
                .children(rows),
        ))
        .into_any_element()
}

/// A section's heading: a twisty and the root's name. A press folds or unfolds the section.
fn section_heading(root: RootKind, folded: bool, cx: &mut Context<AppState>) -> impl IntoElement {
    let toggle = cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_root_fold(root, cx));
    fold_heading(
        SharedString::from(format!("explorer-section-{}", root.label())),
        root.label().into(),
        folded,
    )
    .on_click(toggle)
}

/// The Explorer lens with two or more open workspaces (§11): a files section per workspace, the
/// one on screen first, each under a `⎇ <branch>` heading that folds it. The shared sources
/// follow under one `SHARED` label, each under its own heading as before.
fn workspace_sections(
    app: &AppState,
    workspaces: &[kubiq_proto::ids::ProjectId],
    roots: &[RootKind],
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let mut column = panel();
    for (ix, root) in workspaces.iter().copied().enumerate() {
        let folded = app.workbench.folded_workspaces.contains(&root);
        let label = format!("\u{2387} {}", app.root_label(root, cx));
        column =
            column.child(
                fold_heading(
                    SharedString::from(format!("explorer-workspace-{root}")),
                    label.into(),
                    folded,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.toggle_workspace_fold(root, cx)
                })),
            );
        if folded {
            continue;
        }
        let body = match ix {
            // The shown workspace's section is the explorer as it always was.
            0 => render(app, window, cx),
            _ => workspace_section(app, root, cx),
        };
        column = column.child(div().flex_1().min_h(px(0.)).flex().flex_col().child(body));
    }
    let shared: Vec<RootKind> = roots
        .iter()
        .copied()
        .filter(|root| *root != RootKind::Files)
        .collect();
    if !shared.is_empty() {
        column = column.child(
            div()
                .flex_none()
                .h(px(theme::scaled(22.0)))
                .px_2()
                .flex()
                .items_center()
                .text_size(theme::font(theme::Family::Chrome, theme::Role::Micro))
                .text_color(theme::text_faint())
                .child("SHARED"),
        );
    }
    for root in shared {
        let folded = app
            .workbench
            .explorer_sections
            .is_folded(lens_key(app.workbench.rail_mode), root);
        column = column.child(section_heading(root, folded, cx));
        if !folded {
            column = column.child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .flex_col()
                    .child(section(root, app, window, cx)),
            );
        }
    }
    column.into_any_element()
}

/// The files section of a workspace that is not on screen: its tree, read only. A press on a file
/// opens a tab that reads from that workspace. A press on a folder opens or shuts it. The
/// right-click menu offers Open and **Compare with ⎇ <shown>**. The filter does not reach it.
fn workspace_section(
    app: &AppState,
    root: kubiq_proto::ids::ProjectId,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(explorer) = app.root_explorer(root) else {
        return div().into_any_element();
    };
    let font = f32::from(theme::font(theme::Family::Content, theme::Role::Dense));
    let tree = explorer.view == ExplorerView::Tree;
    let rows: Vec<AnyElement> = explorer
        .drawn_rows("")
        .iter()
        .map(|row| workspace_line(root, row, tree, font, cx))
        .collect();
    let mut body = div()
        .id(SharedString::from(format!(
            "explorer-workspace-tree-{root}"
        )))
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .border_r_1()
        .border_color(theme::border())
        .children(rows);
    if let Some((menu_root, _, at)) = &app.workbench.workspace_row_menu
        && *menu_root == root
    {
        let items: Vec<ContextItem> = app
            .workspace_row_menu_rows(cx)
            .into_iter()
            .map(|(label, _)| ContextItem::new(label))
            .collect();
        body = body.child(context_menu(
            "explorer-workspace-menu",
            point(px(at.0), px(at.1)),
            items,
            crate::ui::indexed(&cx.entity(), |this, index, _, cx| {
                this.pick_workspace_row_menu(index, cx);
            }),
            crate::ui::handler(&cx.entity(), |this, _, cx| {
                this.dismiss_workspace_row_menu(cx)
            }),
        ));
    }
    crate::ui::kit::scroll_area(
        SharedString::from(format!("explorer-workspace-bar-{root}")),
        body,
    )
    .into_any_element()
}

/// One row of another workspace's section: the twisty, the icon, the name and the git badge.
fn workspace_line(
    root: kubiq_proto::ids::ProjectId,
    row: &Row,
    tree: bool,
    font_size: f32,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let id = format!("{root}/{}", row.path);
    let mut line = file_row(
        eid("explorer-workspace-row", &id),
        row.depth,
        false,
        false,
        false,
        font_size,
    );
    if tree && row.is_dir {
        let folder = row.path.clone();
        line = line.child(twisty(
            eid("explorer-workspace-twisty", &id),
            row.expanded,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_folder_in(root, folder.clone(), cx);
            }),
        ));
    }
    line = line
        .child(kind_icon(row.is_dir, icon_colour(row.git, row.readable)))
        .child(elided_with(
            eid("explorer-workspace-name", &id),
            row.name.clone(),
            match row.path.is_empty() {
                true => row.name.clone(),
                false => row.path.clone(),
            },
            name_colour(row.git, row.readable),
            px(font_size),
        ));
    if let Some(text) = row.git.and_then(GitStatus::badge) {
        line = line.child(badge(text, git_colour(row.git)));
    }
    if row.loading && row.expanded {
        line = line.child(
            mono("\u{2026}", theme::text_faint())
                .text_size(theme::font(theme::Family::Content, theme::Role::Meta))
                .flex_none(),
        );
    }
    let menu_path = row.path.clone();
    line = line.on_mouse_down(
        MouseButton::Right,
        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.open_workspace_row_menu(
                root,
                menu_path.clone(),
                (f32::from(event.position.x), f32::from(event.position.y)),
                cx,
            );
        }),
    );
    if !row.readable {
        return line.into_any_element();
    }
    let path = row.path.clone();
    let is_dir = row.is_dir;
    line.on_click(
        cx.listener(move |this, _: &ClickEvent, _, cx| match is_dir {
            true => this.toggle_folder_in(root, path.clone(), cx),
            false => this.open_in_workspace_section(root, path.clone(), cx),
        }),
    )
    .into_any_element()
}

/// A heading that folds what is under it: a twisty and a label.
fn fold_heading(id: SharedString, label: SharedString, folded: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(crate::state::explorer::sections::HEADING))
        .px_2()
        .flex()
        .items_center()
        .gap_1()
        .border_b_1()
        .border_color(theme::border())
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()))
        .text_size(theme::font(theme::Family::Chrome, theme::Role::Micro))
        .text_color(theme::text_muted())
        .child(
            Icon::new(if folded {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            })
            .with_size(Size::XSmall),
        )
        .child(label)
}

/// The colour a row's name and dot take from its git state. Status is never shown by wording alone.
///
/// Nothing to say about a file is the muted default, which is also what every row looks like until
/// something reads a repository.
pub fn git_colour(status: Option<GitStatus>) -> Rgba {
    match status {
        None => theme::text_muted(),
        Some(GitStatus::Modified) => theme::warning(),
        Some(GitStatus::Untracked) => theme::success(),
        Some(GitStatus::Conflict) => theme::danger(),
        Some(GitStatus::Staged) => theme::info(),
        Some(GitStatus::Ignored) => theme::text_faint(),
    }
}

fn name_colour(status: Option<GitStatus>, readable: bool) -> Rgba {
    match status {
        None if readable => theme::text(),
        // Something the host will not open reads as unavailable rather than as unremarkable.
        None => theme::text_faint(),
        Some(GitStatus::Ignored) => theme::text_faint(),
        Some(other) => git_colour(Some(other)),
    }
}

fn icon_colour(status: Option<GitStatus>, readable: bool) -> Rgba {
    match status {
        Some(GitStatus::Ignored) | None if !readable => theme::text_faint(),
        Some(_) => git_colour(status),
        None => theme::text_faint(),
    }
}

/// The row under the pointer during a drag. It carries the path alone: where a drop would put it
/// is the folder's answer, not the drag's.
///
/// Its own payload type, so a row dragged inside the tree (a move) and files dragged in from the
/// platform's file manager (`ExternalPaths`, an import) never answer each other's drop. A Storage
/// listing takes it too, as an upload (`ui/store/listing.rs`).
#[derive(Clone)]
pub(crate) struct DraggedPath(pub(crate) String);

/// What follows the pointer during a drag. The row stays where it is and a label travels, the same
/// shape the task board's drag has.
pub(crate) struct Ghost(pub(crate) SharedString);

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .bg(theme::surface_raised())
            .border_l(px(theme::accent_edge()))
            .border_color(theme::accent())
            .text_size(theme::font(theme::Family::Content, theme::Role::Label))
            .text_color(theme::text())
            .child(self.0.clone())
    }
}

/// The key context the panel is answered in, and the one the component library gives the field
/// inside it.
const CONTEXT: &str = "Explorer";
const FIELD_CONTEXT: &str = "Explorer > Input";

gpui::actions!(
    kubiq_explorer,
    [
        ExplorerUp,
        ExplorerDown,
        ExplorerOut,
        ExplorerInto,
        ExplorerEnter,
        ExplorerShiftEnter,
        ExplorerDelete,
        ExplorerDismiss,
        ExplorerFocusTree,
        ExplorerFocusFilter,
        ExplorerCopy,
        ExplorerCut,
        ExplorerPaste
    ]
);

/// Copy, cut and paste on the tree: the platform's own chord for each, `⌘` on macOS and `Ctrl`
/// elsewhere, as its file manager has them.
const CLIPBOARD_KEYS: [&str; 3] = if cfg!(target_os = "macos") {
    ["cmd-c", "cmd-x", "cmd-v"]
} else {
    ["ctrl-c", "ctrl-x", "ctrl-v"]
};

/// The key that removes the row the keyboard is on.
///
/// Backspace on macOS and Delete elsewhere, which is what each platform's own file manager uses.
/// Both are bound on every platform all the same: a keyboard is not always the one the operating
/// system came with, and the one that is idiomatic here is never wrong on the other.
const DELETE_KEYS: [&str; 4] = if cfg!(target_os = "macos") {
    ["backspace", "shift-backspace", "delete", "shift-delete"]
} else {
    ["delete", "shift-delete", "backspace", "shift-backspace"]
};

/// The keys the panel answers to, and where each is live.
///
/// **This is the default for every tree in Kubiq**, and the rule behind it is one sentence: the
/// filter above a tree and the tree itself are two focuses, and a key means what the focus it is
/// aimed at says it means. So the field keeps every key a field keeps — Backspace first of all,
/// which must never reach a file — and the tree's own keys are bound at the panel, where they are
/// only reachable once the tree holds the keyboard.
///
/// Three keys cross the boundary, because a field with a list under it is one control to the hand:
/// Down and Tab step from the field onto the tree, Escape clears the query from either, and Enter
/// opens what the query landed on without asking the user to leave the field first. Shift+Tab and
/// Tab step back off the tree onto the field.
pub fn key_bindings() -> Vec<KeyBinding> {
    fn panel<A: gpui::Action>(key: &str, action: A) -> KeyBinding {
        KeyBinding::new(key, action, Some(CONTEXT))
    }
    // The field's own, bound at the field's depth for the reason `ui::file_picker::key_bindings`
    // gives: the component library binds at the deepest node, so a binding on the panel alone
    // would never be reached while the caret is in the field.
    fn field<A: gpui::Action>(key: &str, action: A) -> KeyBinding {
        KeyBinding::new(key, action, Some(FIELD_CONTEXT))
    }

    let mut binds = vec![
        panel("up", ExplorerUp),
        panel("down", ExplorerDown),
        panel("left", ExplorerOut),
        panel("right", ExplorerInto),
        panel("enter", ExplorerEnter),
        panel("shift-enter", ExplorerShiftEnter),
        panel("escape", ExplorerDismiss),
        panel("tab", ExplorerFocusFilter),
        panel("shift-tab", ExplorerFocusFilter),
        field("down", ExplorerFocusTree),
        field("tab", ExplorerFocusTree),
        field("enter", ExplorerEnter),
        field("escape", ExplorerDismiss),
    ];
    // Delete is the panel's alone. There is no version of it at the field: Backspace is how a
    // query is corrected, and a tree that removed a file because the field had run out of letters
    // to delete would be indefensible.
    binds.extend(DELETE_KEYS.map(|key| panel(key, ExplorerDelete)));
    // The clipboard chords are the panel's alone too, on the same reasoning: in the field they
    // copy, cut and paste its text, which the component library binds deeper and keeps. On the
    // tree they are deeper than the window's own paste (a picture becoming a tab), which gets the
    // key back whenever the tree has nothing to paste.
    let [copy, cut, paste] = CLIPBOARD_KEYS;
    binds.push(panel(copy, ExplorerCopy));
    binds.push(panel(cut, ExplorerCut));
    binds.push(panel(paste, ExplorerPaste));
    binds
}

fn answer(
    this: &mut AppState,
    key: ExplorerKey,
    window: &mut gpui::Window,
    cx: &mut Context<AppState>,
) {
    if !this.press_explorer_key(key, window, cx) {
        cx.propagate();
    }
}

/// The panel header: `panel_header`'s shape, with the workspace dropdown in the label's slot when
/// the folder is a git repository (D254). The buttons to its right are a `kit::ToolStrip`: in a
/// narrow panel what does not fit moves into its More panel, and the label keeps a minimum width.
fn header(trigger: Option<AnyElement>, actions: impl IntoElement) -> AnyElement {
    let trigger = trigger.unwrap_or_else(|| section_label("Explorer").into_any_element());
    div()
        .h(px(38.))
        .px_3()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w(px(64.))
                .flex()
                .items_center()
                .child(trigger),
        )
        .child(actions)
        .into_any_element()
}

pub fn render(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    // With no project there is no folder to list. The panel stays, so the emptiness is explained
    // and the width the user dragged survives a project opening.
    if app.project(cx).is_none() {
        return panel()
            .border_r_1()
            .border_color(theme::border())
            .child(panel_header("Explorer", div()))
            .child(empty_panel("No project open"))
            .into_any_element();
    }

    // The tree belongs to the project; the filter belongs to the window, because there is one
    // field above N trees.
    let Some(explorer) = app.explorer(cx) else {
        return div().into_any_element();
    };
    let selected = explorer.selected.clone();
    let view = explorer.view;
    let tree = view == ExplorerView::Tree;
    let menu = explorer.menu.clone();
    let menu_open = app.workbench.open_menu == Some(MenuId::Explorer);
    // Which folder a drop would land in, which is the only answer the user gets before letting go.
    // Only while something is being dragged: a drag that ended anywhere but on the tree — or left
    // the window — never told it so, and must not leave a row lit.
    let drop_onto = explorer.drop_onto.clone().filter(|_| cx.has_active_drag());

    // Whether the tree itself holds the keyboard, which is what deepens the cursor bar.
    let on_tree = app.explorer_focus.is_focused(window);
    // The lens's leaf filter (`inbox-unified-explorer` §5.3) is in the rows already: the DB lens
    // draws query files, the KB lens the KB folders inside the project.
    let drawn = explorer.drawn_rows(&app.workbench.file_filter);
    // The project's own row is drawn whatever the filter says, so "nothing matches" is what a
    // filter leaving nothing *under* it looks like.
    let filtered_out =
        !app.workbench.file_filter.trim().is_empty() && drawn.iter().all(|row| row.path.is_empty());
    // The folders of this project the host serves over HTTP: they wear a globe.
    let project = app.project(cx);
    let published =
        |rel: &str| project.and_then(|project| app.publishes.of_folder(project, rel).cloned());
    let shared =
        |rel: &str| project.is_some_and(|project| app.shares.of_path(project, rel).is_some());
    let rows: Vec<AnyElement> = drawn
        .iter()
        .map(|row| {
            // The tree scales with the content family, the same knob as the editor and the
            // terminal, so a zoom dresses every surface code is read on at once. The tree is the
            // densest of them, which is what `Role::Dense` names.
            let font = f32::from(theme::font(theme::Family::Content, theme::Role::Dense));
            let lit = drop_onto.as_deref() == Some(row.path.as_str());
            line(
                row,
                tree,
                selected.as_deref(),
                font,
                lit,
                on_tree,
                published(&row.path).filter(|_| row.is_dir),
                shared(&row.path),
                cx,
            )
        })
        .collect();

    let mut body = panel()
        .id("explorer")
        .key_context(CONTEXT)
        .on_action(
            cx.listener(|this, _: &ExplorerUp, window, cx| {
                answer(this, ExplorerKey::Up, window, cx)
            }),
        )
        .on_action(cx.listener(|this, _: &ExplorerDown, window, cx| {
            answer(this, ExplorerKey::Down, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ExplorerOut, window, cx| {
            answer(this, ExplorerKey::Left, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ExplorerInto, window, cx| {
            answer(this, ExplorerKey::Right, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ExplorerEnter, window, cx| {
            answer(this, ExplorerKey::Enter, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ExplorerShiftEnter, window, cx| {
            answer(this, ExplorerKey::ShiftEnter, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ExplorerDismiss, window, cx| {
            answer(this, ExplorerKey::Dismiss, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ExplorerDelete, window, cx| {
            answer(this, ExplorerKey::Delete, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ExplorerFocusTree, window, cx| {
            this.focus_explorer_tree(window, cx)
        }))
        .on_action(cx.listener(|this, _: &ExplorerFocusFilter, window, cx| {
            this.focus_explorer_filter(window, cx)
        }))
        .on_action(cx.listener(|this, _: &ExplorerCopy, _, cx| {
            if !this.copy_explorer_cursor(false, cx) {
                cx.propagate();
            }
        }))
        .on_action(cx.listener(|this, _: &ExplorerCut, _, cx| {
            if !this.copy_explorer_cursor(true, cx) {
                cx.propagate();
            }
        }))
        .on_action(cx.listener(|this, _: &ExplorerPaste, _, cx| {
            if !this.paste_explorer_cursor(cx) {
                cx.propagate();
            }
        }))
        .border_r_1()
        .border_color(theme::border())
        .child(header(
            crate::ui::workspace::explorer_trigger(app, cx).map(|trigger| {
                div()
                    .flex()
                    .items_center()
                    .min_w(px(0.))
                    .child(trigger)
                    .children(crate::ui::workspace::explorer_refresh(app, cx))
                    .into_any_element()
            }),
            ToolStrip::new("explorer-actions")
                .end()
                .item(
                    StripItem::element(
                        "explorer-view",
                        60.,
                        view_switch(
                            "explorer-tree",
                            "explorer-list",
                            tree,
                            cx.listener(|this, _, _, cx| {
                                this.set_explorer_view(ExplorerView::Tree, cx)
                            }),
                            cx.listener(|this, _, _, cx| {
                                this.set_explorer_view(ExplorerView::List, cx)
                            }),
                        ),
                    )
                    .inline("View"),
                )
                .item(StripItem::button(
                    "explorer-new",
                    IconName::Plus,
                    "New file or folder",
                    false,
                    cx.listener(|this, event: &ClickEvent, _, cx| {
                        // The plus is the empty-area menu: new file and new folder live there,
                        // because that is where those two are asked for with no row in mind.
                        let at = event.position();
                        this.open_explorer_menu(None, (f32::from(at.x), f32::from(at.y)), cx);
                    }),
                ))
                .item(
                    StripItem::element("explorer-follow", 30., follow_button(explorer.follow, cx))
                        .rows(vec![
                            StripRow::new(explorer.follow.label())
                                .icon(KubiqIcon::ExplorerFollow)
                                .active(explorer.follow != Follow::Off)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.cycle_explorer_follow(cx)),
                                ),
                        ]),
                )
                .item(StripItem::button(
                    "explorer-collapse",
                    IconName::ChevronsUpDown,
                    "Collapse all folders",
                    false,
                    cx.listener(|this, _, _, cx| this.collapse_explorer(cx)),
                ))
                .item(StripItem::button(
                    "explorer-hidden",
                    IconName::Eye,
                    "Show hidden files",
                    app.workbench.settings.ui.explorer_hidden,
                    cx.listener(|this, _, _, cx| this.toggle_explorer_hidden(cx)),
                )),
        ))
        .children(bookmarks_section(app, cx))
        .child(filter_field(app, window, cx))
        .child(crate::ui::kit::scroll_area_with(
            "explorer-tree-bar",
            &app.explorer_scroll,
            div()
                .id("explorer-tree")
                // The tree is a focus of its own, separate from the filter above it. Every key the
                // panel binds is live only from here.
                .track_focus(&app.explorer_focus)
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.open_explorer_menu(
                            None,
                            (f32::from(event.position.x), f32::from(event.position.y)),
                            cx,
                        );
                    }),
                )
                // The panel itself is the project's root: a row dragged onto empty space moves to
                // the top level. A folder row claims the drop before this sees it.
                .when(drop_onto.as_deref() == Some(""), |this| {
                    this.bg(theme::accent_soft())
                })
                .on_drag_move(
                    cx.listener(|this, event: &DragMoveEvent<DraggedPath>, _, cx| {
                        if event.bounds.contains(&event.event.position) {
                            this.drag_path_over(Some(String::new()), cx);
                        }
                    }),
                )
                .on_drop(cx.listener(|this, dragged: &DraggedPath, _, cx| {
                    this.drop_path_on(dragged.0.clone(), String::new(), cx);
                }))
                // Files from the platform's file manager are copied in: onto empty space they
                // land at the top level, and a row claims them before this sees them. Leaving the
                // panel puts the light out, since nothing else in the window would.
                .on_drag_move(
                    cx.listener(|this, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                        let over = event.bounds.contains(&event.event.position);
                        this.drag_path_over(over.then(String::new), cx);
                    }),
                )
                .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                    cx.stop_propagation();
                    this.drop_external_paths_on(paths.paths(), String::new(), cx);
                }))
                // Objects dragged from a Storage listing download into the project root; a folder
                // row claims them before this sees them.
                .on_drag_move(
                    cx.listener(|this, event: &DragMoveEvent<DraggedObjects>, _, cx| {
                        let over = event.bounds.contains(&event.event.position);
                        this.drag_path_over(over.then(String::new), cx);
                    }),
                )
                .on_drop(cx.listener(|this, dragged: &DraggedObjects, _, cx| {
                    cx.stop_propagation();
                    this.store_drop_download(
                        dragged.conn,
                        dragged.root.clone(),
                        dragged.keys.clone(),
                        String::new(),
                        cx,
                    );
                }))
                .children(filtered_out.then(|| empty_panel("Nothing matches")))
                .children(rows),
        ));

    if menu_open && let Some(menu) = menu {
        let epoch = menu.epoch;
        let items: Vec<ContextItem> = menu
            .entries()
            .into_iter()
            .map(|entry| {
                if entry.is_separator() {
                    return ContextItem::separator();
                }
                let mut item = ContextItem::new(menu.label_of(entry));
                if entry.action == crate::state::ExplorerAction::OpenPublished
                    && let (Some(project), Some(rel)) = (app.project(cx), menu.path.as_deref())
                    && let Some(publish) = app.publishes.of_folder(project, rel)
                {
                    item = item.tooltip(crate::app::publish::publish_tip(publish));
                }
                match entry.enabled {
                    true => item,
                    false => item.disabled(),
                }
            })
            .collect();
        body = body.child(context_menu(
            "explorer-menu",
            point(px(menu.x), px(menu.y)),
            items,
            crate::ui::indexed(&cx.entity(), |this, index, window, cx| {
                this.pick_explorer_action(index, window, cx);
            }),
            crate::ui::handler(&cx.entity(), move |this, _, cx| {
                this.dismiss_explorer_menu(epoch, cx)
            }),
        ));
    }

    body.into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn line(
    row: &Row,
    tree: bool,
    selected: Option<&str>,
    font_size: f32,
    lit: bool,
    focused: bool,
    published: Option<kubiq_proto::publish::PublishInfo>,
    shared: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let path = row.path.clone();
    let is_selected = selected == Some(row.path.as_str());
    let readable = row.readable;

    let mut line = file_row(
        eid("explorer-row", &row.path),
        row.depth,
        is_selected,
        row.on_cursor,
        focused,
        font_size,
    );

    // A folder is a drop target: it says so by lighting up, and it claims the drop before the
    // panel behind it — which is the project's root — can take it.
    if row.is_dir && readable {
        let folder = row.path.clone();
        let dropped = row.path.clone();
        line = line
            .when(lit, |this| this.bg(theme::accent_soft()))
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedPath>, _, cx| {
                    if event.bounds.contains(&event.event.position) {
                        cx.stop_propagation();
                        this.drag_path_over(Some(folder.clone()), cx);
                    }
                }),
            )
            .on_drop(cx.listener(move |this, dragged: &DraggedPath, _, cx| {
                cx.stop_propagation();
                this.drop_path_on(dragged.0.clone(), dropped.clone(), cx);
            }));
    }

    // Files from the platform's file manager land in the folder the row is — or, for a file row,
    // the folder holding it, which is the row that lights. The project's own row is a folder and
    // takes them at the top level.
    if readable {
        let into = match row.is_dir {
            true => row.path.clone(),
            false => parent_of(&row.path),
        };
        let lit_into = into.clone();
        let objects_into = into.clone();
        line = line
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                    if event.bounds.contains(&event.event.position) {
                        cx.stop_propagation();
                        this.drag_path_over(Some(lit_into.clone()), cx);
                    }
                }),
            )
            .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
                cx.stop_propagation();
                this.drop_external_paths_on(paths.paths(), into.clone(), cx);
            }));
        // Objects dragged from a Storage listing download into the same folder.
        let lit_into = objects_into.clone();
        let into = objects_into;
        line = line
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedObjects>, _, cx| {
                    if event.bounds.contains(&event.event.position) {
                        cx.stop_propagation();
                        this.drag_path_over(Some(lit_into.clone()), cx);
                    }
                }),
            )
            .on_drop(cx.listener(move |this, dragged: &DraggedObjects, _, cx| {
                cx.stop_propagation();
                this.store_drop_download(
                    dragged.conn,
                    dragged.root.clone(),
                    dragged.keys.clone(),
                    into.clone(),
                    cx,
                );
            }));
    }

    if tree && row.is_dir {
        let folder = row.path.clone();
        line = line.child(twisty(
            eid("explorer-twisty", &row.path),
            row.expanded,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_folder(folder.clone(), cx);
            }),
        ));
    }

    line = line.child(kind_icon(row.is_dir, icon_colour(row.git, readable)));

    line = line.child(elided_with(
        eid("explorer-name", &row.path),
        row.name.clone(),
        match row.path.is_empty() {
            true => row.name.clone(),
            false => row.path.clone(),
        },
        name_colour(row.git, readable),
        px(font_size),
    ));

    if let Some(text) = row.git.and_then(GitStatus::badge) {
        line = line.child(badge(text, git_colour(row.git)));
    }

    // A folder that is a repository of its own says so, in both views: the merged map draws real
    // badges inside it and nothing else would show where it begins. A submodule and an
    // independent tree read the same, and differ by one word in the tooltip.
    if let Some(repo) = &row.repo {
        let kind = match repo.submodule {
            true => "submodule",
            false => "repository",
        };
        let tip: SharedString = match repo.head.is_empty() {
            true => format!("{kind} (unreadable)").into(),
            false => format!("{kind} \u{2014} {}", repo.head).into(),
        };
        // The icon alone, with the branch in its tooltip: a branch name beside it took the width
        // that the folder's own name needs.
        line = line.child(
            div()
                .id(eid("explorer-repo", &row.path))
                .flex()
                .flex_none()
                .items_center()
                .child(
                    Icon::new(KubiqIcon::GitBranch)
                        .with_size(Size::XSmall)
                        .text_color(theme::text_faint()),
                )
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                }),
        );
    }

    if shared {
        line = line.child(
            div()
                .id(eid("explorer-shared", &row.path))
                .flex()
                .flex_none()
                .items_center()
                .child(
                    Icon::new(KubiqIcon::ActionShare)
                        .with_size(Size::XSmall)
                        .text_color(theme::accent()),
                )
                .tooltip(|window, cx| {
                    gpui_component::tooltip::Tooltip::new("Shared via wormhole").build(window, cx)
                }),
        );
    }

    if let Some(publish) = published {
        line = line.child(
            div()
                .id(eid("explorer-published", &row.path))
                .flex()
                .flex_none()
                .items_center()
                .child(
                    Icon::new(IconName::Globe)
                        .with_size(Size::XSmall)
                        .text_color(theme::accent()),
                )
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(crate::app::publish::publish_tip(
                        &publish,
                    ))
                    .build(window, cx)
                }),
        );
    }

    if row.loading && row.expanded {
        line = line.child(
            mono("\u{2026}", theme::text_faint())
                .text_size(theme::font(theme::Family::Content, theme::Role::Meta))
                .flex_none(),
        );
    }

    if row.truncated {
        line = line.child(
            mono("+", theme::text_faint())
                .text_size(theme::font(theme::Family::Content, theme::Role::Meta))
                .flex_none(),
        );
    }

    // The topmost folder the host's watch does not keep fresh says so at the row's far end. A
    // folder cut short is a warning; an ignored folder is only a note.
    if let Some(reason) = row.unwatched {
        let (tip, colour): (SharedString, _) = match reason {
            Unwatched::Ignored => (
                "Not refreshed automatically: the ignore rules exclude this folder. \
                 Refresh by hand."
                    .into(),
                theme::text_faint(),
            ),
            Unwatched::TooMany { count } => (
                format!(
                    "Not refreshed completely: too many items ({count}). The tree shows only \
                     the first ones read, so new items can be missing."
                )
                .into(),
                theme::warning(),
            ),
        };
        line = line.child(
            div()
                .id(eid("explorer-unwatched", &row.path))
                .flex()
                .flex_none()
                .items_center()
                .child(
                    Icon::new(IconName::EyeOff)
                        .with_size(Size::XSmall)
                        .text_color(colour),
                )
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                }),
        );
    }

    if !row.trailing.is_empty() {
        line = line.child(
            div()
                .flex()
                .flex_none()
                .max_w(px(140.))
                .font_family(theme::MONO_FONT)
                .child(elided(
                    eid("explorer-trailing", &row.path),
                    row.trailing.clone(),
                    theme::text_faint(),
                    theme::font(theme::Family::Content, theme::Role::Label),
                )),
        );
    }

    let menu_path = path.clone();
    line = line.on_mouse_down(
        MouseButton::Right,
        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.open_explorer_menu(
                Some(menu_path.clone()),
                (f32::from(event.position.x), f32::from(event.position.y)),
                cx,
            );
        }),
    );

    // A row the host will not follow is drawn and does nothing: there is nothing behind it to
    // list or to open. The menu still opens, so the path can be copied.
    if !readable {
        return line.into_any_element();
    }

    // The project itself is not draggable: there is nowhere above it to drop it.
    if row.path.is_empty() {
        return line
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.click_explorer_row(String::new(), false, window, cx);
            }))
            .into_any_element();
    }

    let ghost: SharedString = row.name.clone().into();
    line = line.on_drag(DraggedPath(path.clone()), move |_, _, _, cx: &mut App| {
        let ghost = ghost.clone();
        cx.new(|_| Ghost(ghost))
    });

    let double_path = path.clone();
    let is_dir = row.is_dir;
    line.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
        // A folder is toggled by the first click of a double-click; the second does nothing, so
        // the folder is not shut again under the pointer.
        if is_dir && event.click_count() > 1 {
            return;
        }
        let mods = event.modifiers();
        let permanent = mods.shift || mods.platform;
        this.click_explorer_row(path.clone(), permanent, window, cx);
    }))
    .on_double_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
        if is_dir {
            return;
        }
        this.double_click_explorer_row(double_path.clone(), cx);
    }))
    .into_any_element()
}

/// The folder holding a project-relative path. Empty is the project's root.
fn parent_of(path: &str) -> String {
    path.rsplit_once('/')
        .map(|(parent, _)| parent.to_string())
        .unwrap_or_default()
}

/// The follow button: a crosshair that says whether the tree tracks the active editor.
///
/// Three states in one control, cycled by clicking it — off, revealed once, and locked — because
/// the middle one is a verb and the last one is a mode, and a user asking for the first rarely
/// wants the second. Faint when off, accent when set to reveal once, accent on a tinted ground
/// when locked.
fn follow_button(state: Follow, cx: &mut Context<AppState>) -> impl IntoElement {
    // The crosshair is faint when off, accent when it reveals once, and accent on a lit ground
    // when it is locked to the editor.
    let colour = match state {
        Follow::Off => theme::text_faint(),
        _ => theme::accent(),
    };
    let mark = Icon::new(KubiqIcon::ExplorerFollow)
        .with_size(Size::Small)
        .text_color(colour);
    div()
        .id("explorer-follow")
        .size(px(30.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(state == Follow::Locked, |this| {
            this.bg(theme::accent_soft())
        })
        .hover(|this| this.bg(theme::hover()))
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(state.label()).build(window, cx)
        })
        .child(mark)
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.cycle_explorer_follow(cx)))
}

/// The project's written-down places, above the filter and outside the tree's focus so neither
/// the tree's keymap nor its cursor knows this is here.
///
/// Plain rows, not a second tree: there is no twisty, no indent and no key handling — a bookmark
/// is a destination with a name, and the only thing to do with one is go there.
fn bookmarks_section(app: &AppState, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let marks: Vec<(usize, String, crate::state::Destination, bool)> = app
        .bookmarks(cx)
        .iter()
        .enumerate()
        .map(|(ix, mark)| (ix, mark.name.clone(), mark.dest.clone(), mark.adrift))
        .collect();
    if marks.is_empty() {
        return None;
    }
    let open = app.workbench.bookmarks_open;
    let count = marks.len().to_string();
    let font = f32::from(theme::font(theme::Family::Content, theme::Role::Dense));

    let rows: Vec<AnyElement> = marks
        .into_iter()
        .map(|(ix, name, dest, adrift)| {
            let colour = if adrift {
                // A bookmark that lost its line says so; it is not quietly repaired.
                theme::warning()
            } else {
                theme::text_muted()
            };
            div()
                .id(("bookmark", ix))
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .px_3()
                .py(px(2.))
                .cursor_pointer()
                .hover(|this| this.bg(theme::hover()))
                .child(elided(("bookmark-name", ix), name, colour, px(font)))
                .when(adrift, |this| this.child(badge("adrift", theme::warning())))
                .on_click(cx.listener(move |this, _, _, cx| this.navigate(dest.clone(), cx)))
                .into_any_element()
        })
        .collect();

    Some(
        div()
            .flex()
            .flex_col()
            .flex_none()
            .child(disclosure(
                "explorer-bookmarks",
                "Bookmarks",
                badge(&count, theme::text_faint()),
                open,
                cx.listener(|this, _, _, cx| this.toggle_bookmarks_section(cx)),
            ))
            .when(open, |this| {
                this.child(
                    crate::ui::kit::scroll_area(
                        "explorer-bookmark-bar",
                        div()
                            .id("explorer-bookmark-rows")
                            .flex()
                            .flex_col()
                            .flex_none()
                            .max_h(px(180.))
                            .overflow_y_scroll()
                            .children(rows),
                    )
                    .max_height(px(180.)),
                )
            })
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::folders_inside;

    #[test]
    fn kb_folders_inside_the_project_compare_with_either_separator() {
        let folders = ["/p/docs/kb", "/p", "/elsewhere/kb", "C:\\p\\notes\\"];
        assert_eq!(
            folders_inside("/p/", &folders),
            vec!["docs/kb".to_string(), String::new()]
        );
        assert_eq!(folders_inside("C:/p", &folders), vec!["notes".to_string()]);
    }
}
