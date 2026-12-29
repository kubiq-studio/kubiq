//! The primitives the component library does not give us.
//!
//! Everything here is view-agnostic: interactive helpers take a plain click handler, so a call site
//! passes `cx.listener(...)` and the kit never learns which view it is drawing for.

use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::{
    Animation, AnimationExt as _, AnyElement, App, ClickEvent, Div, ElementId, Focusable,
    FontWeight, InteractiveElement, IntoElement, ParentElement, PathBuilder, Pixels, Rgba,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, canvas, div, point,
    pulsating_between, px, relative,
};
use gpui_component::{Icon, IconName, Sizable as _, Size};

use crate::theme;
use crate::theme::{Family, Role};

/// A surface, in the shape everything in Kubiq is drawn in: square, filled, and identified by a
/// coloured left edge. Nothing here is rounded — the edge is what says what a thing is.
pub fn slab(edge: Rgba) -> Div {
    div()
        .flex()
        .flex_col()
        .bg(theme::surface())
        .border_l(px(theme::accent_edge()))
        .border_color(edge)
}

/// The container every text entry sits in: a surface with its edge on the boundary and nothing
/// rounded.
///
/// A field is identified on the left like every other surface; when it holds the keyboard the
/// bottom edge lights as well, so the active box is the one that is underlined. This is the same
/// treatment the sink gives its fields, lifted into the kit where every input shares it.
pub fn field(edge: Rgba, focused: bool) -> Div {
    let colour = if focused { theme::border_focus() } else { edge };
    let mut root = div()
        .flex()
        .items_center()
        .bg(theme::surface())
        .border_l(px(theme::accent_edge()))
        .border_color(colour);
    if focused {
        root = root.border_b(px(theme::accent_edge()));
    }
    root
}

/// A monospace run, at the size the chrome uses for paths, counts and code.
pub fn mono(text: impl Into<SharedString>, color: Rgba) -> Div {
    div()
        .font_family(theme::MONO_FONT)
        .text_size(theme::font(Family::Chrome, Role::Label))
        .text_color(color)
        .child(text.into())
}

/// The uppercase group heading used by the rail and the panel headers.
pub fn section_label(text: &str) -> impl IntoElement {
    div()
        .text_size(theme::font(Family::Chrome, Role::Micro))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::text_faint())
        .child(SharedString::from(text.to_uppercase()))
}

/// How often a running pulse redraws, per second. A pulse is a slow fade on a hint at the edge of
/// vision; drawing it at display rate repainted the whole window 60-120 times a second for nothing
/// the eye could use.
pub const PULSE_FPS: f32 = 15.0;

/// The repeating [`Animation`] every status pulse is built on: `repeat_synced` so the marks on a
/// screen share one clock, and `with_max_fps` so GPUI drives it from a timer at [`PULSE_FPS`]
/// instead of asking for a frame after every frame. Add the easing at the call site.
pub fn pulse_animation(duration: Duration) -> Animation {
    Animation::new(duration)
        .repeat_synced()
        .with_max_fps(PULSE_FPS)
}

/// The loading indicator: a small spinning dial, with an optional label beside it. **The one
/// component to show while the UI waits for data.** Give it a stable `id`. Colour comes from the
/// theme: the dial is the accent, the label is faint text.
pub fn loading(id: impl Into<ElementId>, label: Option<&str>) -> Div {
    let id = id.into();
    let dial = Icon::new(IconName::LoaderCircle)
        .with_size(Size::Small)
        .text_color(theme::accent())
        .with_animation(
            id,
            Animation::new(Duration::from_millis(900)).repeat(),
            |icon, delta| icon.transform(gpui::Transformation::rotate(gpui::percentage(delta))),
        );
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(dial)
        .when_some(label, |this, text| {
            this.child(
                div()
                    .text_size(theme::font(Family::Chrome, Role::Micro))
                    .text_color(theme::text_faint())
                    .child(SharedString::from(text.to_string())),
            )
        })
}

/// The loader of a whole section: [`loading`] with the inset a tree row has. Use it for a section
/// that waits for its list, so every section loads the same way.
pub fn section_loading(id: impl Into<ElementId>, label: &str) -> Div {
    div().px_3().py_2().child(loading(id, Some(label)))
}

/// What a root row (a connection, a bucket, a source) says about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RootStatus {
    /// Connecting, opening or loading its children.
    Loading,
    /// Connected and ready.
    Connected,
    /// Failed. The text is the reason.
    Error(SharedString),
    /// Locked until the user gives a password.
    Locked(SharedString),
    /// Nothing to say: not connected yet.
    Idle,
}

/// The decorator at the right end of a root row: a small spinner while loading, a green dot when
/// connected, a red triangle on error and a struck eye when locked. Each carries a tooltip. `Idle`
/// draws nothing.
pub fn root_status(id: impl Into<ElementId>, status: RootStatus) -> Option<AnyElement> {
    let id = id.into();
    let (mark, tip): (AnyElement, SharedString) = match status {
        RootStatus::Idle => return None,
        RootStatus::Loading => (
            Icon::new(IconName::LoaderCircle)
                .with_size(Size::XSmall)
                .text_color(theme::accent())
                .with_animation(
                    id.clone(),
                    Animation::new(Duration::from_millis(900)).repeat(),
                    |icon, delta| {
                        icon.transform(gpui::Transformation::rotate(gpui::percentage(delta)))
                    },
                )
                .into_any_element(),
            "Connecting\u{2026}".into(),
        ),
        RootStatus::Connected => (
            div()
                .size(px(7.))
                .rounded_full()
                .bg(theme::success())
                .into_any_element(),
            "Connected".into(),
        ),
        RootStatus::Error(message) => (
            Icon::new(IconName::TriangleAlert)
                .with_size(Size::XSmall)
                .text_color(theme::danger())
                .into_any_element(),
            message,
        ),
        RootStatus::Locked(message) => (
            Icon::new(IconName::EyeOff)
                .with_size(Size::XSmall)
                .text_color(theme::warning())
                .into_any_element(),
            message,
        ),
    };
    Some(
        div()
            .id(id)
            .size(px(16.))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .child(mark)
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
            })
            .into_any_element(),
    )
}

