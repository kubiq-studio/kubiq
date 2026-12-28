//! The internal browser's tab: an action bar over a native webview.
//!
//! The bar is the markdown viewer header's shape — a 32px row on `pane_bg` with a bottom rule and
//! flush icon buttons. The page under it is `ui::web_view`'s rectangle; a webview is a native view
//! stacked over the window, so while the address dropdown is down `ui::shell::overlaid` hides it
//! rather than let it cover the list.
//!
//! The dropdown is the ⌘K navigator's: `deferred(anchored(..))` hung off the field, key context and
//! handlers on the field itself.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, Context, Focusable as _, InteractiveElement,
    IntoElement, KeyBinding, MouseButton, ParentElement, StatefulInteractiveElement as _, Styled,
    Transformation, anchored, deferred, div, percentage, point, px,
};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, Size};

use crate::app::AppState;
use crate::state::MenuId;
use crate::state::browser::{self, BrowserTab};
use crate::theme;
use crate::ui::dock::TabInfo;
use crate::ui::kit::{
    ContextItem, context_menu, elided, field, file_row, icon_button, icon_button_if, row_font,
};
use crate::ui::{eid, web_view};

/// The bar's height: the viewer header's.
const HEADER: f32 = 32.0;

/// The longest a tab label is drawn before it is cut; the tooltip carries the whole address.
const LABEL_MAX: usize = 28;

const CONTEXT: &str = "BrowserBar";
const FIELD_CONTEXT: &str = "BrowserBar > Input";
/// The whole tab — bar and page. The page's webview holds gpui's focus while the page has the
/// keyboard (`web_view::claim_keyboard`), and ⌘ keys reach gpui's keymap before the page, so a
/// binding here sees the key wherever the user is in the tab.
const TAB_CONTEXT: &str = "BrowserTab";

gpui::actions!(
    kubiq_browser,
    [
        BrowserUp,
        BrowserDown,
        BrowserEnter,
        BrowserDismiss,
        BrowserZoomIn,
        BrowserZoomOut,
        BrowserZoomReset,
        BrowserReload,
        BrowserHardReload
    ]
);

/// The address field's keys, bound for the bar and for the input inside it — the navigator's
/// device, for its reason (the input binds the same keys one node deeper).
pub fn key_bindings() -> Vec<KeyBinding> {
    fn both<A: gpui::Action + Clone>(key: &'static str, action: A) -> [KeyBinding; 2] {
        [
            KeyBinding::new(key, action.clone(), Some(CONTEXT)),
            KeyBinding::new(key, action, Some(FIELD_CONTEXT)),
        ]
    }
    [
        both("up", BrowserUp),
        both("down", BrowserDown),
        both("enter", BrowserEnter),
        both("escape", BrowserDismiss),
    ]
    .into_iter()
    .flatten()
    .chain(tab_bindings())
    .collect()
}

/// The page's own keys, anywhere in a browser tab: zoom and reload, ⌘ on macOS and Ctrl
/// elsewhere. A tab is deeper than the workbench, so ⇧⌘= zooms the page here and the interface
/// everywhere else. A shifted digit or sign arrives as the character it types (⇧⌘= as `cmd-+`
/// on a US layout) or as the key with shift, depending on the layout, so both spellings are bound.
fn tab_bindings() -> Vec<KeyBinding> {
    fn bind<A: gpui::Action>(key: &'static str, action: A) -> KeyBinding {
        KeyBinding::new(key, action, Some(TAB_CONTEXT))
    }
    vec![
        bind(crate::ui::secondary!("shift-="), BrowserZoomIn),
        bind(crate::ui::secondary!("+"), BrowserZoomIn),
        bind(crate::ui::secondary!("shift-+"), BrowserZoomIn),
        bind(crate::ui::secondary!("shift--"), BrowserZoomOut),
        bind(crate::ui::secondary!("_"), BrowserZoomOut),
        bind(crate::ui::secondary!("shift-0"), BrowserZoomReset),
        bind(crate::ui::secondary!(")"), BrowserZoomReset),
        bind(crate::ui::secondary!("r"), BrowserReload),
        bind(crate::ui::secondary!("shift-r"), BrowserHardReload),
    ]
}

