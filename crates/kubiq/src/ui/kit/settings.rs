//! Furniture the settings pages share: a heading, a label/control row, a hinted one, a nav item.
//!
//! **This is the settings shell.** It holds the page shapes (`section_page`, `detail_page`,
//! `form_page`, `record_list`), the bars and footers, the status line and banner, the inline
//! confirms and the nav. The kitchen sink composes these first. The live settings overlay and
//! project settings call the same functions, so a row looked at on the sink is the row a screen
//! draws.

use std::cell::RefCell;
use std::collections::HashMap;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, ClickEvent, ElementId, Entity, Focusable as _, FontWeight, InteractiveElement,
    IntoElement, ParentElement, RenderOnce, Rgba, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px, relative,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, Sizable as _, Size};

pub use crate::state::settings::{Notice, Status};
use crate::theme;
use crate::theme::{Family, Role};
use crate::ui::kit::mono;

type DetailBack = std::rc::Rc<dyn Fn(&mut gpui::Window, &mut gpui::App)>;

/// A click handler a primitive keeps until it renders.
pub type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// One nav's scroll handle and the row it last scrolled to, by window and by the split's prefix.
type NavScrolls = HashMap<(gpui::WindowId, String), (ScrollHandle, Option<usize>)>;

thread_local! {
    /// Per window and per nav: keyed by window, so two windows on the same nav never share a
    /// scroll.
    static NAV_SCROLL: RefCell<NavScrolls> = RefCell::new(HashMap::new());
}

thread_local! {
    /// Per window: the Back of the drill-in page drawn last frame ([`detail_page`]), for Escape.
    /// Keyed by window, so Escape in one window never runs another window's Back.
    static DETAIL_BACK: RefCell<HashMap<gpui::WindowId, DetailBack>> = RefCell::new(HashMap::new());
    /// The window whose settings overlay is drawing now: set by [`clear_detail_back`], which
    /// every overlay calls before it draws, and read by [`detail_page`], which has no window.
    static DRAWING: std::cell::Cell<Option<gpui::WindowId>> = const { std::cell::Cell::new(None) };
}

/// Forget `window`'s registered Back; the settings overlay calls it before drawing a frame.
pub fn clear_detail_back(window: &Window) {
    let id = window.window_handle().window_id();
    DRAWING.with(|drawing| drawing.set(Some(id)));
    DETAIL_BACK.with(|slot| slot.borrow_mut().remove(&id));
}

/// The Back of the drill-in page on screen in `window`, if one is.
pub fn detail_back(window: &Window) -> Option<DetailBack> {
    let id = window.window_handle().window_id();
    DETAIL_BACK.with(|slot| slot.borrow().get(&id).cloned())
}

pub fn heading(title: &str, note: &str) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .pb_2()
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Title))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text())
                .child(SharedString::from(title.to_string())),
        )
        .child(
            div()
                .max_w(px(560.))
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text_muted())
                .child(SharedString::from(note.to_string())),
        )
        .into_any_element()
}

/// The label column's floor. A question whose control is wide — a field-style picker, or four
/// pills naming an indexing level — used to squeeze this column to one character a line rather
/// than give way; below this width the control wraps onto its own line instead.
const LABEL_MIN_WIDTH: f32 = 220.0;

pub fn setting_row(label: &str, note: &str, control: AnyElement) -> AnyElement {
    setting_row_status(label, note, control, None)
}

/// [`setting_row`] with the result of its last commit under it: a text setting that commits on
/// Enter or blur reports "Saved" (an `Ok` the caller stops passing after
/// [`crate::state::settings::OK_NOTICE_FOR`], see [`Notice::shown`]) or the error.
pub fn setting_row_status(
    label: &str,
    note: &str,
    control: AnyElement,
    status: Option<(Status, &str)>,
) -> AnyElement {
    let row = div()
        .w(relative(1.))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x_6()
        .gap_y_2()
        .child(
            div()
                .flex()
                .flex_1()
                .min_w(px(LABEL_MIN_WIDTH))
                .child(label_block(label, note)),
        )
        .child(control);
    div()
        .w(relative(1.))
        .py_3()
        .flex()
        .flex_col()
        .gap_1()
        .border_b_1()
        .border_color(theme::border())
        .child(row)
        .children(status.map(|(kind, text)| status_line(kind, text)))
        .into_any_element()
}