/// A 7px state dot with the soft ring that makes it readable against any surface.
///
/// A `Div` rather than `impl IntoElement`, because a caller that animates it — the lifecycle dot
/// pulsing while a turn wants the reader — needs an element to hang `with_animation` on.
pub fn status_dot(color: Rgba, ring: Rgba) -> Div {
    div()
        .size(px(13.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(ring)
        .child(div().size(px(7.)).rounded_full().bg(color))
}

/// The chip shared by the status strip, the git readout and the token readout. Its left edge
/// carries the colour of whatever it is reporting.
pub fn pill(edge: Rgba) -> Div {
    div()
        .h(px(26.))
        .px_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .bg(theme::surface())
        .border_l(px(theme::accent_edge()))
        .border_color(edge)
}

/// A [`pill`] that does something when it is clicked — what one item in a list the user put
/// there is drawn as, where taking it back out is not on offer.
///
/// **The colour is the caller's.** `fill` is the tag's ground, `edge` its left edge and `colour`
/// its text and glyph, so a tag can report something about itself — a warning, a state — without
/// this function knowing what it is reporting. Every one of them is a theme token; nothing here
/// computes a shade.
///
/// The label is elided rather than wrapped — a tag is one line high — and `tooltip` is what says
/// it in full, the same bargain [`elided_with`] makes.
///
/// `struck` draws the label struck through, on the sub-task list's own reasoning for a done row:
/// a colour and a line together are one signal read at a glance, not two competing ones.
///
/// [`removable_tag`] is this with a dismiss beside it, built from this one rather than written
/// twice: the two are the same object in two states of a list's life — before it is sent, and
/// after — and a second copy of the pill is how they drift apart.
#[allow(clippy::too_many_arguments)]
pub fn tag(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    tooltip: impl Into<SharedString>,
    fill: Rgba,
    edge: Rgba,
    colour: Rgba,
    struck: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let tip: SharedString = tooltip.into();

    pill(edge)
        .bg(fill)
        .h(px(22.))
        .px_2()
        .gap_1p5()
        .max_w(px(220.))
        .child(
            div()
                .id(id)
                .flex_shrink(1.0)
                .min_w(px(0.))
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(colour)
                .truncate()
                .when(struck, |this| this.line_through())
                .cursor_pointer()
                .child(label.into())
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                })
                .on_click(on_click),
        )
}

/// A [`tag`] that also goes away when its `×` is clicked — what a list of items the user put
/// there and can take back out is drawn as.
///
/// Two ids, because there are two things to click, and they are **siblings rather than nested**:
/// the label carries the tag's own click and the dismiss carries its own, so taking a tag off
/// never also does what clicking it does.
#[allow(clippy::too_many_arguments)]
pub fn removable_tag(
    id: impl Into<ElementId>,
    remove_id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    tooltip: impl Into<SharedString>,
    fill: Rgba,
    edge: Rgba,
    colour: Rgba,
    struck: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_remove: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    tag(id, label, tooltip, fill, edge, colour, struck, on_click).child(
        div()
            .id(remove_id)
            .size(px(16.))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|this| this.bg(theme::hover()))
            .child(
                Icon::new(IconName::Close)
                    .with_size(Size::XSmall)
                    .text_color(colour),
            )
            .on_click(on_remove),
    )
}

/// A single-letter git badge.
pub fn badge(text: &str, color: Rgba) -> impl IntoElement {
    mono(SharedString::from(text.to_string()), color)
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .font_weight(FontWeight::SEMIBOLD)
}

/// The one type tag of a settings row: what kind of record it is or where it came from
/// (`stdio`, `Installed`, `Inherited`, `read-only`, `pinned`). A [`badge`] in the muted text
/// colour, never coloured: colour on a row is for state, which is a [`state_chip`].
pub fn type_tag(text: &str) -> AnyElement {
    badge(text, theme::text_muted()).into_any_element()
}

/// A square icon button. `active` is what the titlebar's panel toggles use to show a panel is open.
///
/// **`tip` is required**: an icon alone never carries a control's meaning. The icon is anything
/// that converts into one, so a `gpui-component` variant and one of Kubiq's own
/// [`super::KubiqIcon`] rows both pass without the kit knowing which set it is drawing from.
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    tip: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let fg = match active {
        true => theme::accent(),
        false => theme::text_muted(),
    };
    icon_button_toned(id, icon, tip, fg, on_click)
        .when(active, |this| this.bg(theme::accent_soft()))
}

/// An [`icon_button`] whose icon says something by its colour, such as a delete in the danger
/// token. The tooltip still says it in words.
pub fn icon_button_toned(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    tip: impl Into<SharedString>,
    ink: Rgba,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let tip: SharedString = tip.into();
    div()
        .id(id)
        .size(px(30.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()))
        .child(Icon::new(icon).with_size(Size::Small).text_color(ink))
        .on_click(on_click)
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
}