/// A [`tab_bindings`] key as the `⋯` menu shows it: `rest` after ⌘, or after `Ctrl+` off macOS.
pub(crate) fn shortcut(rest: &str) -> String {
    match cfg!(target_os = "macos") {
        true => format!("\u{2318}{rest}"),
        false => format!("Ctrl+{}", rest.replace('\u{21e7}', "Shift+")),
    }
}

/// Whether a key is the presentation's shortcut, the same one on every platform. [`tab_frame`]
/// reads it as a key event: an action does not say that the key is held down and repeats. While
/// the page has the keyboard it is read natively (`web_view::PresentationAsk`).
fn is_present_key(key: &gpui::Keystroke) -> bool {
    let wanted = gpui::Modifiers {
        alt: true,
        shift: true,
        ..Default::default()
    };
    key.key == "f" && key.modifiers == wanted
}

/// The presentation's shortcut, as the `⋯` menu shows it.
fn present_shortcut() -> &'static str {
    match cfg!(target_os = "macos") {
        true => "\u{2325}\u{21e7}F",
        false => "Alt+Shift+F",
    }
}

fn tab_of<'a>(app: &'a AppState, key: &str, cx: &gpui::App) -> Option<&'a BrowserTab> {
    app.open_project(cx)?.browser.tab(key)
}

/// The dock tab: the page's title (else its host), a globe before it.
pub fn tab(app: &AppState, key: &str, cx: &gpui::App) -> TabInfo {
    let Some(tab) = tab_of(app, key, cx) else {
        return TabInfo {
            label: "Browser".into(),
            icon: Some(IconName::Globe.into()),
            ..TabInfo::default()
        };
    };
    let label = tab.label();
    let short = match label.chars().count() > LABEL_MAX {
        true => format!(
            "{}\u{2026}",
            label.chars().take(LABEL_MAX - 1).collect::<String>()
        ),
        false => label,
    };
    TabInfo {
        label: short.into(),
        tooltip: Some(tab.url.clone().into()).filter(|url: &gpui::SharedString| !url.is_empty()),
        icon: Some(IconName::Globe.into()),
        ..TabInfo::default()
    }
}

/// The tab's body: the bar, then the page.
pub fn render(
    app: &AppState,
    key: &str,
    window: &gpui::Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(tab) = tab_of(app, key, cx) else {
        return div().into_any_element();
    };
    let loading = tab.loading;
    // A set width is a narrower rectangle for the webview, centred, so the page truly reflows —
    // never a zoom. `max_w_full` clamps it to a tab narrower than the width asked for.
    let page = web_view::element(key).map(|page| match tab.viewport {
        None => page,
        Some(width) => div()
            .flex()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .justify_center()
            .bg(theme::app_bg())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .w(px(width as f32))
                    .max_w_full()
                    .min_h(px(0.))
                    .child(page),
            )
            .into_any_element(),
    });
    // Set to browse via a remote whose proxy did not start: no webview at all, so nothing leaves
    // from this machine instead ([`AppState::settle_browser`]).
    let stalled = tab
        .via_remote
        .as_ref()
        .is_some_and(|via| via.port.is_none());
    let body = page.unwrap_or_else(|| {
        let notice = match web_view::SUPPORTED {
            true if stalled => {
                "Browse via remote: the proxy is not running, so this tab loads nothing. \
                 Use \u{201c}Restart remote proxy\u{201d} in the Remote menu, or turn \
                 \u{201c}Browse via remote\u{201d} off."
            }
            true => "Starting the browser\u{2026}",
            false => "The internal browser is not available on this platform.",
        };
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .text_size(theme::font(theme::Family::Chrome, theme::Role::Body))
            .text_color(theme::text_faint())
            .child(notice)
            .into_any_element()
    });

    tab_frame(key, cx)
        .child(bar(app, tab, loading, window, cx))
        .child(body)
        .into_any_element()
}

/// The page alone, for a window it fills (`app/present.rs`). The width set for the tab does not
/// apply here.
pub fn presented(app: &AppState, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    tab_frame(key, cx)
        .track_focus(&app.presentation_focus)
        // Escape while gpui has the keyboard. The page's own Escape comes from a native event,
        // and gpui can hear that key too, so it does not count here.
        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
            if event.keystroke.key == "escape"
                && !event.keystroke.modifiers.modified()
                && !event.is_held
                && !web_view::page_has_keyboard(window, cx)
            {
                this.escape_presentation(std::time::Instant::now(), window, cx);
            }
        }))
        .children(web_view::element(key))
        .into_any_element()
}

