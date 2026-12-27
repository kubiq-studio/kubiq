//! What stands over a space: the question about permissions, the card of a crash, the script's
//! dialogs, the command menu and the toasts.

use crate::theme::{self, Family, Role};
use crate::ui::kit::controls::{ButtonStyle, field, text_button};
use crate::ui::kit::menu::MENU_LAYER;
use crate::ui::kit::{self, ghost_button, icon_button, mono, primary_button, slab};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AnyTooltip, AppContext as _, Bounds, Context, EmptyView, Focusable as _,
    InteractiveElement, IntoElement, ParentElement, Point, SharedString,
    StatefulInteractiveElement, Styled, Window, canvas, deferred, div, px,
};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _};
use kubiq_spaces::grants;
use kubiq_spaces::permissions::{PermissionRow, Risk};
use kubiq_spaces::proto::Dialog;
use serde_json::Value;
use std::rc::Rc;

use crate::ui::spaces::pick;
use crate::ui::spaces::tone;
use crate::ui::spaces::view::{Phase, SpaceView, Wish};

/// A reload failed: say it over the interface that still runs.
pub fn banner(s: &SpaceView, cx: &mut Context<SpaceView>) -> Option<AnyElement> {
    let why = s.load_error.clone()?;
    Some(
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .pl_3()
            .pr_2()
            .py_1()
            .bg(theme::danger_soft())
            .border_l(px(theme::accent_edge()))
            .border_color(theme::danger())
            .child(
                Icon::new(IconName::TriangleAlert)
                    .with_size(theme::icon_md())
                    .flex_none()
                    .text_color(theme::danger()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(theme::font(Family::Chrome, Role::Body))
                    .text_color(theme::text())
                    .child("The new version did not load. The last good one still runs."),
            )
            .child(
                kit::elided(
                    "load-error",
                    why.lines().next().unwrap_or_default().to_string(),
                    theme::text_muted(),
                    theme::font(Family::Chrome, Role::Meta),
                )
                .flex_1()
                .min_w(px(0.)),
            )
            .child(ghost_button(
                "load-error-show",
                None,
                "Show",
                cx.listener(|this, _, _, cx| {
                    this.dev.show_errors();
                    cx.notify();
                }),
            ))
            .child(icon_button(
                "load-error-close",
                IconName::Close,
                "Dismiss",
                false,
                cx.listener(|this, _, _, cx| {
                    this.load_error = None;
                    cx.notify();
                }),
            ))
            .into_any_element(),
    )
}

/// The layer of the dialogs of Kubiq, as `kit::modal` has it. Nothing of a script is on it or above.
const TRUSTED: usize = 2;

pub fn layers(s: &SpaceView, window: &mut Window, cx: &mut Context<SpaceView>) -> Vec<AnyElement> {
    let mut out = Vec::new();
    if s.trusted() {
        // Another space can have its dialog in front, and then this one waits.
        if s.shown.is_some() {
            let card = s.phase == Phase::Consent;
            out.push(ground(s, !card));
            match card {
                true => out.push(consent(s, cx)),
                false => out.extend(pick::dialog(s, window, cx)),
            }
        }
        return out;
    }
    match &s.phase {
        Phase::Crashed(why) => out.push(crash(why, s, cx)),
        _ => out.extend(dialog(s, window, cx)),
    }
    if s.menu {
        out.push(menu(s, cx));
    }
    if !s.toasts.is_empty() {
        out.push(
            deferred(
                div()
                    .absolute()
                    .right(px(14.))
                    .bottom(px(36.))
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap_1p5()
                    .children(s.toasts.iter().map(|toast| {
                        div()
                            .max_w(px(380.))
                            .px_3()
                            .py_2()
                            .bg(theme::surface_raised())
                            .border_l(px(theme::accent_edge()))
                            .border_color(tone::ink(toast.tone))
                            .shadow_md()
                            .text_size(theme::font(Family::Chrome, Role::Body))
                            .text_color(theme::text())
                            .child(toast.text.clone())
                    })),
            )
            .priority(MENU_LAYER)
            .into_any_element(),
        );
    }
    out
}

/// What goes right under a dialog of Kubiq. It notes when the dialog comes on screen, and it takes the
/// place of a tooltip from below, which would stay over the dialog. `whole` is for a dialog that
/// covers the window and not only the space.
fn ground(s: &SpaceView, whole: bool) -> AnyElement {
    let shown = s.shown.clone();
    let look = canvas(
        move |bounds, window, cx| {
            let bounds = match whole {
                true => Bounds::new(Point::default(), window.viewport_size()),
                false => bounds,
            };
            window.set_tooltip(AnyTooltip {
                view: cx.new(|_| EmptyView).into(),
                mouse_position: window.mouse_position(),
                check_visible_and_update: Rc::new(move |_, window, _| {
                    bounds.contains(&window.mouse_position())
                }),
            });
        },
        move |_, _, _, cx| {
            let now = cx.background_executor().now();
            if let Some(shown) = shown.as_ref().and_then(|it| it.upgrade()) {
                shown.update(cx, |at, _| *at = at.or(Some(now)));
            }
        },
    );
    deferred(look.absolute().inset_0())
        .priority(TRUSTED)
        .into_any_element()
}

/// A card in the middle of the space, with the space under it out of reach.
fn over(card: impl IntoElement, layer: usize) -> AnyElement {
    deferred(
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme::scrim())
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(card),
    )
    .priority(layer)
    .into_any_element()
}