/// An [`icon_button`] that can be switched off. With `enabled` false it takes no hover and no
/// click, is drawn in the disabled colour, and keeps the tooltip so the reader still learns what
/// it is. Pass the reason in `tip` when the reason is what the reader needs.
pub fn icon_button_if(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    tip: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    if enabled {
        return icon_button(id, icon, tip, false, on_click);
    }
    let tip: SharedString = tip.into();
    div()
        .id(id)
        .size(px(30.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .child(
            Icon::new(icon)
                .with_size(Size::Small)
                .text_color(theme::disabled_text()),
        )
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
}

/// A verb on one row of a settings list. Each has one icon and one tooltip, so the same action
/// looks and names itself the same way in every list. Canonical order on a row: `Test`/`StopTest`,
/// `Terminal`, `Edit`, `Rename`, `Clone`, `Delete`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowAction {
    Test,
    StopTest,
    Terminal,
    Edit,
    Rename,
    Clone,
    Delete,
    /// Dial a saved connection.
    Connect,
    /// Drop a live connection; the record stays.
    Disconnect,
    /// Bring a hidden window (a remote desktop) forward.
    Show,
    /// Put that window away without ending it.
    Hide,
    /// Start what the row runs (a drone).
    Start,
    /// Stop what the row runs.
    Stop,
    /// Ask again for what the row shows.
    Refresh,
    /// A reachability check that changes nothing.
    Check,
    /// Clear a filed secret.
    Forget,
    /// Copy what the row shows (a connect string).
    Copy,
    /// Open what the row names (a published URL).
    Open,
    /// Sign in to what the row names (an MCP server that asks for it, a harness).
    SignIn,
    /// End the row's sign-in. The row stays.
    SignOut,
}

impl RowAction {
    /// The glyph. Fixed per action: a call site that wants another picture wants another action.
    pub fn icon(self) -> Icon {
        match self {
            RowAction::Test => IconName::Play.into(),
            RowAction::StopTest => super::KubiqIcon::ActionStop.into(),
            RowAction::Terminal => IconName::SquareTerminal.into(),
            RowAction::Edit => super::KubiqIcon::ActionEdit.into(),
            RowAction::Rename => super::KubiqIcon::ActionRename.into(),
            RowAction::Clone => super::KubiqIcon::ActionClone.into(),
            RowAction::Delete => super::KubiqIcon::ActionDelete.into(),
            RowAction::Connect => super::KubiqIcon::HostRemote.into(),
            RowAction::Disconnect => IconName::CircleX.into(),
            RowAction::Show => IconName::Eye.into(),
            RowAction::Hide => IconName::EyeOff.into(),
            RowAction::Start => IconName::Bot.into(),
            RowAction::Stop => super::KubiqIcon::ActionStop.into(),
            RowAction::Refresh => IconName::RotateCw.into(),
            RowAction::Check => IconName::CircleCheck.into(),
            RowAction::Forget => IconName::Ban.into(),
            RowAction::Copy => IconName::Copy.into(),
            RowAction::Open => IconName::ExternalLink.into(),
            RowAction::SignIn => IconName::CircleUser.into(),
            RowAction::SignOut => super::KubiqIcon::ActionSignOut.into(),
        }
    }

    /// The default tooltip. [`RowActionButton::tip`] overrides it where the row says it otherwise
    /// ("Remove", "Forget", "Disconnect").
    pub fn label(self) -> &'static str {
        match self {
            RowAction::Test => "Test",
            RowAction::StopTest => "Stop test",
            RowAction::Terminal => "Open terminal",
            RowAction::Edit => "Edit",
            RowAction::Rename => "Rename",
            RowAction::Clone => "Clone",
            RowAction::Delete => "Delete",
            RowAction::Connect => "Connect",
            RowAction::Disconnect => "Disconnect",
            RowAction::Show => "Show",
            RowAction::Hide => "Hide",
            RowAction::Start => "Start",
            RowAction::Stop => "Stop",
            RowAction::Refresh => "Refresh",
            RowAction::Check => "Check",
            RowAction::Forget => "Forget secret",
            RowAction::Copy => "Copy",
            RowAction::Open => "Open",
            RowAction::SignIn => "Sign in",
            RowAction::SignOut => "Sign out",
        }
    }
}

/// A compact icon-only button for one [`RowAction`] — square, sized for a one-line row, always
/// tooltipped. `Delete` turns its glyph to the danger colour on hover.
#[derive(IntoElement)]
pub struct RowActionButton {
    id: ElementId,
    action: RowAction,
    tip: Option<SharedString>,
    enabled: bool,
    on_click: crate::ui::kit::settings::OnClick,
}

/// A row's verb as an icon button: [`RowAction`] fixes the icon and the tooltip; `.tip(..)`
/// renames the tooltip, `.enabled(false)` draws it faint with no hover and no click.
pub fn row_action(
    id: impl Into<ElementId>,
    action: RowAction,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> RowActionButton {
    RowActionButton {
        id: id.into(),
        action,
        tip: None,
        enabled: true,
        on_click: Box::new(on_click),
    }
}

impl RowActionButton {
    /// Replace the default tooltip, for a row whose verb is worded otherwise ("Forget").
    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = Some(tip.into());
        self
    }

    /// With `false` the button is drawn faint and ignores the pointer, keeping its tooltip.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

impl gpui::RenderOnce for RowActionButton {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let tip = self.tip.unwrap_or_else(|| self.action.label().into());
        let danger = self.action == RowAction::Delete;
        let root = div()
            .id(self.id)
            .size(px(24.))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .child(self.action.icon().with_size(Size::Small));
        let root = if self.enabled {
            let on_click = self.on_click;
            root.text_color(theme::text_muted())
                .cursor_pointer()
                .hover(move |this| {
                    this.bg(theme::hover()).text_color(if danger {
                        theme::danger()
                    } else {
                        theme::text()
                    })
                })
                .on_click(move |event, window, cx| on_click(event, window, cx))
        } else {
            root.text_color(theme::text_faint())
        };
        root.tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
    }
}

/// A settings row's one quick verb, as a labelled text button: `Test`, `Clone`, `Sign in`,
/// `Forget`, `Disconnect`. A row has at most one. Edit (and Delete, on a record with no drill-in)
/// stay icon-only [`row_action`]s after it. With `enabled` false it is drawn disabled and its
/// tooltip is `reason`.
pub fn row_verb(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    reason: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    ghost_button_if(id, None, label, enabled, reason, on_click)
        .h(px(24.))
        .into_any_element()
}