/// The tab's root, with the keys that work anywhere in it.
fn tab_frame(key: &str, cx: &mut Context<AppState>) -> gpui::Div {
    let [zoom_in, zoom_out, zoom_reset, reload, hard, present] = [0; 6].map(|_| key.to_string());
    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(theme::pane_bg())
        .key_context(TAB_CONTEXT)
        .on_action(cx.listener(move |this, _: &BrowserZoomIn, _, cx| {
            this.browser_zoom(&zoom_in, Some(true), cx);
        }))
        .on_action(cx.listener(move |this, _: &BrowserZoomOut, _, cx| {
            this.browser_zoom(&zoom_out, Some(false), cx);
        }))
        .on_action(cx.listener(move |this, _: &BrowserZoomReset, _, cx| {
            this.browser_zoom(&zoom_reset, None, cx);
        }))
        .on_action(cx.listener(move |this, _: &BrowserReload, _, cx| {
            this.browser_reload(&reload, cx);
        }))
        .on_action(cx.listener(move |this, _: &BrowserHardReload, _, cx| {
            this.browser_hard_reload(&hard, cx);
        }))
        .on_key_down(
            cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                if !web_view::SUPPORTED || !is_present_key(&event.keystroke) {
                    return;
                }
                // A repeat toggles nothing, and types nothing in the address field.
                cx.stop_propagation();
                if !event.is_held {
                    this.toggle_presentation(&present, window, cx);
                }
            }),
        )
}

fn bar(
    app: &AppState,
    tab: &BrowserTab,
    loading: bool,
    window: &gpui::Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let key = tab.key.clone();
    let (back, forward, go) = (key.clone(), key.clone(), key.clone());

    let row = div()
        .h(px(HEADER))
        .flex()
        .flex_none()
        .items_center()
        .bg(theme::pane_bg())
        .border_b_1()
        .border_color(theme::border())
        .child(icon_button_if(
            eid("browser-back", &key),
            IconName::ArrowLeft,
            "Back",
            true,
            cx.listener(move |this, _, _, cx| {
                this.browser_back(&back, cx);
            }),
        ))
        .child(icon_button_if(
            eid("browser-forward", &key),
            IconName::ArrowRight,
            "Forward",
            true,
            cx.listener(move |this, _, _, cx| {
                this.browser_forward(&forward, cx);
            }),
        ))
        .child(load_button(&key, loading, cx));

    let driven = tab.driven_by.as_ref().map(|(name, _)| {
        let size = theme::font(theme::Family::Chrome, theme::Role::Meta);
        let text = format!("In use: {name}");
        elided(eid("browser-driven", &key), text, theme::warning(), size)
            .flex_none()
            .max_w(gpui::relative(0.3))
            .px_2()
    });
    row.children(driven)
        .child(address(app, tab, window, cx))
        // Enter's twin, for a mouse that just pasted: goes to what the field says — the page
        // itself when nothing was changed, so it doubles as reload.
        .child(icon_button_if(
            eid("browser-go", &key),
            IconName::ArrowRight,
            "Go to address",
            true,
            cx.listener(move |this, _, _, cx| {
                this.submit_browser_bar(&go, cx);
            }),
        ))
        .child(more(app, tab, cx))
        .into_any_element()
}

/// What a row of the `⋯` menu does.
#[derive(Clone, Copy)]
enum More {
    Screenshot,
    Present,
    /// `true` bypasses the cache.
    Reload(bool),
    /// `Some(true)` in, `Some(false)` out, `None` back to 100%.
    Zoom(Option<bool>),
    /// Lay the page out this wide; `None` fills the tab.
    Viewport(Option<u32>),
    CustomWidth,
    /// Route the tab through the current project's remote, or back.
    ViaRemote,
}

