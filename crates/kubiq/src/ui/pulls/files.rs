//! The changes of a pull request, one list over every file. A thread stands under its line.
//!
//! The rows are drawn as they come on screen, with the look of the diff viewer.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement as _, Styled, Window, div, list, px,
};
use gpui_component::IconName;
use kubiq_proto::providers::{Action, Anchor, DraftAt, PullRef, Side};

use super::threads::thread;
use crate::app::AppState;
use crate::state::pulls::{FileRow, PullView};
use crate::theme::{self, Family, Role};
use crate::ui::eid;
use crate::ui::empty::empty_page;
use crate::ui::items::parts::{click, faint, globe};
use crate::ui::kit::mono;
use crate::ui::viewer::diff::{patch_row, patch_width};

pub fn render(at: &PullRef, held: &PullView, cx: &mut Context<AppState>) -> AnyElement {
    if held.rows.is_empty() {
        return empty_page(
            "No changed file",
            "The project provider sent no file for this pull request.",
            IconName::File,
            None,
        )
        .into_any_element();
    }
    let view = cx.entity();
    let at = at.clone();
    // A line fills the page, and a page that holds a longer one scrolls. The page is measured when
    // it is drawn, so the first frame asks for one more.
    let page = f32::from(held.list.viewport_bounds().size.width);
    let width = patch_width(held.widest).max(page);
    let rows = held.rows.clone();
    // The bar stays at the panel's edge while the patch moves sideways under it.
    div()
        .relative()
        .pr(crate::ui::kit::list_gutter(&held.list, cx))
        .flex()
        .flex_1()
        .min_h(px(0.))
        .min_w(px(0.))
        .child(
            div()
                .id("pull-files")
                .flex()
                .flex_1()
                .min_h(px(0.))
                .min_w(px(0.))
                .overflow_x_scroll()
                .child(
                    div().h_full().min_w_full().w(px(width)).flex().child(
                        list(held.list.clone(), move |ix, window, cx| {
                            if page == 0. {
                                window.request_animation_frame();
                            }
                            let Some(row) = rows.get(ix) else {
                                return div().into_any_element();
                            };
                            draw(row, ix, &at, width, &view, window, cx)
                        })
                        .size_full(),
                    ),
                ),
        )
        .child(crate::ui::kit::list_scrollbar("pull-files-bar", &held.list))
        .into_any_element()
}

fn draw(
    row: &FileRow,
    ix: usize,
    at: &PullRef,
    width: f32,
    view: &Entity<AppState>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let app = view.read(cx);
    let Some(held) = app.pulls.views.get(at) else {
        return div().into_any_element();
    };
    let Some(detail) = &held.detail else {
        return div().into_any_element();
    };
    match row {
        FileRow::File(file) => {
            let Some(file) = detail.files.get(*file) else {
                return div().into_any_element();
            };
            let name = match &file.old_path {
                Some(old) if *old != file.path => format!("{old} \u{2192} {}", file.path),
                _ => file.path.clone(),
            };
            let threads = detail
                .threads
                .iter()
                .filter(|one| one.at.as_ref().is_some_and(|held| held.path == file.path))
                .count();
            let threads = match threads {
                0 => None,
                1 => Some("1 thread".to_string()),
                n => Some(format!("{n} threads")),
            };
            div()
                .flex()
                .items_center()
                .gap_2()
                .w(px(width))
                .px_3()
                .min_h(px(32.))
                .bg(theme::surface_raised())
                .child(
                    mono(name, theme::text()).text_size(theme::font(Family::Chrome, Role::Label)),
                )
                .child(
                    mono(format!("+{}", file.additions), theme::success())
                        .text_size(theme::font(Family::Chrome, Role::Meta)),
                )
                .child(
                    mono(format!("\u{2212}{}", file.deletions), theme::danger())
                        .text_size(theme::font(Family::Chrome, Role::Meta)),
                )
                .child(div().flex_1())
                .children(threads.map(faint))
                .children(globe(app, "pull-file", &file.path, &file.url, at.provider))
                .into_any_element()
        }
        FileRow::NoPatch(_) => faint("No diff: a binary file, or one that is too large.")
            .p_2()
            .into_any_element(),
        FileRow::Thread(one) => {
            let Some(one) = detail.threads.get(*one) else {
                return div().into_any_element();
            };
            // The thread is as wide as the window lets it, not as the longest line of code.
            let room = (f32::from(window.viewport_size().width) * 0.6).clamp(320., 760.);
            div()
                .pl(px(96.))
                .py_2()
                .child(
                    div()
                        .w(px(room))
                        .child(thread(app, at, held, detail, one, false, view)),
                )
                .into_any_element()
        }
        FileRow::Line {
            file,
            old,
            new,
            mark,
            text,
        } => {
            let line = patch_row(*mark, *old, *new, SharedString::from(text.clone()), width);
            let lit = held.lit == Some(ix);
            // A line of a pull request takes a comment, which goes to the draft.
            let place = match (new, old) {
                (Some(line), _) => Some((Side::New, *line)),
                (None, Some(line)) => Some((Side::Old, *line)),
                _ => None,
            }
            .filter(|_| held.rights.of(Action::Thread).usable())
            .zip(detail.files.get(*file));
            let root = div().id(eid("pull-line", ix)).when(lit, |this| {
                this.border_l(px(theme::accent_edge()))
                    .border_color(theme::accent())
            });
            let Some(((side, line_no), file)) = place else {
                return root.child(line).into_any_element();
            };
            let to = at.clone();
            let anchor = Anchor {
                path: file.path.clone(),
                side,
                line: line_no,
            };
            root.child(line)
                .cursor_pointer()
                .hover(|this| this.opacity(0.85))
                .tooltip(|window, cx| {
                    gpui_component::tooltip::Tooltip::new("Comment on this line in the draft")
                        .build(window, cx)
                })
                .on_click(click(view, move |this, window, cx| {
                    this.add_entry(&to, DraftAt::Line(anchor.clone()), window, cx)
                }))
                .into_any_element()
        }
    }
}