/// How a [`text_button`] is drawn: what its press is worth on the screen it is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonStyle {
    /// Filled. The one obvious action of a screen.
    Primary,
    /// Bordered. An action beside the obvious one.
    Secondary,
    /// No fill and no border, for a header or a row.
    Ghost,
    /// Bordered in the danger colour. An action that takes something away.
    Danger,
}

/// A button with words on it. [`primary_button`], [`secondary_button`] and [`ghost_button`] are
/// this with a fixed style and one of the library's icons. This one takes any icon.
pub fn text_button(
    id: impl Into<ElementId>,
    style: ButtonStyle,
    icon: Option<Icon>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let root = div()
        .id(id)
        .h(px(26.))
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .text_size(theme::font(Family::Chrome, Role::Body))
        .cursor_pointer();
    let root = match style {
        ButtonStyle::Primary => root
            .px_2p5()
            .bg(theme::accent())
            .text_color(theme::on_accent())
            .hover(|this| this.bg(theme::accent_muted())),
        ButtonStyle::Secondary => root
            .px_2p5()
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface())
            .text_color(theme::text())
            .hover(|this| this.bg(theme::hover())),
        ButtonStyle::Ghost => root
            .px_2()
            .text_color(theme::text_muted())
            .hover(|this| this.bg(theme::hover()).text_color(theme::text())),
        ButtonStyle::Danger => root
            .px_2p5()
            .border_1()
            .border_color(theme::danger())
            .bg(theme::surface())
            .text_color(theme::danger())
            .hover(|this| this.bg(theme::danger_soft())),
    };
    root.children(icon.map(|icon| icon.with_size(Size::XSmall)))
        .child(label.into())
        .on_click(on_click)
}

/// A [`text_button`] that can be switched off. With `enabled` false it takes no listener and no
/// hover, is drawn in the disabled tokens, and its tooltip is `reason`. An empty reason has none.
pub fn text_button_if(
    id: impl Into<ElementId>,
    style: ButtonStyle,
    icon: Option<Icon>,
    label: impl Into<SharedString>,
    enabled: bool,
    reason: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    if enabled {
        return text_button(id, style, icon, label, on_click);
    }
    let reason: SharedString = reason.into();
    div()
        .id(id)
        .h(px(26.))
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .text_size(theme::font(Family::Chrome, Role::Body))
        .text_color(theme::disabled_text())
        .map(|root| match style {
            ButtonStyle::Primary => root.px_2p5().bg(theme::disabled_fill()),
            ButtonStyle::Secondary | ButtonStyle::Danger => root
                .px_2p5()
                .border_1()
                .border_color(theme::border())
                .bg(theme::disabled_fill()),
            ButtonStyle::Ghost => root.px_2(),
        })
        .children(icon.map(|icon| icon.with_size(Size::XSmall)))
        .child(label.into())
        .when(!reason.is_empty(), |root| {
            root.tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(reason.clone()).build(window, cx)
            })
        })
}

/// A text button with no fill, used for `+ New chat` and the panel header actions.
pub fn ghost_button(
    id: impl Into<ElementId>,
    icon: Option<IconName>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    text_button(id, ButtonStyle::Ghost, icon.map(Icon::new), label, on_click)
}

/// A [`ghost_button`] that can be switched off. With `enabled` false it takes no listener and no
/// hover, is drawn in the disabled tokens, and its tooltip is `reason`.
pub fn ghost_button_if(
    id: impl Into<ElementId>,
    icon: Option<IconName>,
    label: impl Into<SharedString>,
    enabled: bool,
    reason: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let icon = icon.map(Icon::new);
    text_button_if(
        id,
        ButtonStyle::Ghost,
        icon,
        label,
        enabled,
        reason,
        on_click,
    )
}

/// The context-window donut in the chat's status strip.
///
/// Drawn rather than approximated with a border, because the arc is the whole point of it.
pub fn progress_ring(pct: u8, diameter: f32) -> impl IntoElement {
    progress_ring_in(pct, diameter, theme::accent())
}

/// The same donut in a colour of the caller's choosing, for the rings that sit beside the context
/// one: two accent rings in a row read as one fact drawn twice, which is exactly what they are not.
pub fn progress_ring_in(pct: u8, diameter: f32, fill: Rgba) -> impl IntoElement {
    progress_rings(vec![Band::new(pct, fill)], diameter)
}

/// Two concentric donuts in one glyph, outermost band first — for the one place a single mark has
/// to carry two readings of the same kind, the account's rolling windows.
///
/// The bands are thinner than the single ring's, so the pair fits the diameter a row gives it
/// without either band reading as a blob. Which window is which is not inferable from the drawing,
/// so the caller's tooltip says it.
pub fn progress_ring_pair(outer: (u8, Rgba), inner: (u8, Rgba), diameter: f32) -> impl IntoElement {
    progress_rings(
        vec![Band::new(outer.0, outer.1), Band::new(inner.0, inner.1)],
        diameter,
    )
}

/// One band of a ring: how full, in what colour, and optionally a radial tick across the stroke at
/// a fraction (0 to 1) of the way round — the quota ring's pace marker.
#[derive(Clone, Copy)]
pub struct Band {
    pub pct: u8,
    pub fill: Rgba,
    pub tick: Option<(f32, Rgba)>,
}

impl Band {
    pub fn new(pct: u8, fill: Rgba) -> Self {
        Self {
            pct,
            fill,
            tick: None,
        }
    }
}

