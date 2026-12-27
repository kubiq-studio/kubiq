//! The picker: the dialog of Kubiq where the user selects a connection, a project, an agent or a file
//! for a space, or types a secret. It also asks for a yes before a step of a tool.
//!
//! The words are Kubiq's. What the script says stands apart and under its name. The answer goes to
//! the host alone, which takes only an entry of the list that it sent.

use gpui::{
    AnyElement, App, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    PathPromptOptions, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::IconName;
use kubiq_proto::connectors::ProviderId;
use kubiq_spaces::proto::{FileSelect, PickAsk, PickWhat, Verb};

use crate::theme::{self, Family, Role};
use crate::ui::kit::{self, ghost_button, icon_button, mono, primary_button, section_label};
use crate::ui::spaces::code::{CloseDialog, DIALOG};
use crate::ui::spaces::view::SpaceView;
use crate::ui::spaces::{setup, step};

/// The name of a provider for a person. A manifest has its slug.
fn provider_name(slug: &str) -> String {
    let known = serde_json::from_value::<ProviderId>(slug.into());
    known.map_or_else(|_| slug.to_string(), |p| p.label().to_string())
}

/// What the dialog asks, and the word of its button.
fn asks(name: &str, what: &PickWhat) -> (String, &'static str) {
    match what {
        PickWhat::Connection { provider } => (
            format!("{name} asks for a {} connection", provider_name(provider)),
            "Give access",
        ),
        PickWhat::Project => (format!("{name} asks for a project"), "Give access"),
        PickWhat::Agent => (format!("{name} asks for an agent"), "Give access"),
        PickWhat::File { select, .. } => match select {
            FileSelect::File => (format!("{name} asks for a file"), "Choose\u{2026}"),
            FileSelect::Files => (format!("{name} asks for files"), "Choose\u{2026}"),
            FileSelect::Folder => (format!("{name} asks for a folder"), "Choose\u{2026}"),
            FileSelect::Save => (
                format!("{name} asks where to save a file"),
                "Choose\u{2026}",
            ),
        },
        PickWhat::Secret { .. } => (format!("{name} asks for a secret"), "Save"),
        PickWhat::Database => (format!("{name} asks for a database"), "Give access"),
        PickWhat::Store => (format!("{name} asks for a store"), "Give access"),
        PickWhat::Tab => (format!("{name} asks for a browser tab"), "Give access"),
        PickWhat::Site { .. } => (format!("{name} wants to use a site"), "Give access"),
        PickWhat::Setup { .. } => (format!("{name} wants to start an agent"), "Start"),
        PickWhat::Confirm { verb, .. } => match verb {
            Verb::Run => (format!("{name} wants to run something"), "Run"),
            Verb::Apply => (format!("{name} wants to change something"), "Apply"),
        },
    }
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
        PickWhat::Agent => "No agent runs in the projects that this space sees.".into(),
        PickWhat::Database => "There is no database that agents may use.".into(),
        PickWhat::Store => "There is no store that agents may use.".into(),
        PickWhat::Tab => "No tab is open in the browser of Kubiq.".into(),
        PickWhat::File { .. }
        | PickWhat::Secret { .. }
        | PickWhat::Site { .. }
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
    let (title, verb) = asks(&s.name(), &ask.what);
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
        .child(text(match &ask.what {
            PickWhat::Confirm { title, .. } => title.clone(),
            PickWhat::Site { .. } => "In the browser of Kubiq, it wants to use this site:".into(),
            _ => ask.gives.clone(),
        }));
    if let Some(reason) = &ask.reason {
        body = body.child(says("The space says", reason));
    }
    let ready = match &ask.what {
        PickWhat::File { extensions, .. } => {
            if !extensions.is_empty() {
                let kinds = format!("It expects: {}.", extensions.join(", "));
                body = body.child(kit::modal_note(&kinds));
            }
            true
        }
        PickWhat::Secret { name, label, .. } => {
            // The label is a text of the author, so it never stands as the words of Kubiq.
            if let Some(label) = label {
                body = body.child(says("The space calls it", label));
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
        PickWhat::Site { origin } => {
            let site = mono(format!("\u{201c}{origin}\u{201d}"), theme::text());
            body = body.child(site).child(text(ask.gives.clone()));
            true
        }
        PickWhat::Setup { start } => {
            body = body.child(setup::body(s, start, window, cx));
            false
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
    if ask.what.keeps() && !matches!(&ask.what, PickWhat::Setup { .. }) && has_choice(ask) {
        body = body.child(remember(s, cx));
    }
    let more = s.step.as_ref().is_some_and(|step| !step.seen());
    let footer = div()
        .flex_1()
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
        .child(if ready { go } else { go.opacity(0.5) })
        .into_any_element();
    // A click in the body gives the keyboard to the dialog. Nothing in it takes Enter but the field
    // of a secret, after the user went into it.
    let width = match &ask.what {
        PickWhat::Confirm { .. } | PickWhat::Setup { .. } => theme::login_modal_width(),
        _ => theme::modal_width(),
    };
    let modal = kit::modal_sized(
        "space-pick",
        theme::accent(),
        width,
        None,
        &title,
        None,
        body.track_focus(&s.picker).into_any_element(),
        footer,
        move |window, cx| gone.update(cx, |s, cx| s.choose(Vec::new(), window, cx)),
        window,
    );
    let dialog = div()
        .key_context(DIALOG)
        .on_action(move |_: &CloseDialog, window, cx| {
            escaped.update(cx, |s, cx| s.choose(Vec::new(), window, cx))
        })
        .child(modal);
    Some(dialog.into_any_element())
}

/// Is there something that a yes gives?
fn has_choice(ask: &PickAsk) -> bool {
    matches!(&ask.what, PickWhat::Site { .. }) || !ask.candidates.is_empty()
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
                .child("Remember for this space"),
        )
        .child(kit::modal_note(match s.keep {
            true => "",
            false => "Else it holds until the space closes.",
        }))
}

/// Words of the author or of the script, in quotes and under a line that says whose they are.
fn says(whose: &str, words: &str) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(section_label(whose))
        .child(kit::modal_note(&format!("\u{201c}{words}\u{201d}")))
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
    // A script chooses when its dialog comes, so it can put it under a click of the user.
    if this.just_asked(cx) {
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
        _ => {
            let chosen = marked.into_iter().collect();
            return space.update(cx, |s, cx| s.choose(chosen, window, cx));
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
                        let text = format!("The file dialog did not open: {error}");
                        s.toast(kubiq_spaces::canvas::Tone::Danger, text, None, cx);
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
            detail.push_str(" \u{b7} until it closes");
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
            .child(section_label("What you gave this space"))
            .children(rows)
            .into_any_element(),
    )
}
