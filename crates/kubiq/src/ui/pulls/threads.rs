//! A thread of a pull request, and the code that a text names.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Entity, InteractiveElement as _, IntoElement, ParentElement,
    StatefulInteractiveElement as _, Styled, div, px,
};
use kubiq_proto::providers::{
    Action, BodyFormat, DraftAt, PullDetail, PullRef, PullWrite, Right, Side, Thread,
};

use crate::app::AppState;
use crate::state::items::age;
use crate::state::pulls::{PullView, code_refs, threads_open_first};
use crate::theme::{self, Family, Role};
use crate::ui::items::body::body as written;
use crate::ui::items::parts::{click, faint, globe, person, state_mark};
use crate::ui::kit::{ghost_button_if, mono};
use crate::ui::{eid, eid2};

pub fn all(
    app: &AppState,
    at: &PullRef,
    held: &PullView,
    detail: &PullDetail,
    view: &Entity<AppState>,
) -> AnyElement {
    list(app, at, held, detail, threads_open_first(detail), view)
}

fn list(
    app: &AppState,
    at: &PullRef,
    held: &PullView,
    detail: &PullDetail,
    threads: Vec<&Thread>,
    view: &Entity<AppState>,
) -> AnyElement {
    if threads.is_empty() {
        return faint("No thread yet.").into_any_element();
    }
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .children(
            threads
                .into_iter()
                .map(|one| thread(app, at, held, detail, one, true, view)),
        )
        .into_any_element()
}

/// The place in the code as a button: it goes to the line in the changes. The globe opens the file
/// at the provider, for a line that is not in them.
pub fn place(
    app: &AppState,
    id: &str,
    at: &PullRef,
    detail: Option<&PullDetail>,
    (path, line, side): (&str, u32, Side),
    view: &Entity<AppState>,
) -> AnyElement {
    let (to, file) = (at.clone(), path.to_string());
    let whole = format!("{path}:{line}");
    let label = format!("{}:{line}", path.rsplit('/').next().unwrap_or(path));
    let url = detail
        .and_then(|detail| detail.files.iter().find(|held| held.path == path))
        .map(|held| held.url.clone())
        .filter(|url| !url.is_empty())
        // A file that did not change has no address of its own, and the pull request has one.
        .or(detail.map(|detail| detail.row.url.clone()))
        .unwrap_or_default();
    let tip = gpui::SharedString::from(format!("Show {whole} in the changes"));
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(22.))
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .child(
            div()
                .id(eid2("pull-place", id, &whole))
                .px_1p5()
                .cursor_pointer()
                .hover(|this| this.bg(theme::hover()))
                .child(
                    mono(label, theme::accent()).text_size(theme::font(Family::Chrome, Role::Meta)),
                )
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                })
                .on_click(click(view, move |this, _, cx| {
                    this.follow_code(&to, &file, line, side, cx)
                })),
        )
        .children(globe(
            app,
            &format!("place-{id}-{whole}"),
            path,
            &url,
            at.provider,
        ))
        .into_any_element()
}

/// The code that a text names, one button each, under the text.
pub fn references(
    app: &AppState,
    id: &str,
    at: &PullRef,
    detail: Option<&PullDetail>,
    text: &str,
    view: &Entity<AppState>,
) -> Option<AnyElement> {
    let found = code_refs(text);
    (!found.is_empty()).then(|| {
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .children(
                found
                    .iter()
                    .map(|one| place(app, id, at, detail, (&one.path, one.line, Side::New), view)),
            )
            .into_any_element()
    })
}

/// One thread. `placed` draws its line of code, which the Files page does not need.
pub fn thread(
    app: &AppState,
    at: &PullRef,
    held: &PullView,
    detail: &PullDetail,
    thread: &Thread,
    placed: bool,
    view: &Entity<AppState>,
) -> AnyElement {
    let now = chrono::Utc::now();
    let id = format!("{placed}-{}", thread.id);
    let author = thread.comments.first().map(|one| &one.author);
    let busy = app.pull_saving(at, &thread.id);
    let resolve = held.rights.of(Action::Resolve);
    let reply = held.rights.of(Action::Thread);
    let (to, tid, resolved) = (at.clone(), thread.id.clone(), thread.resolved);
    let (draft, replied) = (at.clone(), thread.id.clone());
    let off = match resolve {
        Right::Denied(why) => Some(why.clone()),
        _ if busy => Some("It is on its way".to_string()),
        _ => None,
    };
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w_full()
        .min_w(px(0.))
        .gap_2()
        .p_3()
        .bg(theme::surface())
        .border_1()
        .border_color(theme::border())
        .when(resolved, |this| this.opacity(0.7))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .children(author.map(|one| person(one, true)))
                .children(
                    thread
                        .comments
                        .first()
                        .map(|one| faint(age(one.created_at, now))),
                )
                .children(thread.at.as_ref().filter(|_| placed).map(|held| {
                    place(
                        app,
                        &id,
                        at,
                        Some(detail),
                        (&held.path, held.line, held.side),
                        view,
                    )
                }))
                .child(div().flex_1())
                .child(if resolved {
                    state_mark("Resolved", theme::success())
                } else {
                    state_mark("Open", theme::warning())
                })
                .children(globe(
                    app,
                    &format!("thread-{id}"),
                    "the thread",
                    &thread.url,
                    at.provider,
                )),
        )
        .children(thread.comments.iter().enumerate().map(|(ix, one)| {
            div()
                .flex()
                .flex_col()
                .flex_none()
                .min_w(px(0.))
                .gap_1()
                .children((ix > 0).then(|| {
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(person(&one.author, true))
                        .child(faint(age(one.created_at, now)))
                }))
                .child(written(
                    eid2("pull-comment", &id, ix),
                    &one.text,
                    BodyFormat::Markdown,
                    view,
                ))
                .children(references(
                    app,
                    &format!("{id}-{ix}"),
                    at,
                    Some(detail),
                    &one.text,
                    view,
                ))
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .children((reply.drawn() && !resolved).then(|| {
                    ghost_button_if(
                        eid("pull-reply", &id),
                        None,
                        "Reply in the draft",
                        reply.usable(),
                        match reply {
                            Right::Denied(why) => why.clone(),
                            _ => String::new(),
                        },
                        click(view, move |this, window, cx| {
                            this.open_pull_tab(draft.clone(), cx);
                            this.add_entry(&draft, DraftAt::Thread(replied.clone()), window, cx);
                        }),
                    )
                }))
                .children(
                    (resolve.drawn() && thread.resolvable && !resolved).then(|| {
                        ghost_button_if(
                            eid("pull-resolve", &id),
                            None,
                            "Resolve",
                            off.is_none(),
                            off.clone().unwrap_or_default(),
                            click(view, move |this, _, cx| {
                                let write = PullWrite::Resolve {
                                    thread: tid.clone(),
                                    resolved: true,
                                };
                                this.write_pull(to.clone(), write, cx)
                            }),
                        )
                    }),
                ),
        )
        .into_any_element()
}