/// The search field pinned at the top of a settings nav, and the filter in a [`section_bar`] or a
/// [`record_list`]: a field over `input` with a search glyph.
pub fn settings_search(input: &Entity<InputState>, window: &Window, cx: &App) -> AnyElement {
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    crate::ui::kit::field(theme::accent(), focused)
        .h(px(30.))
        .flex_none()
        .gap_2()
        .child(
            Icon::new(IconName::Search)
                .with_size(Size::XSmall)
                .text_color(theme::text_faint()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(theme::font(Family::Chrome, Role::Body))
                .child(
                    Input::new(input)
                        .appearance(false)
                        .text_size(theme::font(Family::Chrome, Role::Body)),
                ),
        )
        .into_any_element()
}

/// What a settings dialog's frame shows: the header's mark, title, second line and close, and the
/// colour of its left edge. [`dialog`] draws it.
pub struct DialogSpec {
    /// The dialog's id prefix (`app-settings`, `project-settings`, `sink-project`). The frame
    /// takes `{id}-dialog` and its close `{id}-close`.
    pub id: SharedString,
    /// The left edge: the accent for the application, the project's colour for a project.
    pub edge: Rgba,
    /// A square at the header's left (the project's colour mark), if any.
    pub mark: Option<AnyElement>,
    pub title: SharedString,
    /// A line under the title (the project's path, elided), if any.
    pub subtitle: Option<AnyElement>,
    pub on_close: OnClick,
    /// The size the user dragged the dialog to (`UiSettings::settings_size`).
    pub size: Option<(f32, f32)>,
    /// The corner grip ([`resize_grip`]). `None` is a dialog that does not resize.
    pub grip: Option<AnyElement>,
}

/// The corner a settings dialog is resized by. A double click puts the design size back. The drag
/// is followed on the overlay's full-window layer, so a pointer that leaves the corner keeps it.
pub fn resize_grip(
    id: &str,
    on_down: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .id(ElementId::Name(format!("{id}-grip").into()))
        .absolute()
        .bottom(px(0.))
        .right(px(0.))
        .size(px(16.))
        .flex()
        .items_center()
        .justify_center()
        .cursor(gpui::CursorStyle::ResizeUpLeftDownRight)
        .child(
            gpui_component::Icon::new(IconName::ResizeCorner)
                .with_size(gpui_component::Size::XSmall)
                .text_color(theme::text_faint()),
        )
        .on_mouse_down(gpui::MouseButton::Left, on_down)
        .into_any_element()
}

/// The frame **both** settings dialogs draw: the header ([`theme::SETTINGS_HEADER_HEIGHT`] high,
/// the close an `icon_button` "Close (Esc)") over the body `split` builds — a [`settings_split`].
///
/// The size is [`DialogSpec::size`], or the design size, or the window less [`theme::SETTINGS_DIALOG_MARGIN`] when the
/// window is smaller (D12), so the body never scrolls sideways. `split` is called after the frame
/// has published the body's height ([`theme::set_detail_height`]), which is what every
/// [`detail_page`] and [`section_page`] in it is sized by.
pub fn dialog(
    spec: DialogSpec,
    window: &Window,
    split: impl FnOnce() -> AnyElement,
) -> gpui::Stateful<gpui::Div> {
    let viewport = window.viewport_size();
    let (width, height) = theme::settings_dialog_size(
        f32::from(viewport.width),
        f32::from(viewport.height),
        spec.size,
    );
    theme::set_detail_height(Some(theme::detail_height_in(height)));
    let id = spec.id;
    let on_close = spec.on_close;
    let title = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .child(
            crate::ui::kit::elided(
                ElementId::Name(format!("{id}-title").into()),
                spec.title,
                theme::text(),
                theme::font(Family::Chrome, Role::Title),
            )
            .font_weight(FontWeight::SEMIBOLD),
        )
        .children(spec.subtitle);
    let header = div()
        .h(px(theme::scaled(theme::SETTINGS_HEADER_HEIGHT)))
        .px_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .children(spec.mark)
        .child(title)
        .child(crate::ui::kit::icon_button(
            ElementId::Name(format!("{id}-close").into()),
            IconName::Close,
            "Close (Esc)",
            false,
            move |event, window, cx| on_close(event, window, cx),
        ));
    div()
        .id(ElementId::Name(format!("{id}-dialog").into()))
        .relative()
        .w(px(width))
        .h(px(height))
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(theme::surface_raised())
        .border_l(px(theme::accent_edge()))
        .border_color(spec.edge)
        .shadow_lg()
        .child(header)
        .child(split())
        .children(spec.grip)
}

/// One run of nav rows in a [`settings_split`], under an optional group label.
pub struct NavGroup {
    pub label: Option<SharedString>,
    pub items: Vec<AnyElement>,
    /// Which of `items` is the selected row, if this group holds it.
    pub selected: Option<usize>,
}

impl NavGroup {
    pub fn new(items: Vec<AnyElement>) -> Self {
        Self {
            label: None,
            items,
            selected: None,
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn selected(mut self, ix: Option<usize>) -> Self {
        self.selected = ix;
        self
    }
}

/// The nav-and-body split **both** settings containers draw: a scrolling nav beside a scrolling
/// page (`D180` — the container owns layout and scroll, a section owns content).
///
/// One component rather than two near-identical ones, which is what had let the two drift into
/// different widths and different padding. Both halves scroll, so neither a nav longer than the
/// panel nor a section longer than it can grow the dialog — the bug `T-244` is about.
///
/// `search` is pinned above the nav's scroller, so it never scrolls away. Each
/// [`NavGroup`] draws its label, if it has one, over its rows. When the selected row changes, or
/// the nav is drawn for the first time, the scroller brings that row into view. Below
/// [`theme::SETTINGS_NARROW_BELOW`] the nav narrows.
///
/// `prefix` is the container's own id prefix (`app-settings`, `project-settings`,
/// `sink-project`); the two scrollers take `{prefix}-nav` and `{prefix}-body`, because
/// `overflow_y_scroll` does nothing without an id.
pub fn settings_split(
    prefix: &str,
    search: Option<AnyElement>,
    groups: Vec<NavGroup>,
    body: AnyElement,
    window: &Window,
) -> AnyElement {
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut selected = None;
    for group in groups {
        if let Some(label) = group.label {
            rows.push(
                div()
                    .px_2()
                    .pt_2()
                    .pb_1()
                    .child(crate::ui::kit::section_label(&label))
                    .into_any_element(),
            );
        }
        if let Some(ix) = group.selected {
            selected = Some(rows.len() + ix);
        }
        rows.extend(group.items);
    }
    let scroll = NAV_SCROLL.with(|navs| {
        let mut navs = navs.borrow_mut();
        let (handle, last) = navs
            .entry((window.window_handle().window_id(), prefix.to_string()))
            .or_insert_with(|| (ScrollHandle::new(), None));
        if let Some(ix) = selected
            && *last != Some(ix)
        {
            handle.scroll_to_item(ix);
        }
        *last = selected;
        handle.clone()
    });
    let nav_width = theme::settings_nav_width_at(f32::from(window.viewport_size().width));

    div()
        .flex()
        .flex_1()
        .min_h(px(0.))
        .min_w(px(0.))
        .child(
            div()
                .w(px(nav_width))
                .flex()
                .flex_none()
                .flex_col()
                .bg(theme::pane_bg())
                .border_r_1()
                .border_color(theme::border())
                .children(search.map(|search| div().flex_none().px_2().pt_3().child(search)))
                .child(super::scroll_area_with(
                    &scroll,
                    div()
                        .id(ElementId::Name(format!("{prefix}-nav").into()))
                        .flex()
                        .flex_1()
                        .min_h(px(0.))
                        .flex_col()
                        .gap_1()
                        .px_2()
                        .py_3()
                        .overflow_y_scroll()
                        .children(rows),
                )),
        )
        .child(super::scroll_area(
            div()
                .id(ElementId::Name(format!("{prefix}-body").into()))
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .min_h(px(0.))
                .overflow_y_scroll()
                .px_5()
                .py_4()
                .child(body),
        ))
        .into_any_element()
}

/// A label with its explanation folded into a hint icon beside it, and a row built out of one.
///
/// [`label_block`] spends a whole line on the note, which is what turns a form of eight questions
/// into a form that scrolls. The words are worth having and worth reading **once**, so they move
/// onto the hover of a mark next to the label: the row stays one line high, and the explanation is
/// a pointer away rather than gone.
///
/// It takes an id because a tooltip needs a stateful element to hang off — the same bargain
/// [`crate::ui::kit::elided`] makes.
pub fn label_hint(id: impl Into<ElementId>, label: &str, hint: &str) -> AnyElement {
    let hint: SharedString = hint.to_string().into();
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text())
                .child(SharedString::from(label.to_string())),
        )
        .child(
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .child(
                    Icon::new(IconName::Info)
                        .with_size(Size::XSmall)
                        .text_color(theme::text_faint()),
                )
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(hint.clone()).build(window, cx)
                }),
        )
        .into_any_element()
}

