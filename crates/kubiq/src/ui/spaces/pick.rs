//! The picker: the dialog of Kubiq where the user selects a connection, a project, an agent or a file
//! for a space, or types a secret. It also asks for a yes before a step of a tool.
//!
//! The words are Kubiq's. A text of the author or of the script is a [`field`] with a label. The answer
//! goes to the host alone, which takes only an entry of the list that it sent.

use gpui::{
    AnyElement, App, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    PathPromptOptions, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, px,
};
use gpui_component::IconName;
use kubiq_proto::connectors::ProviderId;
use kubiq_spaces::proto::{FileSelect, PickAsk, PickWhat, Verb};

use crate::theme::{self, Family, Role};
use crate::ui::kit::{self, ghost_button, icon_button, mono, primary_button, section_label};
use crate::ui::spaces::code::{CloseDialog, DIALOG};
use crate::ui::spaces::view::{Phase, SpaceView};
use crate::ui::spaces::{setup, step};

/// The name of a provider for a person. A manifest has its slug.
fn provider_name(slug: &str) -> String {
    let known = serde_json::from_value::<ProviderId>(slug.into());
    known.map_or_else(|_| slug.to_string(), |p| p.label().to_string())
}

/// The permission that the dialog is about, and the word of its button.
fn heading(what: &PickWhat) -> (String, &'static str) {
    let (text, verb) = match what {
        PickWhat::Connection { provider } => {
            return (
                format!("Use a {} connection", provider_name(provider)),
                "Allow",
            );
        }
        PickWhat::Project => ("Use a project", "Allow"),
        PickWhat::Agent => ("Send texts to an agent", "Allow"),
        PickWhat::File { select, .. } => match select {
            FileSelect::File => ("Open a file", "Choose\u{2026}"),
            FileSelect::Files => ("Open files", "Choose\u{2026}"),
            FileSelect::Folder => ("Open a folder", "Choose\u{2026}"),
            FileSelect::Save => ("Save a file", "Choose\u{2026}"),
        },
        PickWhat::Secret { .. } => ("Store a secret", "Save"),
        PickWhat::Database => ("Use a database", "Allow"),
        PickWhat::Store => ("Use a store", "Allow"),
        PickWhat::Tab => ("Use a browser tab", "Allow"),
        PickWhat::Site { .. } => ("Use a site in the browser", "Allow"),
        PickWhat::SignIn { .. } => ("Sign in with your browser", "Open browser"),
        PickWhat::Setup { .. } => ("Start an agent", "Start"),
        PickWhat::Confirm { verb, .. } => match verb {
            Verb::Run => ("Run this step", "Run"),
            Verb::Apply => ("Apply this change", "Apply"),
        },
    };
    (text.into(), verb)
}

/// Why the list has nothing in it.
fn none(what: &PickWhat) -> String {
    match what {
        PickWhat::Connection { provider } => {
            let name = provider_name(provider);
            format!(
                "There is no {name} connection. Add one in Settings, Connectors, and then start this again."
            )
        }
        PickWhat::Project => "There is no project.".into(),
        PickWhat::Agent => "No agent runs in the allowed projects.".into(),
        PickWhat::Database => "There is no database that agents may use.".into(),
        PickWhat::Store => "There is no store that agents may use.".into(),
        PickWhat::Tab => "No tab is open in the browser of Kubiq.".into(),
        PickWhat::File { .. }
        | PickWhat::Secret { .. }
        | PickWhat::Site { .. }
        | PickWhat::SignIn { .. }
        | PickWhat::Setup { .. }
        | PickWhat::Confirm { .. } => String::new(),
    }
}