fn heading(text: String) -> gpui::Div {
    div()
        .text_size(theme::font(Family::Chrome, Role::Title))
        .text_color(theme::text())
        .child(text)
}

fn words(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(theme::font(Family::Chrome, Role::Body))
        .text_color(theme::text_muted())
        .child(text.into())
}

/// Which key signed the code. The name of an author is only what the code says of itself, so the card
/// does not show one.
fn signer(s: &SpaceView) -> gpui::Div {
    let (head, ink, text) = match &s.signer {
        Some(key) => (
            format!("Signed with key {}", kubiq_spaces::permissions::short(key)),
            theme::text(),
            "The key proves that two versions have one author. It does not prove who that is.",
        ),
        None => (
            "Not signed".to_string(),
            theme::warning(),
            "Nothing proves where this code comes from.",
        ),
    };
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .child(mono(head, ink).text_size(theme::font(Family::Chrome, Role::Meta)))
        .child(words(text).text_size(theme::font(Family::Chrome, Role::Meta)))
}

fn consent(s: &SpaceView, cx: &mut Context<SpaceView>) -> AnyElement {
    let allowed = s
        .consent
        .iter()
        .filter(|r| !s.denied.contains(&r.key))
        .count();
    let rows: Vec<AnyElement> = s
        .consent
        .iter()
        .enumerate()
        .map(|(ix, row)| {
            let (ink, risk) = match row.risk {
                Risk::High => (theme::danger(), "high risk"),
                Risk::Medium => (theme::warning(), "medium risk"),
                Risk::Low => (theme::text_muted(), "low risk"),
            };
            let key = row.key.clone();
            let denied = s.denied.contains(&row.key);
            let of = |r: &&PermissionRow| r.program == row.program;
            let many = s.consent.iter().filter(of).count();
            let first = ix == 0 || s.consent[ix - 1].program != row.program;
            let program = row.program.as_ref().filter(|_| many > 1);
            let head = program.filter(|_| first).map(|name| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pt_1()
                    .child(
                        mono(name.clone(), theme::text())
                            .min_w(px(0.))
                            .truncate()
                            .text_size(theme::font(Family::Chrome, Role::Body)),
                    )
                    .child(words(format!("{many} permissions")).flex_none())
            });
            let line = div()
                .when(program.is_some(), |this| this.ml_3())
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .py_2()
                .border_l(px(theme::accent_edge()))
                .border_color(ink)
                .bg(theme::surface())
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .child(
                            div()
                                .text_size(theme::font(Family::Chrome, Role::Body))
                                .text_color(theme::text())
                                .child(row.text.clone()),
                        )
                        .children(
                            (row.description.iter()).map(|text| pick::field("Description", text)),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(
                                    mono(risk, ink)
                                        .flex_none()
                                        .text_size(theme::font(Family::Chrome, Role::Micro)),
                                )
                                .child(
                                    mono(row.key.clone(), theme::text_faint())
                                        .min_w(px(0.))
                                        .truncate()
                                        .text_size(theme::font(Family::Chrome, Role::Micro)),
                                ),
                        ),
                )
                .child(kit::choice_group(
                    SharedString::from(format!("grant-{ix}")),
                    &[("Deny", None), ("Allow", None)],
                    usize::from(!denied),
                    true,
                    {
                        let space = cx.entity();
                        move |pick, _, cx| {
                            space.update(cx, |s, cx| s.set_grant(&key, pick == 1, cx))
                        }
                    },
                ));
            div()
                .flex()
                .flex_col()
                .gap_1()
                .children(head)
                .child(line)
                .into_any_element()
        })
        .collect();
    let total = s.consent.len();
    let older = s.consent.iter().any(|r| r.key == grants::OLDER);
    // A person opened the card for a secret that no row asks for now.
    let empty = s.consent.is_empty();
    let go = if empty {
        "Restart".to_string()
    } else if older && s.denied.contains(grants::OLDER) {
        "Do not start".to_string()
    } else if s.review.is_some() {
        format!("Restart with {allowed} of {total}")
    } else {
        format!("Start with {allowed} of {total}")
    };
    over(
        slab(theme::accent())
            .w(px(620.))
            .max_w_full()
            .max_h_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_5()
            .bg(theme::surface_raised())
            .child(heading(if s.review.is_some() {
                format!("Permissions of {}", s.name())
            } else {
                format!("{} requires permission:", s.name())
            }))
            .child(signer(s))
            .child(words(if older {
                "This version is older than the one that ran here before. It starts only after you \
                 allow that. The other permissions are optional."
            } else if empty {
                "No permission required now."
            } else {
                "All of these are optional. A denied call fails in the script, and the console \
                 shows it."
            }))
            .children(s.proxy.then(|| {
                words(
                    "A proxy is in use. It finds the address behind the name of a host, so Kubiq \
                     cannot check that a name does not lead to this machine or its network.",
                )
            }))
            .child(crate::ui::kit::scroll_area(
                div()
                    .id("grants")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(rows)
                    .children(pick::held(s, cx)),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(!empty, |this| {
                        this.child(kit::check_box(
                            "remember",
                            s.remember,
                            cx.listener(|this, _, _, cx| {
                                this.remember = !this.remember;
                                cx.notify();
                            }),
                        ))
                        .child(words("Remember"))
                    })
                    .child(div().flex_1())
                    .children(s.review.is_some().then(|| {
                        ghost_button(
                            "keep",
                            None,
                            "Cancel",
                            cx.listener(|this, _, _, cx| this.keep_permissions(cx)),
                        )
                    }))
                    .when(!empty, |this| {
                        this.child(ghost_button(
                            "deny-all",
                            None,
                            "Deny all",
                            cx.listener(|this, _, _, cx| {
                                this.denied = this.consent.iter().map(|r| r.key.clone()).collect();
                                this.answer_consent(cx);
                            }),
                        ))
                    })
                    .child(primary_button(
                        "consent-go",
                        None,
                        go,
                        cx.listener(|this, _, _, cx| this.press_consent(cx)),
                    )),
            ),
        TRUSTED,
    )
}