/// The donut painter every form shares: one arc per band, outermost first, each over its own
/// track, and its tick, if it has one, on top.
pub fn progress_rings(bands: Vec<Band>, diameter: f32) -> impl IntoElement {
    let track = theme::text_faint();

    div().size(px(diameter)).flex_none().child(canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            // One band takes the ring's full weight; a pair splits it, with a hair between them so
            // the two arcs stay two arcs at twelve pixels.
            let stroke = match bands.len() {
                0 | 1 => (diameter * 0.22).max(2.0),
                _ => (diameter * 0.15).max(1.5),
            };
            let gap = (stroke * 0.5).max(1.0);
            let centre = bounds.origin + point(px(diameter / 2.0), px(diameter / 2.0));

            let arc = |window: &mut Window, radius: f32, from: f32, to: f32, colour: Rgba| {
                if (to - from).abs() < f32::EPSILON || radius <= 0.0 {
                    return;
                }
                let mut path = PathBuilder::stroke(px(stroke));
                let steps = 48;
                for step in 0..=steps {
                    let t = from + (to - from) * (step as f32 / steps as f32);
                    // Start at twelve o'clock and sweep clockwise, as a progress ring reads.
                    let angle = t * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                    let p = centre + point(px(angle.cos() * radius), px(angle.sin() * radius));
                    if step == 0 {
                        path.move_to(p);
                    } else {
                        path.line_to(p);
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, colour);
                }
            };

            for (index, band) in bands.iter().enumerate() {
                let radius = (diameter - stroke) / 2.0 - index as f32 * (stroke + gap);
                arc(window, radius, 0.0, 1.0, track);
                arc(
                    window,
                    radius,
                    0.0,
                    (band.pct as f32 / 100.0).clamp(0.0, 1.0),
                    band.fill,
                );
                if let Some((at, colour)) = band.tick {
                    let angle =
                        at.clamp(0.0, 1.0) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                    let (cos, sin) = (angle.cos(), angle.sin());
                    let reach = stroke / 2.0 + 0.5;
                    let mut path = PathBuilder::stroke(px(1.5));
                    path.move_to(
                        centre + point(px(cos * (radius - reach)), px(sin * (radius - reach))),
                    );
                    path.line_to(
                        centre + point(px(cos * (radius + reach)), px(sin * (radius + reach))),
                    );
                    if let Ok(path) = path.build() {
                        window.paint_path(path, colour);
                    }
                }
            }
        },
    ))
}

/// A sparkline: `values` oldest first, as one line scaled between their own lowest and highest,
/// `width` × `height` at `ui_scale = 1.0`. Fewer than two values draw nothing. The caller says
/// what the line is (a stat tile's caption), so the line carries no axis and no label.
pub fn spark(values: Vec<f64>, colour: Rgba, width: f32, height: f32) -> impl IntoElement {
    div()
        .w(px(theme::scaled(width)))
        .h(px(theme::scaled(height)))
        .flex_none()
        .child(spark_fill(values, colour, false))
}

/// The line of a [`spark`], as wide and as high as the box it is in. With `wash` the area under it
/// has a faint fill, for a line that has a tile to itself.
pub fn spark_fill(values: Vec<f64>, colour: Rgba, wash: bool) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            if values.len() < 2 || w <= 0.0 || h <= 0.0 {
                return;
            }
            let lo = values.iter().copied().fold(f64::INFINITY, f64::min);
            let hi = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let span = if hi > lo { hi - lo } else { 1.0 };
            let stroke = 1.5_f32;
            let last = (values.len() - 1) as f32;
            let at = |i: usize, v: f64| {
                let x = w * i as f32 / last;
                let y = stroke + (h - 2.0 * stroke) * (1.0 - ((v - lo) / span) as f32);
                bounds.origin + point(px(x), px(y))
            };
            if wash {
                let mut area = PathBuilder::fill();
                area.move_to(bounds.origin + point(px(0.), px(h)));
                for (i, v) in values.iter().enumerate() {
                    area.line_to(at(i, *v));
                }
                area.line_to(bounds.origin + point(px(w), px(h)));
                area.close();
                if let Ok(area) = area.build() {
                    window.paint_path(area, theme::fade(colour, 0.12));
                }
            }
            let mut path = PathBuilder::stroke(px(stroke));
            for (i, v) in values.iter().enumerate() {
                match i {
                    0 => path.move_to(at(i, *v)),
                    _ => path.line_to(at(i, *v)),
                }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, colour);
            }
        },
    )
    .size_full()
}