/// One question on one line: the label and its hint on the left, the control on the right.
///
/// [`setting_row`]'s shape without the note under it, for a form dense enough that the note is a
/// hint — see [`label_hint`]. No rule between rows either: what groups these is the block they are
/// drawn in, and a hairline under every one of eight rows reads as eight sections.
pub fn hint_row(
    id: impl Into<ElementId>,
    label: &str,
    hint: &str,
    control: AnyElement,
) -> AnyElement {
    div()
        .w(relative(1.))
        .py_1()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .child(label_hint(id, label, hint))
        .child(control)
        .into_any_element()
}

pub fn label_block(label: &str, note: &str) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .flex_1()
        .min_w(px(0.))
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text())
                .child(SharedString::from(label.to_string())),
        )
        .children((!note.is_empty()).then(|| {
            div()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_muted())
                .child(SharedString::from(note.to_string()))
        }))
        .into_any_element()
}

/// One row of a settings nav. A disabled row says why in its tooltip ([`NavItem::disabled_reason`]).
#[derive(IntoElement)]
pub struct NavItem {
    id: ElementId,
    icon: Icon,
    label: SharedString,
    selected: bool,
    enabled: bool,
    reason: Option<SharedString>,
    on_click: OnClick,
}

/// A nav row shows no count: a record list keeps its count in its own header.
pub fn nav_item(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: &str,
    selected: bool,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> NavItem {
    NavItem {
        id: id.into(),
        icon: icon.into(),
        label: SharedString::from(label.to_string()),
        selected,
        enabled,
        reason: None,
        on_click: Box::new(on_click),
    }
}

impl NavItem {
    /// Why the row is disabled, shown as its tooltip while it is.
    pub fn disabled_reason(mut self, reason: &str) -> Self {
        self.reason = Some(SharedString::from(reason.to_string()));
        self
    }
}

impl RenderOnce for NavItem {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (enabled, selected) = (self.enabled, self.selected);
        let fg = if !enabled {
            theme::text_faint()
        } else if selected {
            theme::text()
        } else {
            theme::text_muted()
        };
        let icon_fg = if !enabled {
            theme::text_faint()
        } else if selected {
            theme::accent()
        } else {
            theme::text_muted()
        };

        let mut row = div()
            .id(self.id)
            .h(px(32.))
            .px_2()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(self.icon.with_size(Size::Small).text_color(icon_fg))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_size(theme::font(Family::Chrome, Role::Body))
                    .text_color(fg)
                    .child(self.label),
            );

        if selected && enabled {
            row = row
                .bg(theme::accent_soft())
                .border_l(px(theme::accent_edge()))
                .border_color(theme::accent());
        }

        if enabled {
            let on_click = self.on_click;
            row = row
                .cursor_pointer()
                .hover(|this| this.bg(theme::hover()))
                .on_click(move |event, window, cx| on_click(event, window, cx));
        } else if let Some(reason) = self.reason {
            row = row.tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(reason.clone()).build(window, cx)
            });
        }
        row
    }
}