fn crash(why: &str, s: &SpaceView, cx: &mut Context<SpaceView>) -> AnyElement {
    // The stack belongs to the last error of the console, which came just before the stop.
    let stack = s
        .console
        .iter()
        .rev()
        .take(5)
        .find_map(|l| l.stack.clone().or_else(|| l.origin.clone()));
    let report = match &stack {
        Some(stack) => format!("{why}\n{stack}"),
        None => why.to_string(),
    };
    over(
        slab(theme::danger())
            .w(px(560.))
            .max_w_full()
            .max_h_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_5()
            .bg(theme::surface_raised())
            .child(heading(format!("{} stopped", s.name())))
            .child(
                div()
                    .text_size(theme::font(Family::Chrome, Role::Body))
                    .text_color(theme::text())
                    .child(why.to_string()),
            )
            .children(stack.map(|stack| {
                crate::ui::kit::scroll_area(
                    div()
                        .id("crash-stack")
                        .max_h(px(180.))
                        .overflow_y_scroll()
                        .p_2()
                        .bg(theme::app_bg())
                        .child(
                            mono(stack, theme::text_muted())
                                .text_size(theme::font(Family::Chrome, Role::Meta)),
                        ),
                )
            }))
            .child(words(
                "The interface is as it was when the space stopped. Nothing in it answers.",
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(ghost_button(
                        "crash-copy",
                        None,
                        "Copy",
                        cx.listener(move |this, _, _, cx| this.copy(report.clone(), cx)),
                    ))
                    .child(ghost_button(
                        "crash-console",
                        None,
                        "Open the console",
                        cx.listener(|this, _, _, cx| {
                            this.dev.show_errors();
                            cx.notify();
                        }),
                    ))
                    .child(primary_button(
                        "crash-reload",
                        None,
                        "Reload",
                        cx.listener(|this, _, _, cx| this.reload(cx)),
                    )),
            ),
        TRUSTED,
    )
}

/// The question that the script asked. Its words are fields under a title of Kubiq, and it covers only
/// the space, so it does not look like a dialog of Kubiq and is never over one.
fn dialog(s: &SpaceView, window: &mut Window, cx: &mut Context<SpaceView>) -> Option<AnyElement> {
    let (_, spec) = s.dialogs.front()?;
    let (title, text, ok, style) = match spec {
        Dialog::Confirm {
            title,
            text,
            ok,
            danger,
        } => {
            let style = match danger {
                true => ButtonStyle::Danger,
                false => ButtonStyle::Secondary,
            };
            (title, text, ok.as_deref(), style)
        }
        Dialog::Prompt { title, text, .. } => (title, text, None, ButtonStyle::Secondary),
    };
    let prompts = matches!(spec, Dialog::Prompt { .. });
    let mut body = div()
        .id("space-message-body")
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_3()
        .child(pick::field("Title", title));
    if !text.is_empty() {
        body = body.child(pick::field("Text", text));
    }
    if prompts {
        let focused = s.prompt.read(cx).focus_handle(cx).is_focused(window);
        body = body.child(kit::label_block("Value", "")).child(
            field(theme::border(), focused)
                .h(px(30.))
                .px_2()
                .child(Input::new(&s.prompt).appearance(false)),
        );
    }
    let card = slab(theme::border())
        .w(px(theme::modal_width()))
        .max_w_full()
        .max_h_full()
        .flex()
        .flex_col()
        .gap_3()
        .p_5()
        .bg(theme::surface_raised())
        .child(heading(message_title(&s.name())))
        .child(kit::scroll_area(body))
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap_2()
                .child(ghost_button(
                    "space-message-cancel",
                    None,
                    "Cancel",
                    cx.listener(|this, _, window, cx| this.answer(None, window, cx)),
                ))
                .child(text_button(
                    "space-message-ok",
                    style,
                    None,
                    ok.unwrap_or("OK").to_string(),
                    cx.listener(move |this, _, window, cx| match prompts {
                        true => this.answer_prompt(window, cx),
                        false => this.answer(Some(Value::Bool(true)), window, cx),
                    }),
                )),
        );
    Some(over(card, MENU_LAYER))
}