/// The status mark that carries two readings at once: a hexagon whose **border** is one colour
/// and whose **inner fill** is another.
///
/// **The outer hexagon has no fill of its own.** It is a stroke and nothing else, so whatever the
/// mark sits on shows through and the mark stays a mark rather than becoming a second background
/// for the block it is on. That is what lets the two colours be read as two facts: the border is
/// the execution's lifecycle, the fill is what it is doing or what came of it, and one changing
/// does not destroy the other's reading.
///
/// `fill` is `None` where the inner half has nothing to say — an activity nothing reports draws as
/// an empty outline, not as a guessed colour.
///
/// `pulse` asks the core — the fill alone, never the outline — for the same slow, shallow fade
/// [`crate::ui::conversation::lifecycle_dot`] gives a tab's dot: a hint that this one is still
/// going, at the edge of vision rather than an alarm. It is drawn as a second layered element for
/// exactly that reason — animating the whole mark would fade the outline's lifecycle reading along
/// with it, and that one never moves. `id` is the animation's own identity, so two marks on the
/// same screen never share a clock.
///
/// A hexagon rather than a circle or the window's own square: a status is the one mark on a card
/// that is *not* a surface, and giving it the only non-rectilinear silhouette in the window is
/// what makes it findable at a glance without a radius (this window draws no radii,
/// `crates/kubiq/src/theme.rs`).
pub fn hex_mark(
    id: impl Into<ElementId>,
    border: Rgba,
    fill: Option<Rgba>,
    side: f32,
    pulse: bool,
) -> AnyElement {
    // A flat-top hexagon: it sits better beside a line of text than a pointy-top one, whose spare
    // height would push the row it is in taller than the text beside it.
    let stroke = (side * 0.1).max(1.0);
    let corners_of = move |bounds: gpui::Bounds<Pixels>, radius: f32| {
        let centre = bounds.origin + point(px(side / 2.0), px(side / 2.0));
        (0..6)
            .map(|i| {
                let angle = i as f32 * std::f32::consts::TAU / 6.0;
                centre + point(px(angle.cos() * radius), px(angle.sin() * radius))
            })
            .collect::<Vec<_>>()
    };

    // The outline never animates — the lifecycle it carries is a static outer ring.
    let outline = div().size(px(side)).flex_none().child(canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let outer = corners_of(bounds, side / 2.0 - stroke / 2.0);
            let mut path = PathBuilder::stroke(px(stroke));
            path.move_to(outer[0]);
            for p in outer.iter().skip(1) {
                path.line_to(*p);
            }
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, border);
            }
        },
    ));

    let Some(fill) = fill else {
        return outline.into_any_element();
    };

    // The core: the same hexagon at just over half the size, so the ring of ground between the two
    // is wide enough to read as a gap at eighteen pixels — layered over the outline rather than
    // painted in the same pass, so it can carry its own opacity animation.
    let core = div().absolute().inset_0().child(canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let points = corners_of(bounds, side * 0.28);
            let mut inner = PathBuilder::fill();
            inner.move_to(points[0]);
            for p in points.iter().skip(1) {
                inner.line_to(*p);
            }
            inner.close();
            if let Ok(inner) = inner.build() {
                window.paint_path(inner, fill);
            }
        },
    ));

    let core = if pulse {
        core.with_animation(
            id,
            pulse_animation(Duration::from_millis(2_400)).with_easing(pulsating_between(0.35, 1.0)),
            |this, delta| this.opacity(delta),
        )
        .into_any_element()
    } else {
        core.into_any_element()
    };

    div()
        .size(px(side))
        .flex_none()
        .child(outline)
        .child(core)
        .into_any_element()
}

/// A slab that can be picked: it takes clicks, lights on hover, and says when it is the selected
/// one by borrowing the accent for its edge and a soft fill behind it.
///
/// The edge colour is the thing's own — a status, a project — and selection overrides it, because
/// "which one am I looking at" has to beat "what is this one doing" at a glance.
pub fn card(id: impl Into<ElementId>, edge: Rgba, selected: bool) -> Stateful<Div> {
    let mut root = slab(if selected { theme::accent() } else { edge })
        .id(id)
        .cursor_pointer();

    if selected {
        root = root.bg(theme::accent_soft());
    }

    root.hover(|this| this.bg(theme::hover()))
}

/// A state chip: a dot in the state's colour, then the word for it.
///
/// Colour and wording together, never colour alone — the same rule the explorer's git badges
/// follow, for the same reason.
///
/// `scale` is for the one caller that draws on a surface with a zoom: the graph, where a chip that
/// kept its size while its card shrank would stop fitting on it. Everywhere else passes `1.0`.
pub fn state_chip(label: impl Into<SharedString>, colour: Rgba, scale: f32) -> impl IntoElement {
    pill(colour)
        .h(px(22. * scale))
        .px(px(6. * scale))
        .gap(px(5. * scale))
        .child(
            div()
                .size(px(7. * scale))
                .flex_none()
                .rounded_full()
                .bg(colour),
        )
        .child(
            mono(label, theme::text()).text_size(theme::font(Family::Chrome, Role::Meta) * scale),
        )
}

/// A flat meter: how far along something is, as a bar rather than a number.
///
/// It sits beside the count rather than replacing it — a bar answers "nearly there?" at a glance
/// and a fraction answers "how many?", and a card is read at both distances.
pub fn meter(fraction: f32, colour: Rgba) -> impl IntoElement {
    let fraction = fraction.clamp(0.0, 1.0);
    div()
        .h(px(3.))
        .w_full()
        .flex()
        .flex_none()
        .bg(theme::fade(theme::text_faint(), 0.35))
        .child(div().h_full().w(relative(fraction)).bg(colour))
}

/// A chip that is also a choice: one of a row of values, exactly one of them lit.
///
/// The switch-shaped `toggle_pill` above it is for independent facets. This one is for a set the
/// user picks from, which is why the off state keeps its outline instead of draining to nothing.
pub fn choice_pill(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let (text, edge) = if active {
        (theme::text(), theme::accent())
    } else {
        (theme::text_muted(), theme::border())
    };

    let mut root = pill(edge).h(px(24.)).px_2p5().id(id).cursor_pointer();
    if active {
        root = root.bg(theme::accent_soft());
    }

    root.hover(|this| this.bg(theme::hover()))
        .child(mono(label, text))
        .on_click(on_click)
}

/// A wrapping row of pills or tags. **The one row every choice and every tag list sits in**: it
/// wraps onto a second line at a narrow width and owns the gap, so a call site never spaces pills.
pub fn pill_row(children: impl IntoIterator<Item = AnyElement>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .children(children)
}

/// A group of named options with one selected: what a closed set of two to five values is drawn as.
/// `options` are `(label, tooltip)`; `selected` is an index into them.
///
/// With `enabled` false every option is inert, drawn in the disabled tokens, and its tooltip is
/// the reason the group is off, so the reader learns why. `id` must be unique on the screen.
pub fn choice_group(
    id: impl Into<ElementId>,
    options: &[(&str, Option<&str>)],
    selected: usize,
    enabled: bool,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Div {
    let id: ElementId = id.into();
    let on_pick = std::rc::Rc::new(on_pick);
    pill_row(options.iter().enumerate().map(|(ix, (label, tip))| {
        let pill_id = ElementId::Name(format!("{id}-{ix}").into());
        let tip: Option<SharedString> = tip.map(|tip| tip.to_string().into());
        let button = if enabled {
            let on_pick = on_pick.clone();
            choice_pill(
                pill_id,
                label.to_string(),
                ix == selected,
                move |_, window, cx| on_pick(ix, window, cx),
            )
        } else {
            pill(theme::border())
                .h(px(24.))
                .px_2p5()
                .id(pill_id)
                .bg(theme::disabled_fill())
                .child(mono(label.to_string(), theme::disabled_text()))
        };
        match tip {
            Some(tip) => button
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                })
                .into_any_element(),
            None => button.into_any_element(),
        }
    }))
}