pub fn column(children: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .w(relative(1.))
        .children(children)
        .into_any_element()
}

// ── List and detail pages ───────────────────────────────────────────
//
// The settings CRUD pattern (`_docs/features/workbench.md`, "Settings pages"): a **list page** is
// a [`list_header`] over [`list_row`]s whose verbs are icon-only `row_action`s; Add or a row's
// Edit **drills in** — the section draws a [`detail_page`] in place of the list (and of its tabs),
// with a breadcrumb back, the form in [`form_group`]s, and a pinned [`detail_footer`]. No editor
// is drawn inline in a list, and none is a modal over the settings overlay.

/// A list page's header: the title, how many rows it holds, the Add (an icon+label
/// `primary_button`) at the right, and one line of explanation under it.
pub fn list_header(
    title: &str,
    count: Option<usize>,
    note: &str,
    add: Option<AnyElement>,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .pt_2()
        .child(
            div()
                .h(px(30.))
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Title))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text())
                        .child(SharedString::from(title.to_string())),
                )
                .children(count.map(|n| mono(n.to_string(), theme::text_faint())))
                .child(div().flex_1())
                .children(add),
        )
        .when(!note.is_empty(), |this| {
            this.child(
                div()
                    .max_w(px(560.))
                    .text_size(theme::font(Family::Chrome, Role::Meta))
                    .text_color(theme::text_muted())
                    .child(SharedString::from(note.to_string())),
            )
        })
        .into_any_element()
}

/// One list row, always [`theme::SETTINGS_LIST_ROW`] high: the name and a one-line detail at the
/// left (each elided, whole on hover), status chips, then the row's icon-only verbs. Anything
/// that does not fit one line — a test's verdict, a feature line — goes *under* the row, not in it.
pub fn list_row(
    id: impl Into<ElementId>,
    title: &str,
    detail: &str,
    chips: Vec<AnyElement>,
    actions: Vec<AnyElement>,
) -> AnyElement {
    list_row_with(id, title, detail, chips, actions, None)
}

/// [`list_row`] with an optional line under it that wraps — a [`status_line`] for the row's last
/// result. The text column shrinks first, then the chips (clipped); the verbs never move.
pub fn list_row_with(
    id: impl Into<ElementId>,
    title: &str,
    detail: &str,
    chips: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    sub: Option<AnyElement>,
) -> AnyElement {
    list_row_marked(id, None, title, detail, chips, actions, sub)
}

/// [`list_row_with`] with a mark before the title: the glyph of what the row is, where one list
/// holds several kinds (a harness). `sub` lines up with the title.
pub fn list_row_marked(
    id: impl Into<ElementId>,
    mark: Option<Icon>,
    title: &str,
    detail: &str,
    chips: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    sub: Option<AnyElement>,
) -> AnyElement {
    let id: ElementId = id.into();
    let marked = mark.is_some();
    let line = div()
        .w(relative(1.))
        .h(px(theme::SETTINGS_LIST_ROW))
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .children(mark.map(|mark| div().flex_none().child(mark.with_size(Size::Medium))))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .child(crate::ui::kit::elided(
                    ElementId::Name(format!("{id}-title").into()),
                    SharedString::from(title.to_string()),
                    theme::text(),
                    theme::font(Family::Chrome, Role::Body),
                ))
                .when(!detail.is_empty(), |this| {
                    this.child(crate::ui::kit::elided(
                        ElementId::Name(format!("{id}-detail").into()),
                        SharedString::from(detail.to_string()),
                        theme::text_faint(),
                        theme::font(Family::Chrome, Role::Meta),
                    ))
                }),
        )
        .child(
            div()
                .flex()
                .min_w(px(0.))
                .overflow_hidden()
                .items_center()
                .gap_2()
                .children(chips),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .min_w(px(theme::SETTINGS_ROW_VERBS))
                .justify_end()
                .items_center()
                .children(actions),
        );
    div()
        .w(relative(1.))
        .flex()
        .flex_none()
        .flex_col()
        .border_b_1()
        .border_color(theme::border())
        .child(line)
        // The mark's width and the gap after it.
        .children(sub.map(|sub| {
            div()
                .pb_2()
                .when(marked, |this| this.pl(px(28.)))
                .child(sub)
        }))
        .into_any_element()
}

/// The header of a [`record_list`]: the title, the number of records (all of them, not the
/// filtered ones), the filter field and the Add.
///
/// A section with one list leaves `title` empty ([`ListHeader::untitled`]) and puts its title and
/// count on the [`section_bar`]. A title is a sub-heading, only for a section with two or more
/// groups (the project's own records and "From the application").
pub struct ListHeader {
    pub title: SharedString,
    pub count: usize,
    /// A [`settings_search`] over the list's filter text. Drawn only above
    /// [`RECORD_LIST_FILTER_ABOVE`] records.
    pub filter: Option<AnyElement>,
    pub add: Option<AnyElement>,
}