/// The title of each dialog that a script writes itself.
pub fn message_title(name: &str) -> String {
    format!("Message from {name}")
}

/// The commands of the space, under their button.
fn menu(s: &SpaceView, cx: &mut Context<SpaceView>) -> AnyElement {
    let row = |id: String, icon: Option<&str>, title: String| {
        div()
            .id(SharedString::from(id))
            .h(px(28.))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .hover(|this| this.bg(theme::hover()))
            .child(div().size(theme::icon_md()).flex_none().children(
                icon.and_then(tone::icon).map(|i| {
                    i.with_size(theme::icon_md())
                        .text_color(theme::text_muted())
                }),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(theme::font(Family::Chrome, Role::Body))
                    .text_color(theme::text())
                    .child(title),
            )
    };
    // What the user can do with the space itself, under the commands of its script.
    let wishes = [
        (Wish::Edit, "code", "Edit code"),
        (Wish::Publish, "package", "Publish\u{2026}"),
        (Wish::Agent, "bot", "Ask an agent\u{2026}"),
    ];
    let own: Vec<AnyElement> = wishes
        .into_iter()
        .filter(|_| s.editable)
        .map(|(wish, icon, title)| {
            row(format!("wish-{icon}"), Some(icon), title.into())
                .on_click(cx.listener(move |this, _, _, cx| this.wish(wish, cx)))
                .into_any_element()
        })
        .collect();
    let split = !own.is_empty() && !s.commands.is_empty();
    let rows: Vec<AnyElement> = s
        .commands
        .iter()
        .map(|c| {
            let id = c.id.clone();
            row(
                format!("command-{}", c.id),
                c.icon.as_deref(),
                c.title.clone(),
            )
            .children(c.key.as_deref().map(|k| {
                mono(k.to_string(), theme::text_faint())
                    .flex_none()
                    .text_size(theme::font(Family::Chrome, Role::Micro))
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.run_command(id.clone(), cx)))
            .into_any_element()
        })
        .collect();
    deferred(crate::ui::kit::scroll_area(
        div()
            .id("command-menu")
            .absolute()
            .top(px(40.))
            .right(px(8.))
            .w(px(280.))
            .max_h(px(420.))
            .overflow_y_scroll()
            .occlude()
            .py_1()
            .bg(theme::surface_raised())
            .border_1()
            .border_color(theme::border())
            .shadow_lg()
            .children(rows)
            .when(split, |this| {
                this.child(div().h(px(1.)).my_1().bg(theme::border()))
            })
            .children(own)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = false;
                cx.notify();
            })),
    ))
    .priority(MENU_LAYER)
    .into_any_element()
}