/// The bar's `⋯`, in the viewer header's idiom: an icon button that puts a context menu down where
/// it was clicked. Zoom, per tab, with the current percentage on the row that resets it, and the
/// width the page is laid out at, the current one ticked.
fn more(app: &AppState, tab: &BrowserTab, cx: &mut Context<AppState>) -> AnyElement {
    let key = tab.key.clone();
    let menu = app
        .browser_more
        .clone()
        .filter(|(at, _)| *at == key && app.workbench.open_menu == Some(MenuId::BrowserMore));
    let trigger = key.clone();
    let mut root = div().h_full().flex().flex_none().items_center().child(
        icon_button(
            eid("browser-more", &key),
            IconName::EllipsisVertical,
            "More: full screen, reload, zoom, width",
            menu.is_some(),
            cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                let at = event.position();
                this.open_browser_more(&trigger, (at.x.into(), at.y.into()), cx);
            }),
        )
        .h_full(),
    );
    if let Some((_, at)) = menu {
        let percent = format!("{}%", (tab.zoom * 100.0).round() as i64);
        // Rows and what they do, side by side: the menu answers by position, separators included.
        let mut rows: Vec<(ContextItem, Option<More>)> = Vec::new();
        if web_view::SCREENSHOT {
            rows.push((ContextItem::new("Copy screenshot"), Some(More::Screenshot)));
            rows.push((ContextItem::separator(), None));
        }
        if web_view::SUPPORTED {
            rows.push((
                ContextItem::new(web_view::presentation_label(&key)).detail(present_shortcut()),
                Some(More::Present),
            ));
            rows.push((ContextItem::separator(), None));
        }
        rows.extend([
            (
                ContextItem::new("Reload").detail(shortcut("R")),
                Some(More::Reload(false)),
            ),
            (
                ContextItem::new("Reload, bypassing the cache").detail(shortcut("\u{21e7}R")),
                Some(More::Reload(true)),
            ),
            (ContextItem::separator(), None),
            (
                ContextItem::new("Zoom in").detail(shortcut("\u{21e7}=")),
                Some(More::Zoom(Some(true))),
            ),
            (
                ContextItem::new("Zoom out").detail(shortcut("\u{21e7}-")),
                Some(More::Zoom(Some(false))),
            ),
            (
                ContextItem::new("Reset zoom")
                    .detail(format!("{percent}  {}", shortcut("\u{21e7}0"))),
                Some(More::Zoom(None)),
            ),
            (ContextItem::separator(), None),
        ]);
        let mark = |row: ContextItem, on: bool| match on {
            true => row.detail("\u{2713}"),
            false => row,
        };
        rows.push((
            mark(
                ContextItem::new("Width: fill the tab"),
                tab.viewport.is_none(),
            ),
            Some(More::Viewport(None)),
        ));
        for (name, width) in browser::VIEWPORTS {
            rows.push((
                mark(
                    ContextItem::new(format!("Width: {name} {width}px")),
                    tab.viewport == Some(width),
                ),
                Some(More::Viewport(Some(width))),
            ));
        }
        let custom = tab
            .viewport
            .filter(|width| !browser::VIEWPORTS.iter().any(|(_, preset)| preset == width));
        let mut custom_row = ContextItem::new("Width: custom\u{2026}");
        if let Some(width) = custom {
            custom_row = custom_row.detail(format!("{width}px \u{2713}"));
        }
        rows.push((custom_row, Some(More::CustomWidth)));
        // A tab already proxied keeps the row, so it can be turned off after a project switch.
        if tab.via_remote.is_some() || app.browser_remote(cx).is_some() {
            rows.push((ContextItem::separator(), None));
            rows.push((
                mark(
                    ContextItem::new("Browse via remote"),
                    tab.via_remote.is_some(),
                ),
                Some(More::ViaRemote),
            ));
        }

        let (items, actions): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
        let view = cx.entity();
        let target = key.clone();
        root = root.child(context_menu(
            eid("browser-more-menu", &key),
            point(px(at.0), px(at.1)),
            items,
            crate::ui::indexed(&view, move |this, index, window, cx| {
                this.dismiss_browser_more(cx);
                match actions.get(index).copied().flatten() {
                    Some(More::Screenshot) => {
                        this.browser_screenshot(&target, cx);
                    }
                    Some(More::Present) => this.toggle_presentation(&target, window, cx),
                    Some(More::Reload(false)) => {
                        this.browser_reload(&target, cx);
                    }
                    Some(More::Reload(true)) => {
                        this.browser_hard_reload(&target, cx);
                    }
                    Some(More::Zoom(step)) => {
                        this.browser_zoom(&target, step, cx);
                    }
                    Some(More::Viewport(width)) => {
                        this.set_browser_viewport(&target, width, cx);
                    }
                    Some(More::CustomWidth) => this.ask_browser_width(&target, window, cx),
                    Some(More::ViaRemote) => this.toggle_browser_via_remote(&target, cx),
                    None => {}
                }
            }),
            crate::ui::handler(&view, |this, _, cx| this.dismiss_browser_more(cx)),
        ));
    }
    root.into_any_element()
}