pub fn dialog(
    s: &SpaceView,
    window: &mut Window,
    cx: &mut Context<SpaceView>,
) -> Option<AnyElement> {
    let (_, ask) = s.pick.as_ref()?;
    let title = format!("{} requires permission:", s.name());
    let (permission, verb) = heading(&ask.what);
    let text = |text: String| {
        div()
            .text_size(theme::font(Family::Chrome, Role::Body))
            .text_color(theme::text())
            .child(text)
    };
    let mut body = div()
        .pt_3()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            text(permission)
                .text_size(theme::font(Family::Chrome, Role::Title))
                .font_weight(FontWeight::SEMIBOLD),
        )
        .child(text(match &ask.what {
            PickWhat::Confirm { title, .. } => title.clone(),
            _ => ask.gives.clone(),
        }));
    if let Some(reason) = &ask.reason {
        body = body.child(field("Reason", reason));
    }
    if let Some(trouble) = &s.trouble {
        body = body.child(text(trouble.clone()).text_color(theme::danger()));
    }
    let mut foot = None;
    let ready = match &ask.what {
        PickWhat::File { extensions, .. } => {
            if !extensions.is_empty() {
                let kinds = format!("File types: {}.", extensions.join(", "));
                body = body.child(kit::modal_note(&kinds));
            }
            true
        }
        PickWhat::Secret { name, label, .. } => {
            // The label is a text of the author, so it never stands as the words of Kubiq.
            if let Some(label) = label {
                body = body.child(field("Description", label));
            }
            body = body
                .child(kit::label_block(&format!("Value of `{name}`"), ""))
                .child(div().flex().child(kit::text_field(
                    "space-secret",
                    &s.secret,
                    kit::Width::Grow,
                    window,
                    cx,
                )));
            !s.secret.read(cx).value().is_empty()
        }
        // The title can be cut when the name of the space is long, so the origin stands here.
        PickWhat::Site { origin } | PickWhat::SignIn { origin, .. } => {
            body = body.child(field("Site", origin));
            true
        }
        PickWhat::Setup { start } => {
            body = body.child(setup::body(s, start, window, cx));
            foot = s
                .setup
                .as_ref()
                .and_then(|form| setup::summary(form, start));
            s.setup.as_ref().is_some_and(|form| form.ready(start))
        }
        PickWhat::Confirm { .. } => {
            if let Some(step) = &s.step {
                body = body.child(step::text(step, window, cx));
            }
            body = body.child(kit::modal_note(&ask.gives));
            true
        }
        what => {
            body = body.child(match ask.candidates.is_empty() {
                true => kit::modal_note(&none(what)).into_any_element(),
                false => list(s, ask, cx),
            });
            s.marked.is_some()
        }
    };
    let (space, gone, escaped) = (cx.entity(), cx.entity(), cx.entity());
    let cancel = cx.entity();
    let go = primary_button("space-pick-go", None, verb, move |_, window, cx| {
        if ready {
            confirm(&space, window, cx);
        }
    });
    if ask.what.keeps() && has_choice(ask) {
        body = body.child(remember(s, cx));
        // It counts for instructions that the user has not read, so this is always there.
        if matches!(&ask.what, PickWhat::Setup { .. }) {
            body = body.child(kit::modal_note(REMEMBER_SETUP));
        }
    }
    let long = matches!(&ask.what, PickWhat::Setup { .. } | PickWhat::Confirm { .. });
    if long {
        body = body.child(end_of_body(cx));
    }
    let more = long && (s.more_below || s.step.as_ref().is_some_and(|step| !step.seen()));
    let buttons = div()
        .flex()
        .items_center()
        .gap_2()
        .children(more.then(|| {
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::warning())
                .child("There is more below. Scroll to read it.")
        }))
        .child(div().flex_1())
        .child(ghost_button(
            "space-pick-cancel",
            None,
            "Cancel",
            move |_, window, cx| cancel.update(cx, |s, cx| s.choose(Vec::new(), window, cx)),
        ))
        .child(if ready { go } else { go.opacity(0.5) });
    // The summary does not scroll, so no choice is out of sight at the button.
    let footer = div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap_2()
        .children(foot)
        .child(buttons)
        .into_any_element();
    // A click in the body gives the keyboard to the dialog. Nothing in it takes Enter but the field
    // of a secret, after the user went into it.
    let width = match &ask.what {
        PickWhat::Confirm { .. } | PickWhat::Setup { .. } => theme::login_modal_width(),
        _ => theme::modal_width(),
    };
    // A click beside the dialog of a start can be one in a list that hangs out of it.
    let modal = match &ask.what {
        PickWhat::Setup { .. } => kit::modal_sized_pinned,
        _ => kit::modal_sized,
    };
    let modal = modal(
        "space-pick",
        theme::accent(),
        width,
        None,
        &title,
        None,
        body.track_focus(&s.picker).into_any_element(),
        footer,
        move |window: &mut Window, cx: &mut App| {
            gone.update(cx, |s, cx| s.choose(Vec::new(), window, cx))
        },
        window,
    );
    let dialog = div()
        .key_context(DIALOG)
        .on_action(move |_: &CloseDialog, window, cx| {
            escaped.update(cx, |s, cx| s.escape_pick(window, cx))
        })
        .child(modal);
    Some(dialog.into_any_element())
}

