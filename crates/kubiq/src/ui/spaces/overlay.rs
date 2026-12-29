//! What stands over a space: the question about permissions, the card of a crash, the script's
//! dialogs, the command menu and the toasts.

use crate::theme::{self, Family, Role};
use crate::ui::kit::controls::{ButtonStyle, field, text_button};
use crate::ui::kit::menu::MENU_LAYER;
use crate::ui::kit::{self, ghost_button, icon_button, mono, primary_button, slab};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AnyTooltip, AppContext as _, Bounds, Context, EmptyView, Focusable as _,
    InteractiveElement, IntoElement, ParentElement, Point, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, canvas, deferred, div, px,
};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _};
use kubiq_spaces::grants;
use kubiq_spaces::permissions::{PermissionRow, Risk};
use kubiq_spaces::proto::{Dialog, Source};
use serde_json::Value;
use std::rc::Rc;

use crate::ui::spaces::dev;
use crate::ui::spaces::panels;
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
                    .child("The new version did not load. The last good one is still running."),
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
                "This version is older than the one that ran here before. A start needs that permission. The other ones are optional."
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
            .child(heading(format!("Stopped: {}", s.name())))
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
                "The interface below is the last one before the stop. Its controls do nothing.",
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

/// A row of the menu.
fn menu_row(id: String, icon: Option<Icon>, title: impl Into<SharedString>) -> Stateful<gpui::Div> {
    let icon = icon.map(|i| {
        i.with_size(theme::icon_md())
            .text_color(theme::text_muted())
    });
    div()
        .id(SharedString::from(id))
        .h(px(theme::scaled(28.)))
        .px_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()))
        .child(div().size(theme::icon_md()).flex_none().children(icon))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text())
                .child(title.into()),
        )
}

/// What the user can do with the space, under the button of its row: with the space itself first, then
/// the commands of its script, and last what the one who writes it does.
fn menu(s: &SpaceView, cx: &mut Context<SpaceView>) -> AnyElement {
    let source = match s.source {
        Source::Folder => "folder",
        Source::Package => "package",
    };
    let version = s.manifest.as_ref().map(|m| m.space.version.as_str());
    let about = match version.filter(|v| !v.is_empty()) {
        Some(version) => format!("{version} \u{b7} {source}"),
        None => source.to_string(),
    };
    let head = mono(about, theme::text_faint())
        .px_3()
        .py_1()
        .flex_none()
        .truncate()
        .text_size(theme::font(Family::Chrome, Role::Micro));

    let mut own = Vec::new();
    if s.asks {
        let icon = Icon::new(kit::KubiqIcon::SettingsPolicies);
        own.push(
            menu_row("menu-permissions".into(), Some(icon), "Permissions")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.menu = false;
                    this.review_permissions(cx);
                    cx.notify();
                }))
                .into_any_element(),
        );
    }
    let icon = Icon::new(IconName::RotateCw);
    own.push(
        menu_row("menu-reload".into(), Some(icon), "Reload")
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu = false;
                this.reload(cx);
                cx.notify();
            }))
            .into_any_element(),
    );
    let icon = Icon::new(IconName::PanelBottom);
    own.push(
        menu_row("menu-dev".into(), Some(icon), dev::TITLE)
            .when(s.dev.open, |this| {
                this.child(
                    Icon::new(IconName::Check)
                        .with_size(theme::icon_md())
                        .text_color(theme::accent()),
                )
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu = false;
                this.dev.toggle();
                cx.notify();
            }))
            .into_any_element(),
    );

    let commands = s.menu_commands().into_iter().map(|c| {
        let id = c.id.clone();
        let icon = c.icon.as_deref().and_then(tone::icon);
        let key = c.key.as_deref().map(|k| {
            mono(k.to_string(), theme::text_faint())
                .flex_none()
                .text_size(theme::font(Family::Chrome, Role::Micro))
        });
        menu_row(format!("command-{}", c.id), icon, c.title.clone())
            .children(key)
            .on_click(cx.listener(move |this, _, _, cx| this.run_command(id.clone(), cx)))
            .into_any_element()
    });
    let commands: Vec<AnyElement> = commands.collect();

    let wishes = [
        (Wish::Edit, "code", "Edit code"),
        (Wish::Publish, "package", "Publish\u{2026}"),
        (Wish::Agent, "bot", "Ask an agent\u{2026}"),
    ];
    let wishes = wishes.into_iter().filter(|_| s.editable);
    let wishes = wishes.map(|(wish, icon, title)| {
        menu_row(format!("wish-{icon}"), tone::icon(icon), title)
            .on_click(cx.listener(move |this, _, _, cx| this.wish(wish, cx)))
            .into_any_element()
    });
    let wishes: Vec<AnyElement> = wishes.collect();

    let groups = [own, commands, wishes].into_iter();
    let groups = groups.filter(|rows| !rows.is_empty()).flat_map(|rows| {
        let rule = div()
            .h(px(1.))
            .flex_none()
            .my_1()
            .bg(theme::border())
            .into_any_element();
        std::iter::once(rule).chain(rows)
    });
    let list = crate::ui::kit::scroll_area(
        div()
            .id("command-menu")
            .absolute()
            .top(panels::row_height())
            .right(px(0.))
            .w(px(theme::scaled(280.)))
            .max_h(px(theme::scaled(420.)))
            .overflow_y_scroll()
            .occlude()
            .py_1()
            .bg(theme::surface_raised())
            .border_1()
            .border_color(theme::border())
            .shadow_lg()
            .child(head)
            .children(groups)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = false;
                cx.notify();
            })),
    );
    // As under each list of Kubiq, a click outside only closes. On its button it would open it again.
    deferred(div().absolute().inset_0().occlude().child(list))
        .priority(MENU_LAYER)
        .into_any_element()
}