/// The one load control after the arrows: while the page loads it is the spinner and a click stops
/// the load; once the load has finished or been stopped it is the Reload button.
fn load_button(key: &str, loading: bool, cx: &mut Context<AppState>) -> AnyElement {
    let target = key.to_string();
    if !loading {
        return icon_button_if(
            eid("browser-reload", key),
            IconName::RotateCw,
            "Reload",
            true,
            cx.listener(move |this, _, _, cx| {
                this.browser_reload(&target, cx);
            }),
        )
        .into_any_element();
    }
    div()
        .id(eid("browser-stop", key))
        .size(px(30.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()))
        .tooltip(|window, cx| {
            gpui_component::tooltip::Tooltip::new("Stop loading").build(window, cx)
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.browser_stop(&target, cx);
        }))
        .child(
            Icon::new(IconName::LoaderCircle)
                .with_size(Size::Small)
                .text_color(theme::accent())
                .with_animation(
                    eid("browser-spin", key),
                    Animation::new(Duration::from_millis(900)).repeat(),
                    |icon, delta| icon.transform(Transformation::rotate(percentage(delta))),
                ),
        )
        .into_any_element()
}

/// The address field, with its dropdown hung off it while one is down.
fn address(
    app: &AppState,
    tab: &BrowserTab,
    window: &gpui::Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(input) = tab.input.clone() else {
        return div().flex_1().into_any_element();
    };
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    let key = tab.key.clone();
    let (up, down, enter, dismiss) = (key.clone(), key.clone(), key.clone(), key.clone());

    let mut bar = field(theme::border(), focused)
        .relative()
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .px_2()
        .key_context(CONTEXT)
        .on_action(
            cx.listener(move |this, _: &BrowserUp, _, cx| {
                this.move_browser_dropdown(&up, false, cx)
            }),
        )
        .on_action(cx.listener(move |this, _: &BrowserDown, _, cx| {
            this.move_browser_dropdown(&down, true, cx)
        }))
        .on_action(
            cx.listener(move |this, _: &BrowserEnter, _, cx| this.submit_browser_bar(&enter, cx)),
        )
        // Escape closes the list and leaves the text; with no list up it is the window's.
        .on_action(cx.listener(move |this, _: &BrowserDismiss, _, cx| {
            match this.browser_dropdown.is_some() {
                true => this.close_browser_dropdown(&dismiss, cx),
                false => cx.propagate(),
            }
        }))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(theme::font(theme::Family::Chrome, theme::Role::Body))
                .child(Input::new(&input).appearance(false)),
        );

    if app
        .browser_dropdown
        .as_ref()
        .is_some_and(|drop| drop.key == key)
    {
        bar = bar.child(dropdown(app, &key, cx));
    }
    bar.into_any_element()
}

/// The history list, in the navigator's shape: a zero-size box at the field's bottom-left carrying
/// a deferred, anchored panel.
fn dropdown(app: &AppState, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let found = app.browser_suggestions(key, cx);
    if found.is_empty() {
        return div().into_any_element();
    }
    let at = app
        .browser_dropdown
        .as_ref()
        .and_then(|drop| drop.cursor)
        .map(|at| at.min(found.len() - 1));

    let rows: Vec<AnyElement> = found
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let label = match entry.title.is_empty() {
                true => entry.url.clone(),
                false => entry.title.clone(),
            };
            let target = key.to_string();
            file_row(
                ("browser-row", index),
                0,
                false,
                at == Some(index),
                true,
                row_font(),
            )
            .child(elided(
                ("browser-row-label", index),
                label,
                theme::text(),
                theme::font(theme::Family::Chrome, theme::Role::Body),
            ))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .max_w(px(220.))
                    .font_family(theme::MONO_FONT)
                    .child(elided(
                        ("browser-row-url", index),
                        entry.url.clone(),
                        theme::text_faint(),
                        theme::font(theme::Family::Chrome, theme::Role::Meta),
                    )),
            )
            // Mouse-down rather than click: the field blurs on the press and takes the list with
            // it before a click would land.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| this.pick_browser_suggestion(&target, index, cx)),
            )
            .into_any_element()
        })
        .collect();

    let list = deferred(
        anchored()
            .snap_to_window_with_margin(px(8.))
            .child(crate::ui::kit::scroll_area(
                div()
                    .id("browser-dropdown")
                    .w(px(520.))
                    .max_h(px(320.))
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .bg(theme::surface_raised())
                    .border_l(px(theme::accent_edge()))
                    .border_color(theme::accent())
                    .shadow_lg()
                    .occlude()
                    .children(rows),
            )),
    )
    .priority(2);

    div()
        .absolute()
        .bottom_0()
        .left_0()
        .w_0()
        .h_0()
        .child(list)
        .into_any_element()
}