impl ListHeader {
    /// The header of a section's only list: no title, no count (both are on the section bar).
    pub fn untitled(count: usize, filter: Option<AnyElement>) -> Self {
        Self {
            title: SharedString::default(),
            count,
            filter,
            add: None,
        }
    }
}

/// How many records a list holds before it shows its filter.
pub const RECORD_LIST_FILTER_ABOVE: usize = 7;

/// A list of records: a header row (title, count, filter, Add), then the rows in a scroller of
/// their own no taller than the settings body, or `empty` when there are none. `rows` are the
/// rows that pass the filter; an empty `rows` with a non-zero count draws `empty` too.
pub fn record_list(
    id: &str,
    header: ListHeader,
    rows: Vec<AnyElement>,
    empty: AnyElement,
) -> AnyElement {
    let filter = header
        .filter
        .filter(|_| header.count > RECORD_LIST_FILTER_ABOVE)
        .map(|filter| div().w(px(200.)).min_w(px(0.)).child(filter));
    // An untitled list is the section's only list: its title and count are on the section bar,
    // so the header row draws only the filter and the Add, and nothing when it has neither.
    let titled = !header.title.is_empty();
    let bar = (titled || filter.is_some() || header.add.is_some()).then(|| {
        div()
            .h(px(34.))
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .when(titled, |this| {
                this.child(
                    div()
                        .flex_none()
                        .text_size(theme::font(Family::Chrome, Role::Body))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text())
                        .child(header.title),
                )
                .child(mono(header.count.to_string(), theme::text_faint()).flex_none())
            })
            .child(div().flex_1())
            .children(filter)
            .children(header.add)
    });
    let rows_max = px(theme::settings_detail_height() - theme::scaled(theme::SETTINGS_SECTION_BAR));
    let body = if rows.is_empty() {
        div().py_3().child(empty).into_any_element()
    } else {
        super::scroll_area(
            div()
                .id(ElementId::Name(format!("{id}-rows").into()))
                .flex()
                .flex_none()
                .flex_col()
                .max_h(rows_max)
                .overflow_y_scroll()
                .children(rows),
        )
        .into_any_element()
    };
    div()
        .w(relative(1.))
        .flex()
        .flex_col()
        .children(bar)
        .child(body)
        .into_any_element()
}

/// The pinned bar at the top of a settings section: the title, an optional count, an optional
/// `tab_strip`, an optional filter ([`settings_search`]) and the ONE primary action at the right.
/// Draw it with [`section_page`], whose body scrolls under it. On a narrow body the tabs and the
/// filter shrink before the title and the action.
pub fn section_bar(
    id: &str,
    title: &str,
    count: Option<usize>,
    tabs: Option<AnyElement>,
    filter: Option<AnyElement>,
    primary: Option<AnyElement>,
) -> AnyElement {
    div()
        .id(ElementId::Name(format!("{id}-bar").into()))
        .w(relative(1.))
        .h(px(theme::scaled(theme::SETTINGS_SECTION_BAR)))
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .border_b_1()
        .border_color(theme::border())
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Title))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text())
                        .child(SharedString::from(title.to_string())),
                )
                .children(count.map(|n| mono(n.to_string(), theme::text_faint()))),
        )
        .children(tabs.map(|tabs| {
            div()
                .flex()
                .min_w(px(0.))
                .overflow_hidden()
                .self_stretch()
                .items_end()
                .child(tabs)
        }))
        // At the right with a margin, not behind a spacer: a spacer takes a gap of its own, and that
        // room cut the last tab.
        .when(filter.is_some() || primary.is_some(), |this| {
            this.child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap_3()
                    .children(filter.map(|filter| div().w(px(200.)).min_w(px(80.)).child(filter)))
                    .children(primary.map(|primary| div().flex_none().child(primary))),
            )
        })
        .into_any_element()
}

/// A settings section with its [`section_bar`] pinned: the page takes the settings body's height
/// ([`theme::settings_detail_height`]) and its body scrolls on its own under the bar.
pub fn section_page(id: &str, bar: AnyElement, body: Vec<AnyElement>) -> AnyElement {
    div()
        .w(relative(1.))
        .h(px(theme::settings_detail_height()))
        .flex()
        .flex_col()
        .child(bar)
        .child(super::scroll_area(
            div()
                .id(ElementId::Name(format!("{id}-page").into()))
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .gap_3()
                .pt_3()
                .pr_2()
                .overflow_y_scroll()
                .children(body),
        ))
        .into_any_element()
}

/// The note under a section bar: one or two short sentences in the muted meta style.
pub fn section_note(text: &str) -> AnyElement {
    div()
        .w(relative(1.))
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::text_faint())
        .child(SharedString::from(text.to_string()))
        .into_any_element()
}