/// The last thing in the body. It notes if the end of the body is on screen.
fn end_of_body(cx: &mut Context<SpaceView>) -> impl IntoElement {
    let space = cx.entity().downgrade();
    canvas(
        move |bounds, window, cx| {
            let more = bounds.bottom() > window.content_mask().bounds.bottom() + px(1.);
            let space = space.clone();
            cx.defer(move |cx| {
                let _ = space.update(cx, |s, cx| {
                    if s.more_below != more {
                        s.more_below = more;
                        cx.notify();
                    }
                });
            });
        },
        |_, _, _, _| {},
    )
    .w_full()
    .h(px(1.))
}

const REMEMBER_SETUP: &str = "With this tick, later starts with other instructions open no dialog, \
                              for the same project, type, agent, harness, model and MCP servers in \
                              the request.";

/// Is there something that a yes gives?
fn has_choice(ask: &PickAsk) -> bool {
    matches!(&ask.what, PickWhat::Site { .. } | PickWhat::Setup { .. })
        || !ask.candidates.is_empty()
}

fn remember(s: &SpaceView, cx: &mut Context<SpaceView>) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(kit::check_box(
            "space-pick-keep",
            s.keep,
            cx.listener(|this, _, _, cx| {
                this.keep = !this.keep;
                cx.notify();
            }),
        ))
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text())
                .child("Remember"),
        )
        .child(kit::modal_note(match (s.keep, &s.setup) {
            (true, _) => "",
            (false, Some(_)) => "Otherwise valid for this start only.",
            (false, None) => "Otherwise valid until the space closes.",
        }))
}

/// A text that is not from Kubiq, in a block of its own under its label.
pub fn field(label: &str, words: &str) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(section_label(label))
        .child(
            div()
                .p_2()
                .bg(theme::pane_bg())
                .border_1()
                .border_color(theme::border())
                .child(kit::modal_note(words)),
        )
}

/// The candidates. A click marks one, and the button gives it.
fn list(s: &SpaceView, ask: &PickAsk, cx: &mut Context<SpaceView>) -> AnyElement {
    let rows = ask.candidates.iter().enumerate().map(|(ix, one)| {
        let marked = s.marked.as_ref() == Some(&one.id);
        let id = one.id.clone();
        div()
            .id(("space-pick-row", ix))
            .px_3()
            .py_1p5()
            .flex()
            .flex_col()
            .cursor_pointer()
            .border_l(px(theme::accent_edge()))
            .border_color(match marked {
                true => theme::accent(),
                false => theme::surface(),
            })
            .bg(match marked {
                true => theme::hover(),
                false => theme::surface(),
            })
            .hover(|this| this.bg(theme::hover()))
            .child(
                div()
                    .truncate()
                    .text_size(theme::font(Family::Chrome, Role::Body))
                    .text_color(theme::text())
                    .font_weight(match marked {
                        true => FontWeight::SEMIBOLD,
                        false => FontWeight::NORMAL,
                    })
                    .child(one.label.clone()),
            )
            .children((!one.detail.is_empty()).then(|| {
                mono(one.detail.clone(), theme::text_muted())
                    .truncate()
                    .text_size(theme::font(Family::Chrome, Role::Meta))
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.marked = Some(id.clone());
                cx.notify();
            }))
    });
    let rows: Vec<_> = rows.collect();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(rows)
        .into_any_element()
}

