//! The pull requests of the Tasks mode.
//!
//! | File | What it draws |
//! |---|---|
//! | this one | the tab of one pull request: its header and its pages |
//! | `list` | the *Pull requests* tab |
//! | `overview` | the text, the linked items, the checks, the reviewers and the merge |
//! | `files` | the changes, with each thread under its line |
//! | `threads` | a thread, a code reference and the pages of both |
//! | `draft` | the review draft on the right |

pub mod draft;
mod files;
pub mod list;
pub mod overview;
mod threads;

use gpui::{
    AnyElement, Context, Entity, IntoElement, ParentElement, SharedString, Styled, div, px,
};
use gpui_component::IconName;
use kubiq_proto::providers::{Action, PullDetail, PullRef, PullRow, PullState};

use super::items::parts::{
    avatar, chip, click, faint, muted, named_key, provider_link, state_mark, strong,
};
use super::items::scroll;
use crate::app::AppState;
use crate::state::pulls::{CheckedOut, MOVED, PullPage, PullView, open_threads};
use crate::state::settings::Status as Tone;
use crate::theme::{self, Family, Role};
use crate::ui::empty::empty_page;
use crate::ui::indexed;
use crate::ui::kit::{
    Tab, ghost_button_if, loading, primary_button, primary_button_if, secondary_button,
    status_line, tab_strip,
};

/// The tab of one pull request.
pub fn tab(app: &AppState, at: &PullRef, cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    let (held, detail) = match opened(app, at) {
        Ok(opened) => opened,
        Err(page) => return page,
    };
    let labels = PullPage::ALL
        .iter()
        .map(|page| Tab::new(page.label(detail)))
        .collect();
    let active = PullPage::ALL
        .iter()
        .position(|page| *page == held.page)
        .unwrap_or(0);
    let to = at.clone();
    let pages = tab_strip(
        "pull-pages",
        labels,
        active,
        indexed(&view, move |this, page, _, cx| {
            this.show_pull_page(&to, PullPage::ALL[page], cx)
        }),
        None,
        None,
    );
    let body = match held.page {
        PullPage::Overview => scroll("pull-overview")
            .p_3()
            .child(overview::body(app, at, held, detail, false, cx))
            .into_any_element(),
        PullPage::Files => files::render(at, held, cx),
        PullPage::Threads => scroll("pull-threads")
            .p_3()
            .gap_2()
            .child(threads::all(app, at, held, detail, &view))
            .into_any_element(),
        PullPage::Checks => scroll("pull-checks")
            .px_3()
            .child(overview::checks(app, at, held, detail, &view))
            .into_any_element(),
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .min_h(px(0.))
        .bg(theme::app_bg())
        .child(
            div()
                .p_3()
                .flex_none()
                .child(header(app, at, held, detail, false, &view)),
        )
        .children(troubles(at, held, detail, &view))
        .child(pages)
        .child(body)
        .into_any_element()
}

/// The pull request, when it was read. Otherwise the page that says so.
fn opened<'a>(
    app: &'a AppState,
    at: &PullRef,
) -> Result<(&'a PullView, &'a PullDetail), AnyElement> {
    let held = app.pulls.views.get(at);
    if let Some(held) = held {
        if let Some(detail) = &held.detail {
            return Ok((held, detail));
        }
        if let Some(why) = &held.trouble {
            return Err(empty_page(
                "The pull request was not read",
                &why.to_string(),
                IconName::TriangleAlert,
                None,
            )
            .into_any_element());
        }
    }
    Err(div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(loading(
            "pull-loading",
            Some("Reading the pull request\u{2026}"),
        ))
        .into_any_element())
}

/// What could not be read, and why the page can be old.
fn troubles(
    at: &PullRef,
    held: &PullView,
    detail: &PullDetail,
    view: &Entity<AppState>,
) -> Option<AnyElement> {
    let conflict = held.conflict.as_deref();
    let said = held.moved.then_some(MOVED).or(conflict);
    let moved = said.map(|said| {
        let to = at.clone();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(status_line(Tone::Error, said))
                    .child(secondary_button(
                        "pull-reload",
                        None,
                        "Reload",
                        click(view, move |this, _, cx| this.reload_pull(to.clone(), cx)),
                    )),
            )
            .children(
                conflict
                    .filter(|_| held.moved)
                    .map(|why| faint(why.to_string())),
            )
            .into_any_element()
    });
    let mut lines: Vec<AnyElement> = held
        .trouble
        .iter()
        .map(|why| status_line(Tone::Warning, &format!("This can be old: {why}")))
        .collect();
    lines.extend(moved);
    lines.extend(
        detail
            .missing
            .iter()
            .map(|line| status_line(Tone::Warning, line)),
    );
    (!lines.is_empty()).then(|| {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .px_3()
            .pb_2()
            .children(lines)
            .into_any_element()
    })
}