/// A host error in plain words, for a banner or a status line. The host reports raw text from
/// the keychain, a command or a store. This maps the known ones to a short sentence and leaves
/// any other text with a capital first letter and without backticks.
pub fn plain_error(raw: &str) -> String {
    let lower = raw.to_lowercase();
    let keychain = lower.contains("no default store")
        || lower.contains("secret-tool")
        || lower.contains("keychain")
        || lower.contains("secret service")
        || lower.contains("keyring");
    let known = if keychain && (lower.contains("save") || lower.contains("store")) {
        Some("Cannot save the password: no system keychain is available.")
    } else if keychain {
        Some("Cannot read the key: no system keychain is available.")
    } else if lower.contains("no credential filed") {
        Some("No credential stored.")
    } else if lower.contains("sign-in failed") || lower.contains("sign in failed") {
        Some("Sign-in failed. Try again.")
    } else {
        None
    };
    if let Some(text) = known {
        return text.to_string();
    }
    let clean = raw.replace('`', "");
    let clean = clean.trim();
    let mut chars = clean.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The colour of a [`Status`]: one token from the status group per kind.
pub fn status_colour(kind: Status) -> Rgba {
    match kind {
        Status::Pending => theme::text_muted(),
        Status::Ok => theme::success(),
        Status::Warning => theme::warning(),
        Status::Error => theme::danger(),
    }
}

fn status_icon(kind: Status) -> IconName {
    match kind {
        Status::Pending => IconName::LoaderCircle,
        Status::Ok => IconName::CircleCheck,
        Status::Warning => IconName::TriangleAlert,
        Status::Error => IconName::CircleX,
    }
}

/// A result under the row or field it is about: a glyph in the kind's colour and the text, which
/// wraps. "Saved", a test's verdict, a validation error, a sync state.
pub fn status_line(kind: Status, text: &str) -> AnyElement {
    let colour = status_colour(kind);
    div()
        .w(relative(1.))
        .flex()
        .items_start()
        .gap_1p5()
        .child(
            div().flex_none().pt(px(1.)).child(
                Icon::new(status_icon(kind))
                    .with_size(Size::XSmall)
                    .text_color(colour),
            ),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(if kind == Status::Pending {
                    theme::text_muted()
                } else {
                    theme::text()
                })
                .child(SharedString::from(text.to_string())),
        )
        .into_any_element()
}

/// A section's notice, under its [`section_bar`]: a coloured left edge, a soft fill, the text
/// (wrapping) and an optional Dismiss. The state is the section's own — a
/// `HashMap<section, Notice>`, never one shared slot.
pub fn banner(id: &str, kind: Status, text: &str, on_dismiss: Option<OnClick>) -> AnyElement {
    let (edge, fill) = match kind {
        Status::Pending => (theme::info(), theme::info_soft()),
        Status::Ok => (theme::success(), theme::success_soft()),
        Status::Warning => (theme::warning(), theme::warning_soft()),
        Status::Error => (theme::danger(), theme::danger_soft()),
    };
    div()
        .w(relative(1.))
        .px_3()
        .py_2()
        .flex()
        .items_center()
        .gap_2()
        .bg(fill)
        .border_l(px(theme::accent_edge()))
        .border_color(edge)
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(theme::text())
                .child(SharedString::from(text.to_string())),
        )
        .children(on_dismiss.map(|on_dismiss| {
            crate::ui::kit::ghost_button(
                ElementId::Name(format!("{id}-dismiss").into()),
                None,
                "Dismiss",
                move |event, window, cx| on_dismiss(event, window, cx),
            )
        }))
        .into_any_element()
}

/// What a project section draws while the project has no record yet (create mode): one sentence
/// and a button to the section that creates it.
pub fn requires_record(
    on_open_general: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap_2()
        .py_3()
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text_muted())
                .child("Create the project first."),
        )
        .child(crate::ui::kit::ghost_button(
            "requires-record-open-general",
            Some(IconName::ArrowRight),
            "Open General",
            on_open_general,
        ))
        .into_any_element()
}

/// One labelled group of a detail page's form: a section label over its rows, a rule under it.
pub fn form_group(label: &str, rows: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .pb_4()
        .border_b_1()
        .border_color(theme::border())
        .child(crate::ui::kit::section_label(label))
        .children(rows)
        .into_any_element()
}

/// A detail page's banner slot when more than one thing may want it: the unsaved-changes question
/// and the section's refusal, stacked in that order. `None` when none of them is up.
pub fn detail_banners(items: impl IntoIterator<Item = Option<AnyElement>>) -> Option<AnyElement> {
    let items: Vec<AnyElement> = items.into_iter().flatten().collect();
    (!items.is_empty()).then(|| {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(items)
            .into_any_element()
    })
}

/// A drill-in editor page, in place of the list it came from: a header with a back button and a
/// breadcrumb (`Remotes › my-host`, the last crumb in full text), an optional banner under it (the
/// unsaved-changes question, [`inline_confirm`]), a body that scrolls on its own, and the footer
/// pinned at the bottom. Sized to the settings body as the dialog measured it this frame
/// ([`theme::settings_detail_height`], set by each shell through [`theme::set_detail_height`]),
/// which is what keeps the footer in view in a window lower than the dialog.
pub fn detail_page(
    id: &str,
    crumbs: &[&str],
    on_back: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    banner: Option<AnyElement>,
    body: Vec<AnyElement>,
    footer: AnyElement,
) -> AnyElement {
    detail_page_at(id, crumbs, on_back, banner, body, footer, None)
}