/// The button of the dialog. For a file it opens the dialog of the system, and only a person can
/// press it, so a script cannot open one dialog of the system after the other.
pub fn confirm(space: &Entity<SpaceView>, window: &mut Window, cx: &mut App) {
    let this = space.read(cx);
    let Some((pick, ask)) = &this.pick else {
        return;
    };
    // A script chooses when its dialog comes, so it can put it under a click of the user. A card of
    // permissions is over the dialog.
    if this.just_asked(cx) || this.phase == Phase::Consent {
        return;
    }
    let (pick, marked) = (*pick, this.marked.clone());
    let (select, name) = match &ask.what {
        PickWhat::Secret { .. } => {
            return space.update(cx, |s, cx| s.answer_secret(window, cx));
        }
        PickWhat::File { select, name, .. } => (*select, name.clone()),
        PickWhat::Site { .. } | PickWhat::Confirm { .. } => {
            return space.update(cx, |s, cx| s.choose(vec!["yes".into()], window, cx));
        }
        PickWhat::SignIn { url, .. } => {
            let url = url.0.clone();
            // The host checked the address. The browser gets nothing else than a web page here.
            if url.starts_with("https://") || url.starts_with("http://") {
                cx.open_url(&url);
            }
            return space.update(cx, |s, cx| s.choose(vec!["yes".into()], window, cx));
        }
        PickWhat::Setup { .. } => return space.update(cx, |s, cx| s.answer_setup(window, cx)),
        // Nothing is selected yet, and an answer with nothing is a cancel.
        _ => {
            if let Some(one) = marked {
                space.update(cx, |s, cx| s.choose(vec![one], window, cx));
            }
            return;
        }
    };
    let (one, many) = match select {
        FileSelect::Save => {
            let home = std::env::home_dir().unwrap_or_default();
            (Some(cx.prompt_for_new_path(&home, name.as_deref())), None)
        }
        _ => {
            let options = PathPromptOptions {
                files: select != FileSelect::Folder,
                directories: select == FileSelect::Folder,
                multiple: select == FileSelect::Files,
                prompt: Some("Choose".into()),
            };
            (None, Some(cx.prompt_for_paths(options)))
        }
    };
    let space = space.downgrade();
    window
        .spawn(cx, async move |cx| {
            let paths = match (one, many) {
                (Some(one), _) => one.await.ok().map(|r| r.map(|p| p.map(|p| vec![p]))),
                (_, Some(many)) => many.await.ok(),
                _ => None,
            };
            let _ = space.update_in(cx, |s, window, cx| {
                // The dialog can have closed, or be another one by now.
                if s.pick.as_ref().is_none_or(|(open, _)| *open != pick) {
                    return;
                }
                match paths {
                    Some(Ok(Some(paths))) => {
                        let paths = paths.iter().map(|p| p.to_string_lossy().into_owned());
                        s.choose(paths.collect(), window, cx);
                    }
                    // The dialog of Kubiq stays, so the user can try again or cancel.
                    Some(Ok(None)) | None => {}
                    Some(Err(error)) => {
                        s.trouble = Some(format!("The file dialog did not open: {error}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
}

/// What the user selected for the space before and the secrets that it has, in the card of the
/// permissions.
pub fn held(s: &SpaceView, cx: &mut Context<SpaceView>) -> Option<AnyElement> {
    if s.selected.is_empty() {
        return None;
    }
    let rows = s.selected.iter().enumerate().map(|(ix, held)| {
        let key = held.key.clone();
        let mut detail = held.kind.clone();
        if held.until_close {
            detail.push_str(" \u{b7} until the space closes");
        }
        if !held.detail.is_empty() {
            detail.push_str(&format!(" \u{b7} {}", held.detail));
        }
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_1p5()
            .bg(theme::surface())
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::font(Family::Chrome, Role::Body))
                            .text_color(theme::text())
                            .child(held.label.clone()),
                    )
                    .child(
                        mono(detail, theme::text_faint())
                            .truncate()
                            .text_size(theme::font(Family::Chrome, Role::Micro)),
                    ),
            )
            .child(icon_button(
                SharedString::from(format!("space-unpick-{ix}")),
                IconName::Close,
                "Remove",
                false,
                cx.listener(move |this, _, _, cx| this.unpick(key.clone(), cx)),
            ))
    });
    let rows: Vec<_> = rows.collect();
    Some(
        div()
            .pt_3()
            .flex()
            .flex_col()
            .gap_1()
            .child(section_label("Access given"))
            .children(rows)
            .into_any_element(),
    )
}