/// How wide a [`text_field`] is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Width {
    /// The whole row, up to [`TEXT_FIELD_MAX`].
    Fill,
    /// A fixed width, for a short value (a port, a count).
    Fixed(Pixels),
    /// The room left in a row, shrinking to nothing. For a field beside other controls.
    Grow,
}

/// The widest a filling [`text_field`] grows. A path or a name does not need a 900-pixel box.
pub const TEXT_FIELD_MAX: f32 = 420.0;

/// One text entry in the kit's frame: [`field`], with its focus read from the input's own state so
/// the active box is underlined without the caller threading a flag.
pub fn text_field(
    id: impl Into<ElementId>,
    input: &gpui::Entity<gpui_component::input::InputState>,
    width: Width,
    window: &Window,
    cx: &App,
) -> Stateful<Div> {
    text_field_with(id, input, width, window, cx, |input| input)
}

/// [`text_field`] with a say in how the input is built: `.readonly(true)` for a path the user may
/// copy but not change, `.mask_toggle()` for a secret.
pub fn text_field_with(
    id: impl Into<ElementId>,
    input: &gpui::Entity<gpui_component::input::InputState>,
    width: Width,
    window: &Window,
    cx: &App,
    build: impl FnOnce(gpui_component::input::Input) -> gpui_component::input::Input,
) -> Stateful<Div> {
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    let frame = field(theme::border(), focused)
        .id(id)
        .h(px(30.))
        .px_2()
        // The value is set in the body size, the size of the row's label. The input's own
        // default is the library's small text, which the style here overrides.
        .child(build(
            gpui_component::input::Input::new(input)
                .appearance(false)
                .text_size(theme::font(Family::Chrome, Role::Body)),
        ));
    match width {
        Width::Fill => frame.w_full().max_w(px(TEXT_FIELD_MAX)),
        Width::Fixed(width) => frame.w(width).flex_none(),
        Width::Grow => frame.flex_1().min_w(px(0.)),
    }
}

/// A multi-line box in the kit's frame, with its focus read from the textarea's own state.
pub fn text_area(
    id: impl Into<ElementId>,
    input: &gpui::Entity<gpui_component::input::TextareaState>,
    window: &Window,
    cx: &App,
) -> Stateful<Div> {
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    field(theme::border(), focused).id(id).p_2().w_full().child(
        gpui_component::input::Textarea::new(input)
            .appearance(false)
            .bordered(false)
            .w_full()
            .text_size(theme::font(Family::Chrome, Role::Body)),
    )
}

/// The one filled button in the window: what a screen's single obvious action is drawn as.
pub fn primary_button(
    id: impl Into<ElementId>,
    icon: Option<IconName>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    text_button(
        id,
        ButtonStyle::Primary,
        icon.map(Icon::new),
        label,
        on_click,
    )
}

/// The bordered button beside a [`primary_button`]: an action that is offered, but is not the
/// screen's obvious one. Same height and padding as the primary, so the two sit on one line.
pub fn secondary_button(
    id: impl Into<ElementId>,
    icon: Option<IconName>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    text_button(
        id,
        ButtonStyle::Secondary,
        icon.map(Icon::new),
        label,
        on_click,
    )
}

/// A key badge for a binding such as `cmd-shift-n`: the component library's keycap, or the
/// binding's own text in mono when it does not parse.
pub fn keycap(binding: &'static str) -> AnyElement {
    match gpui::Keystroke::parse(binding) {
        Ok(stroke) => gpui_component::kbd::Kbd::new(stroke).into_any_element(),
        Err(_) => mono(binding.to_string(), theme::text_faint()).into_any_element(),
    }
}

/// A tooltip with a key badge after its text, for a button that has a shortcut. A binding that does
/// not parse draws no badge.
pub fn key_tooltip(
    text: &'static str,
    binding: &'static str,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    move |window, cx| {
        gpui_component::tooltip::Tooltip::new(text)
            .key_binding(
                gpui::Keystroke::parse(binding)
                    .ok()
                    .map(gpui_component::kbd::Kbd::new),
            )
            .build(window, cx)
    }
}

/// A [`primary_button`] that can be switched off. With `enabled` false it takes no listener and no
/// hover, is drawn in the disabled tokens, and its tooltip is `reason`.
pub fn primary_button_if(
    id: impl Into<ElementId>,
    icon: Option<IconName>,
    label: impl Into<SharedString>,
    enabled: bool,
    reason: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let icon = icon.map(Icon::new);
    text_button_if(
        id,
        ButtonStyle::Primary,
        icon,
        label,
        enabled,
        reason,
        on_click,
    )
}

/// A chip that is also a switch: the filter pills over the graph, and anything else that is a set
/// of independent on/off facets rather than a choice between values.
///
/// Off is drawn as the same chip drained of colour rather than as a different shape, so turning
/// one back on does not move the row.
pub fn toggle_pill(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    colour: Rgba,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let (dot, text, edge) = if active {
        (colour, theme::text(), colour)
    } else {
        (theme::text_faint(), theme::text_faint(), theme::border())
    };

    pill(edge)
        .h(px(24.))
        .px_2p5()
        .gap_1p5()
        .id(id)
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()))
        .child(div().size(px(7.)).flex_none().rounded_full().bg(dot))
        .child(mono(label, text))
        .on_click(on_click)
}