/// [`detail_page`] whose body scrolls on `scroll`, for a page that brings a row into view.
pub fn detail_page_at(
    id: &str,
    crumbs: &[&str],
    on_back: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    banner: Option<AnyElement>,
    body: Vec<AnyElement>,
    footer: AnyElement,
    scroll: Option<&ScrollHandle>,
) -> AnyElement {
    // The same handler answers Escape (`AppState::escape`), whichever page this is.
    let on_back = std::rc::Rc::new(on_back);
    let for_escape = on_back.clone();
    if let Some(id) = DRAWING.with(std::cell::Cell::get) {
        DETAIL_BACK.with(|slot| {
            slot.borrow_mut().insert(
                id,
                std::rc::Rc::new(move |window, cx| for_escape(&ClickEvent::default(), window, cx)),
            );
        });
    }
    let on_back = move |event: &ClickEvent, window: &mut gpui::Window, cx: &mut gpui::App| {
        on_back(event, window, cx)
    };
    let last = crumbs.len().saturating_sub(1);
    let trail = crumbs.iter().enumerate().flat_map(|(ix, crumb)| {
        let text = div()
            .text_size(theme::font(Family::Chrome, Role::Body))
            .text_color(if ix == last {
                theme::text()
            } else {
                theme::text_muted()
            })
            .when(ix == last, |this| this.font_weight(FontWeight::SEMIBOLD))
            .child(SharedString::from(crumb.to_string()))
            .into_any_element();
        let sep = (ix < last).then(|| mono("\u{203a}", theme::text_faint()).into_any_element());
        std::iter::once(text).chain(sep)
    });
    div()
        .w(relative(1.))
        .h(px(theme::settings_detail_height()))
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(34.))
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .border_b_1()
                .border_color(theme::border())
                .child(crate::ui::kit::icon_button(
                    ElementId::Name(format!("{id}-back").into()),
                    IconName::ArrowLeft,
                    "Back",
                    false,
                    on_back,
                ))
                .children(trail),
        )
        .children(banner.map(|banner| div().flex_none().pt_2().child(banner)))
        .child(
            super::scroll_area(
                div()
                    .id(ElementId::Name(format!("{id}-body").into()))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .gap_4()
                    .py_3()
                    .pr_2()
                    .overflow_y_scroll()
                    .children(body),
            )
            .handle(scroll),
        )
        .child(
            div()
                .flex_none()
                .pt_2()
                .border_t_1()
                .border_color(theme::border())
                .child(footer),
        )
        .into_any_element()
}

/// A detail page's footer: the destructive control at the left (a [`delete_control`], or
/// nothing for a new record), Cancel and Save at the right. Save is drawn disabled, with `reason`
/// as its tooltip, while `ready` is false.
pub fn detail_footer(
    id: &str,
    ready: bool,
    reason: &str,
    delete: Option<AnyElement>,
    on_cancel: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_save: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    footer_row(id, "Save", ready, reason, delete, on_cancel, on_save)
}

/// The one footer row behind [`detail_footer`] and [`draft_footer`].
fn footer_row(
    id: &str,
    save: &str,
    ready: bool,
    reason: &str,
    delete: Option<AnyElement>,
    on_cancel: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_save: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .children(delete)
        .child(div().flex_1())
        // The reason Save is off, in words beside the buttons as well as in its tooltip.
        .children((!ready && !reason.is_empty()).then(|| {
            div()
                .flex_none()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_faint())
                .child(SharedString::from(reason.to_string()))
        }))
        .child(crate::ui::kit::ghost_button(
            ElementId::Name(format!("{id}-cancel").into()),
            Some(IconName::Close),
            "Cancel",
            on_cancel,
        ))
        .child(crate::ui::kit::primary_button_if(
            ElementId::Name(format!("{id}-save").into()),
            Some(IconName::Check),
            SharedString::from(save.to_string()),
            ready,
            SharedString::from(reason.to_string()),
            on_save,
        ))
        .into_any_element()
}

/// A section that is a draft form (D3b): an optional [`section_bar`] pinned at the top, the body
/// scrolling under it, and `footer` pinned at the bottom — a [`draft_footer`], or the
/// [`discard_confirm`] question while one is up. Sized like [`detail_page`], so the footer stays in
/// view in a window lower than the dialog.
pub fn form_page(
    id: &str,
    bar: Option<AnyElement>,
    body: Vec<AnyElement>,
    footer: AnyElement,
) -> AnyElement {
    div()
        .w(relative(1.))
        .h(px(theme::settings_detail_height()))
        .flex()
        .flex_col()
        .children(bar)
        .child(super::scroll_area(
            div()
                .id(ElementId::Name(format!("{id}-page").into()))
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .pr_2()
                .overflow_y_scroll()
                .children(body),
        ))
        .child(
            div()
                .flex_none()
                .pt_2()
                .border_t_1()
                .border_color(theme::border())
                .child(footer),
        )
        .into_any_element()
}

/// A draft form's footer: Cancel and the save button (`save` names it: "Save", "Create project")
/// at the right. The save button is drawn disabled, with `reason` as its tooltip, while `ready`
/// is false.
pub fn draft_footer(
    id: &str,
    save: &str,
    ready: bool,
    reason: &str,
    on_cancel: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_save: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    footer_row(id, save, ready, reason, None, on_cancel, on_save)
}

/// The leave guard's question, in a draft form's footer: "Discard unsaved changes?" with Discard
/// and Keep editing.
pub fn discard_confirm(
    id: &str,
    on_discard: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_keep: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    inline_confirm(
        &format!("{id}-discard"),
        "Discard unsaved changes?",
        "Discard",
        "Keep editing",
        false,
        on_discard,
        on_keep,
    )
}