/// A page's HTTP sign-in question: `kit::modal` with two fields, `kit::prompt_modal`'s shape
/// doubled. Cancel loads the page without credentials.
pub fn auth_prompt(
    app: &AppState,
    window: &gpui::Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    use crate::ui::kit::{ghost_button, label_block, modal, modal_note, primary_button};

    let Some(prompt) = app.browser_auth_prompt.as_ref() else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let ask = &prompt.ask;
    let mut note = format!("{} asks you to sign in", ask.host);
    if !ask.realm.is_empty() {
        note.push_str(&format!(" to \u{201c}{}\u{201d}", ask.realm));
    }
    note.push_str(". The credentials are kept in memory for this session only, and never saved.");
    if ask.failed {
        note = format!("The username or password was not accepted. {note}");
    }
    let input = |label: &str, state: &gpui::Entity<gpui_component::input::InputState>| {
        let focused = state.read(cx).focus_handle(cx).is_focused(window);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(label_block(label, ""))
            .child(
                field(theme::border(), focused)
                    .h(px(30.))
                    .px_2()
                    .child(Input::new(state).appearance(false)),
            )
    };
    let body = div()
        .flex()
        .flex_col()
        .gap_3()
        .pt_3()
        .child(modal_note(&note))
        .child(input("Username", &prompt.user))
        .child(input("Password", &prompt.pass))
        .into_any_element();
    let valid = !prompt.user.read(cx).value().is_empty();
    let sign_in = crate::ui::handler(&view, |this, _, cx| this.confirm_browser_auth(cx));
    let cancel = crate::ui::handler(&view, |this, _, cx| this.close_browser_auth(cx));
    let confirm = primary_button("browser-auth-confirm", None, "Sign in", move |_, w, cx| {
        sign_in(w, cx)
    });
    let footer = div()
        .flex()
        .items_center()
        .gap_2()
        .child(ghost_button(
            "browser-auth-cancel",
            None,
            "Cancel",
            move |_, w, cx| cancel(w, cx),
        ))
        .child(if valid { confirm } else { confirm.opacity(0.5) })
        .into_any_element();
    modal(
        "browser-auth",
        theme::accent(),
        "Sign in",
        body,
        footer,
        crate::ui::handler(&view, |this, _, cx| this.close_browser_auth(cx)),
        window,
    )
}

/// The `⋯` menu's *Custom width…* question: `kit::prompt_modal`, the window's one shape for a
/// question with a field.
pub fn width_prompt(
    app: &AppState,
    window: &gpui::Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(prompt) = app.browser_width_prompt.as_ref() else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let valid = browser::parse_viewport(&prompt.input.read(cx).value()).is_some();
    let note = format!(
        "The page is laid out this many CSS pixels wide, centred in the tab, from {} to {}. Only \
         the width changes: the browser still says it is a desktop.",
        kubiq_proto::browser::VIEWPORT_MIN,
        kubiq_proto::browser::VIEWPORT_MAX,
    );
    crate::ui::kit::prompt_modal(
        "browser-width",
        "Custom page width",
        Some(&note),
        "Width (px)",
        &prompt.input,
        "Set width",
        valid,
        crate::ui::handler(&view, |this, _, cx| this.confirm_browser_width(cx)),
        crate::ui::handler(&view, |this, _, cx| this.close_browser_width(cx)),
        window,
        cx,
    )
}