/// A [`toggle_pill`] that can be switched off. With `enabled` false it takes no listener and no
/// hover, is drawn in the disabled tokens, and its tooltip is `reason`.
pub fn toggle_pill_if(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    colour: Rgba,
    active: bool,
    enabled: bool,
    reason: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    if enabled {
        return toggle_pill(id, label, colour, active, on_click);
    }
    let reason: SharedString = reason.into();
    pill(theme::border())
        .h(px(24.))
        .px_2p5()
        .gap_1p5()
        .id(id)
        .bg(theme::disabled_fill())
        .child(
            div()
                .size(px(7.))
                .flex_none()
                .rounded_full()
                .bg(theme::disabled_text()),
        )
        .child(mono(label, theme::disabled_text()))
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(reason.clone()).build(window, cx)
        })
}

/// A tick box: what a row is chosen with when several may be.
///
/// Square like everything else, and the one place a small block fills with the accent — a tick is
/// read at a glance across a column, and an outline that only changed colour is not.
pub fn check_box(
    id: impl Into<ElementId>,
    checked: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let mut root = div()
        .id(id)
        .size(px(18.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .border_1()
        .cursor_pointer();

    root = match checked {
        true => root.bg(theme::accent()).border_color(theme::accent()),
        false => root.bg(theme::surface()).border_color(theme::border()),
    };

    root.hover(|this| this.border_color(theme::accent()))
        .when(checked, |this| {
            this.child(
                Icon::new(IconName::Check)
                    .with_size(Size::XSmall)
                    .text_color(theme::on_accent()),
            )
        })
        .on_click(on_click)
}

/// A [`check_box`] that can be switched off. With `enabled` false it takes no click and no hover,
/// is drawn in the disabled tokens (ticked or not), and its tooltip is `reason`.
pub fn check_box_if(
    id: impl Into<ElementId>,
    checked: bool,
    enabled: bool,
    reason: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    if enabled {
        return check_box(id, checked, on_click);
    }
    let reason: SharedString = reason.into();
    div()
        .id(id)
        .size(px(18.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .border_1()
        .bg(theme::disabled_fill())
        .border_color(theme::border())
        .when(checked, |this| {
            this.child(
                Icon::new(IconName::Check)
                    .with_size(Size::XSmall)
                    .text_color(theme::disabled_text()),
            )
        })
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(reason.clone()).build(window, cx)
        })
}

/// A [`check_box`] with its label beside it, the whole of it clickable — a feature switch on a
/// list row. `enabled: false` draws it dimmed and inert: a feature that is always on for this
/// kind of row is shown ticked and disabled rather than left out.
pub fn check_label(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let row = div()
        .id(id.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::text_muted())
        .child(check_box(
            ElementId::Name(format!("{id}-box").into()),
            checked,
            |_, _, _| {},
        ))
        .child(label.into());
    if enabled {
        row.cursor_pointer().on_click(on_click)
    } else {
        row.opacity(0.5)
    }
}

/// A run of text that gives up rather than wrapping, and says the whole of itself on hover.
///
/// **A name that does not fit is elided, never folded onto a second line.** A row in this interface
/// is one line high — a picker's rows, a path in a footer, a title in a card — so a long value that
/// wrapped would push everything under it down. What is cut off is not lost: the full string is the
/// element's tooltip, which is why this takes an id.
pub fn elided(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    colour: Rgba,
    size: Pixels,
) -> Stateful<Div> {
    let text: SharedString = text.into();
    let full = text.clone();
    elided_with(id, text, full, colour, size)
}

/// An [`elided`] that loses its middle and not its end, for names that differ in their last part.
pub fn elided_middle(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    colour: Rgba,
    size: Pixels,
) -> Stateful<Div> {
    elided(id, text, colour, size).text_ellipsis_middle()
}

/// The same, where what is worth reading in full is not the run itself: a file's name is elided but
/// the whole **path** is what answers "which one is this", and the row already says the name.
pub fn elided_with(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    tooltip: impl Into<SharedString>,
    colour: Rgba,
    size: Pixels,
) -> Stateful<Div> {
    let text: SharedString = text.into();
    let full: SharedString = tooltip.into();

    div()
        .id(id)
        .flex_1()
        .min_w(px(0.))
        .text_size(size)
        .text_color(colour)
        .truncate()
        .child(text)
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(full.clone()).build(window, cx)
        })
}

/// A value between two nudges: `−`, what it currently reads, `+`.
///
/// The label is a string rather than a number because what a stepper steps is not always counted
/// in the same unit it is printed in.
pub fn stepper(
    id: &'static str,
    label: impl Into<SharedString>,
    on_down: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_up: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .child(icon_button(
            (id, 0u32),
            IconName::Minus,
            "Decrease",
            false,
            on_down,
        ))
        .child(
            div()
                .w(px(46.))
                .flex()
                .justify_center()
                .child(mono(label, theme::text_muted())),
        )
        .child(icon_button(
            (id, 1u32),
            IconName::Plus,
            "Increase",
            false,
            on_up,
        ))
}

/// A bar that opens and shuts what is under it: a chevron, a heading, and whatever summary the
/// caller wants readable while it is shut.
pub fn disclosure(
    id: impl Into<ElementId>,
    title: &str,
    summary: impl IntoElement,
    open: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(32.))
        .px_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .bg(theme::pane_bg())
        .border_t_1()
        .border_color(theme::border())
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()))
        .child(section_label(title))
        .child(summary)
        .child(div().flex_1().min_w(px(0.)))
        .child(
            Icon::new(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronUp
            })
            .with_size(Size::XSmall)
            .text_color(theme::text_faint()),
        )
        .on_click(on_toggle)
}