/// The footer's Delete, confirmed in place: a danger-coloured Delete, which turns into
/// [`inline_confirm`]'s "Delete …? / Delete / Keep" while `confirming`.
pub fn delete_control(
    id: &str,
    what: &str,
    confirming: bool,
    on_ask: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_confirm: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_keep: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    if confirming {
        return inline_confirm(
            &format!("{id}-delete"),
            &format!("Delete {what}?"),
            "Delete",
            "Keep",
            true,
            on_confirm,
            on_keep,
        );
    }
    crate::ui::kit::ghost_button(
        ElementId::Name(format!("{id}-delete").into()),
        Some(IconName::Delete),
        "Delete",
        on_ask,
    )
    .text_color(theme::danger())
    .into_any_element()
}

/// A list row's delete question, in place of the row's verbs: "Delete <what>? / Delete / Keep".
pub fn row_delete_confirm(
    id: &str,
    what: &str,
    on_yes: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_no: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    inline_confirm(
        &format!("{id}-confirm"),
        &format!("Delete {what}?"),
        "Delete",
        "Keep",
        true,
        on_yes,
        on_no,
    )
}

/// A question answered where it was asked, not in a modal: a sentence and two buttons — the
/// action (danger-coloured when `danger`) and a way back. The unsaved-changes banner and the
/// footer's delete confirm are both one.
pub fn inline_confirm(
    id: &str,
    text: &str,
    yes: &str,
    no: &str,
    danger: bool,
    on_yes: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_no: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let edge = if danger {
        theme::danger()
    } else {
        theme::warning()
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .pl_2()
        .border_l(px(theme::accent_edge()))
        .border_color(edge)
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text())
                .child(SharedString::from(text.to_string())),
        )
        .child(
            crate::ui::kit::ghost_button(
                ElementId::Name(format!("{id}-yes").into()),
                None,
                SharedString::from(yes.to_string()),
                on_yes,
            )
            .text_color(edge),
        )
        .child(crate::ui::kit::ghost_button(
            ElementId::Name(format!("{id}-no").into()),
            None,
            SharedString::from(no.to_string()),
            on_no,
        ))
        .into_any_element()
}

// ── Secrets ─────────────────────────────────────────────────────────

/// What a [`secret_row`] is showing.
pub enum SecretState {
    /// The read state: "Set" or "Not set", and the source badge where the setting has one.
    Read {
        set: bool,
        source: Option<AnyElement>,
    },
    /// The Clear question, answered in place.
    Clearing,
    /// The edit state: the masked field (a [`crate::ui::kit::text_field`]) and whether Save may
    /// be pressed. Save is drawn disabled with a reason while the field is empty.
    Edit { field: AnyElement, ready: bool },
}

/// The verbs of a [`secret_row`]. `clear` is `None` for a secret that has nothing to clear.
pub struct SecretVerbs {
    pub on_edit: OnClick,
    pub on_save: OnClick,
    pub on_cancel: OnClick,
    pub clear: Option<SecretClear>,
}

/// The Clear verb and its question.
pub struct SecretClear {
    pub on_ask: OnClick,
    pub on_yes: OnClick,
    pub on_no: OnClick,
}

/// A secret edited on its own (settings-ux §6.12): never committed on blur and never shown. The
/// row reads "Set" or "Not set" with "Change…" (or "Set…") and, when set, "Clear" that confirms in
/// place. "Change…" swaps the row for a masked field with Cancel and Save. The caller keeps the
/// state, writes the secret on Save and passes the result as `status` ("Saved." or the error).
pub fn secret_row(
    id: &str,
    label: &str,
    note: &str,
    state: SecretState,
    status: Option<(Status, &str)>,
    verbs: SecretVerbs,
) -> AnyElement {
    let SecretVerbs {
        on_edit,
        on_save,
        on_cancel,
        clear,
    } = verbs;
    let control = match state {
        SecretState::Read { set, source } => {
            let mut row = div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .child(mono(
                    if set { "Set" } else { "Not set" },
                    if set {
                        theme::text_muted()
                    } else {
                        theme::text_faint()
                    },
                ))
                .children(source)
                .child(crate::ui::kit::ghost_button(
                    ElementId::Name(format!("{id}-change").into()),
                    None,
                    if set { "Change\u{2026}" } else { "Set\u{2026}" },
                    move |event, window, cx| on_edit(event, window, cx),
                ));
            if let (true, Some(clear)) = (set, clear) {
                let on_ask = clear.on_ask;
                row = row.child(crate::ui::kit::ghost_button(
                    ElementId::Name(format!("{id}-clear").into()),
                    None,
                    "Clear",
                    move |event, window, cx| on_ask(event, window, cx),
                ));
            }
            row.into_any_element()
        }
        SecretState::Clearing => match clear {
            Some(clear) => inline_confirm(
                &format!("{id}-clear"),
                "Clear this secret?",
                "Clear",
                "Keep",
                true,
                clear.on_yes,
                clear.on_no,
            ),
            None => div().into_any_element(),
        },
        SecretState::Edit { field, ready } => div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(field)
            .child(crate::ui::kit::ghost_button(
                ElementId::Name(format!("{id}-cancel").into()),
                None,
                "Cancel",
                move |event, window, cx| on_cancel(event, window, cx),
            ))
            .child(crate::ui::kit::primary_button_if(
                ElementId::Name(format!("{id}-save").into()),
                None,
                "Save",
                ready,
                "Type the new value first",
                move |event, window, cx| on_save(event, window, cx),
            ))
            .into_any_element(),
    };
    setting_row_status(label, note, control, status)
}