/// *Draft*, *Open*, *Merged* or *Closed*.
fn state_word(row: &PullRow) -> gpui::Div {
    match row.state {
        PullState::Open if row.draft => chip("Draft", theme::text_muted()),
        PullState::Open => state_mark("Open", theme::info()),
        PullState::Merged => state_mark("Merged", theme::success()),
        PullState::Closed => state_mark("Closed", theme::danger()),
    }
}

/// The key, who wants to merge what, the title, and what can be done with it. `aside` is the
/// overview beside the list, which leads to the tab.
fn header(
    app: &AppState,
    at: &PullRef,
    held: &PullView,
    detail: &PullDetail,
    aside: bool,
    view: &Entity<AppState>,
) -> AnyElement {
    let row = &detail.row;
    let wants = if row.author.me {
        "want to merge"
    } else {
        "wants to merge"
    };
    let author = if row.author.me {
        "You".to_string()
    } else {
        row.author.name.clone()
    };
    let busy = app.checking_out(at);
    let (out, threads, review) = (at.clone(), at.clone(), at.clone());
    let reviewing = app.pulls.reviewing.contains(at);
    let mut actions = div().flex().flex_wrap().items_center().gap_1();
    if aside {
        let to = at.clone();
        actions = actions.child(primary_button(
            "pull-as-tab",
            None,
            "Open as a tab",
            click(view, move |this, _, cx| this.open_pull_tab(to.clone(), cx)),
        ));
    }
    if row.state == PullState::Open && !aside {
        actions = actions.child(ghost_button_if(
            "pull-check-out",
            None,
            if busy {
                "Checking out\u{2026}"
            } else {
                "Check out"
            },
            !busy,
            "The head is on its way to a workspace",
            click(view, move |this, _, cx| {
                this.check_out(out.clone(), CheckedOut::Go, cx)
            }),
        ));
        if row.author.me && open_threads(detail) > 0 {
            actions = actions.child(primary_button_if(
                "pull-address",
                Some(IconName::Bot),
                "Address the threads",
                !busy,
                "The head is on its way to a workspace",
                click(view, move |this, _, cx| {
                    this.check_out(threads.clone(), CheckedOut::Threads, cx)
                }),
            ));
        }
        let may_review =
            held.rights.of(Action::Vote).drawn() || held.rights.of(Action::Thread).drawn();
        if !row.author.me && may_review {
            let toggle = click(view, move |this, _, cx| {
                if this.pulls.reviewing.contains(&review) {
                    this.leave_review(&review, cx);
                } else {
                    this.open_pull_tab(review.clone(), cx);
                    this.check_out(review.clone(), CheckedOut::Review, cx);
                }
            });
            actions = actions.child(if reviewing {
                secondary_button("pull-review", None, "Reviewing", toggle)
            } else {
                primary_button("pull-review", None, "Review", toggle)
            });
        }
    }
    let binding = app.binding(at.provider);
    let key = named_key(
        binding,
        binding.map(|held| held.title().to_string()),
        row.key.clone(),
    );
    let title = strong(row.title.clone())
        .text_size(theme::font(Family::Chrome, Role::Title))
        .flex_1()
        .min_w(px(200.));
    let root = div().flex().flex_col().flex_none().gap_2().min_w(px(0.));
    if aside {
        return root
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(key)
                    .children((row.draft || row.state != PullState::Open).then(|| state_word(row)))
                    .child(div().flex_1())
                    .child(actions),
            )
            .child(title.flex_none())
            .into_any_element();
    }
    root.child(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(key)
            .child(state_word(row))
            .child(avatar(&row.author))
            .child(muted(format!("{author} {wants}")))
            .child(branch(&row.source))
            .child(muted("into"))
            .child(branch(&row.target))
            .child(muted(format!("\u{b7} {}", row.repo_name))),
    )
    .child(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(title)
            .child(actions)
            .children(provider_link(app, "pull", &row.url, at.provider)),
    )
    .into_any_element()
}

fn branch(name: &str) -> gpui::Div {
    div().child(
        crate::ui::kit::mono(SharedString::from(name.to_string()), theme::text_muted())
            .text_size(theme::font(Family::Chrome, Role::Meta)),
    )
}
