//! The bottom strip: which file is open and where the caret is — or,
//! on the agents screen, how the columns are filled and what is on the bench, or, on the board,
//! how much work there is and where it has got to.
//!
//! It reports facts, never intentions, and an absent fact is drawn as absent. It reports on
//! whatever is on screen, which is why the rail mode picks which set of facts it has: a caret in a
//! screen with no buffer is not a fact. A project in a repository prints its branch; a project
//! that is not one prints nothing git-related.

use gpui::{
    Anchor, AnyElement, App, Context, Focusable, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use kubiq_proto::git::{AHEAD_BEHIND_CAP, GitCounts, GitOperation};
use kubiq_proto::work::Bucket;

use gpui_component::Icon;

use crate::app::AppState;
use crate::state::dock::PanelKind;
use crate::state::editor::ViewerKind;
use crate::state::items::{WorkTab, age};
use crate::state::navigator::subsequence;
use crate::state::ui_id;
use crate::state::vim::VimMode;
use crate::state::{MenuId, RailMode};
use crate::theme;
use crate::ui::board::status_colour;
use crate::ui::ident::Identified as _;
use crate::ui::kit::{KubiqIcon, Picker, PickerStyle, icon_button, mono};
use crate::ui::work::bucket_colour;
use crate::ui::{handler, indexed, size};
use crate::version;

/// The bundle version, at the left edge of the strip's right-justified half. Fixed at build time
/// by `_devops/scripts/bundle-version.sh` — see `crate::version`. Elided rather than wrapped or
/// dropped, the way every other value in this strip is, so it never grows the strip; the full
/// string is the tooltip.
fn version_label() -> impl IntoElement {
    mono(version::short(), theme::text_faint())
        .id("bundle-version")
        .tooltip(|window, cx| {
            gpui_component::tooltip::Tooltip::new(version::FULL).build(window, cx)
        })
}

/// The attribution just after the version. The heart never gives up its room — the words around
/// it do, clipping away first when the strip runs out of space, so a narrow window still shows
/// the heart and the full line stays one hover away.
fn made_with_love() -> impl IntoElement {
    div()
        .id("made-with-love")
        .flex()
        .items_center()
        .min_w(px(0.))
        .child(
            div()
                .min_w(px(0.))
                .overflow_hidden()
                .child(mono("Made with ", theme::text_faint())),
        )
        .child(mono("\u{2665}", theme::danger()))
        .child(
            div()
                .min_w(px(0.))
                .overflow_hidden()
                .child(mono(" in Turin", theme::text_faint())),
        )
        .tooltip(|window, cx| {
            gpui_component::tooltip::Tooltip::new("Made with \u{2665} in Turin").build(window, cx)
        })
}

/// The vim chip: what mode the focused input is in, and the switch that turns modal editing on and
/// off. One element for both, because a readout the user cannot act on and a switch that does not
/// say what it did are the same slot asked twice.
///
/// Present whether or not vim is on — off it reads `VIM`, faint. A chip that appeared only once the
/// feature was enabled would be a switch nobody could find.
fn vim_chip(app: &AppState, cx: &mut Context<AppState>) -> impl IntoElement {
    let on = app.workbench.settings.ui.vim_mode;
    let (text, colour) = if !on {
        ("VIM".to_string(), theme::text_faint())
    } else if app.vim.mode == VimMode::Normal {
        (app.vim.label(), theme::accent())
    } else {
        (app.vim.label(), theme::text_muted())
    };

    mono(text, colour)
        .id("vim-mode")
        .cursor_pointer()
        .on_click(cx.listener(|this, _, _, cx| this.toggle_vim_mode(cx)))
        .tooltip(move |window, cx| {
            let note = if on {
                "Vim mode is on \u{2014} click to turn it off"
            } else {
                "Vim mode is off \u{2014} click to turn it on"
            };
            gpui_component::tooltip::Tooltip::new(note).build(window, cx)
        })
}

pub fn render(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> impl IntoElement {
    let strip = div()
        .h(px(theme::status_bar_height()))
        .px_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_4()
        .bg(theme::pane_bg())
        .border_t_1()
        .border_color(theme::border())
        .ui_id(ui_id::STATUS_BAR);

    // A window holding no project has one fact to report, and reports only that. A config root
    // pointed anywhere but the usual place still says so: it is true whatever is open.
    if app.project(cx).is_none() {
        return strip
            .child(mono("no project", theme::text_faint()))
            .child(div().flex_1().min_w(px(0.)))
            .children(update_item(app, cx))
            .child(size_control(app, cx))
            .child(made_with_love())
            .child(version_label());
    }

    // The agents screen is a screen about columns, so the strip counts columns: how many there are,
    // how many agents are in them, how many of those columns are grouped, how many the user has put
    // back on the bench, and how the agents on the field are spread across the four states. It
    // counts the field rather than the project on purpose — the strip reports on what is on screen,
    // and the bench is exactly the difference.
    if app.workbench.rail_mode.is_columns()
        && let (Some(work), Some(agents)) = (app.agents_work(cx), app.agents(cx))
    {
        let work = &*work;
        let bench = agents.benched(work).len();
        return strip
            .child(mono(
                format!(
                    "{} columns \u{b7} {} agents \u{b7} {} grouped \u{b7} {bench} on the bench",
                    agents.columns.len(),
                    agents.on_the_field(),
                    agents.grouped()
                ),
                theme::text_muted(),
            ))
            .children(Bucket::all().into_iter().map(|bucket| {
                let n = agents.count(work, bucket);
                mono(
                    format!("{n} {}", bucket.label()),
                    if n == 0 {
                        theme::text_faint()
                    } else {
                        bucket_colour(bucket)
                    },
                )
            }))
            .child(div().flex_1().min_w(px(0.)))
            .children(update_item(app, cx))
            .child(size_control(app, cx))
            .child(version_label())
            .child(made_with_love());
    }

    // The project provider tabs say how the providers are. They have no board to count.
    if app.workbench.rail_mode == RailMode::TASKS && app.items.tab != WorkTab::Tasks {
        return strip
            .child(div().flex_1().min_w(px(0.)))
            .children(providers_line(app))
            .children(update_item(app, cx))
            .child(size_control(app, cx))
            .child(version_label())
            .child(made_with_love());
    }

    // The board is a screen about work rather than about a file, so the strip counts the work: how
    // many cards are in each column, how many sub-tasks are done across them, and how many of them
    // nobody can finish without the user. A count of zero is drawn as zero, for the reason the
    // agents screen's is.
    if app.workbench.rail_mode == RailMode::TASKS
        && let (Some(work), Some(board)) = (app.board_work(cx), app.board(cx))
    {
        let (done, total) = board.steps(work);
        let blocked = board.blocked(work);
        // Whether the board is in step with the tracker it is bound to, when it is bound to one.
        // Drawn first, because it qualifies every count after it: a stale board's numbers are
        // stale numbers.
        let sync = crate::ui::tasksrc::status_item(app, cx);
        return strip
            .children(sync)
            .children(board.counts(work).into_iter().map(|(status, n)| {
                mono(
                    format!("{n} {}", status.label()),
                    if n == 0 {
                        theme::text_faint()
                    } else {
                        status_colour(status)
                    },
                )
            }))
            .child(div().flex_1().min_w(px(0.)))
            .children(providers_line(app))
            .children(update_item(app, cx))
            .child(size_control(app, cx))
            .child(version_label())
            .child(made_with_love())
            .child(mono(
                format!("{done}/{total} sub-tasks done"),
                theme::text_muted(),
            ))
            .child(mono(
                format!("{blocked} blocked"),
                if blocked == 0 {
                    theme::text_faint()
                } else {
                    theme::danger()
                },
            ));
    }

    let active = app.editor(cx).and_then(|editor| editor.active_file());
    let where_it_is = match active {
        Some(file) => file.name.clone(),
        None => "no file open".to_string(),
    };

    // The file name and kind belong to the IDE alone; Git, KB and the rest report no file.
    let is_ide = app.workbench.rail_mode.is_editor();
    // The branch item opens the workspace menu (D254).
    let branch = git_readout(app, cx).map(IntoElement::into_any_element);
    let branch = branch.map(|readout| crate::ui::workspace::status_trigger(app, readout, cx));
    strip
        .children(is_ide.then(|| mono(where_it_is, theme::text_muted())))
        .children(is_ide.then(|| viewer_picker(app, window, cx)).flatten())
        .child(div().flex_1().min_w(px(0.)))
        .children(crate::ui::tests::status_item(app, cx))
        .children(hidden_unsaved_item(app, cx))
        .children(caret_item(app, cx))
        .children(branch)
        .child(vim_chip(app, cx))
        .children(update_item(app, cx))
        .child(size_control(app, cx))
        .child(version_label())
        .child(made_with_love())
}

/// The hidden-unsaved mark of a window that draws no tab group: a lens hid every group, so no
/// strip can carry it (`AppState::settle_hidden_marks`). A press opens the list of those tabs.
fn hidden_unsaved_item(app: &AppState, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let count = app.hidden_unplaced.len();
    if count == 0 {
        return None;
    }
    let tip = SharedString::from(match count {
        1 => "1 hidden tab has unsaved changes".to_string(),
        n => format!("{n} hidden tabs have unsaved changes"),
    });
    Some(
        div()
            .id("status-hidden-unsaved")
            .flex_none()
            .cursor_pointer()
            .child(mono(format!("\u{25CF} {count}"), theme::warning()))
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
            })
            .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                let at = event.position();
                let kinds = this.hidden_unplaced.clone();
                this.open_hidden_tabs(kinds, (at.x.into(), at.y.into()), cx);
            }))
            .into_any_element(),
    )
}

/// The file-kind chip, just after the file name: what the open tab is, and the way to draw it as
/// something else.
///
/// It reads as the *language* — Rust, Markdown, TypeScript — because that is the fact the strip is
/// reporting, and its list offers *viewers*, because that is the only part of it the user can
/// change. There is nothing to report with no file open, so the chip is absent rather than empty,
/// the way every other value in this strip is.
///
/// Whatever is picked lasts as long as the tab does; `AppState::set_viewer_kind` says why nothing
/// is written down.
fn viewer_picker(
    app: &AppState,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<impl IntoElement> {
    let file = app.editor(cx)?.active_file()?;
    let key = file.key();
    let current = file.viewer;
    let label = file.language.label();

    let open = app.workbench.open_menu == Some(MenuId::ViewerKind);
    let needle = app.picker_search.read(cx).value().trim().to_lowercase();
    let shown: Vec<ViewerKind> = if open && !needle.is_empty() {
        ViewerKind::all()
            .into_iter()
            .filter(|kind| subsequence(&needle, kind.label()))
            .collect()
    } else {
        ViewerKind::all().to_vec()
    };

    let view = cx.entity();
    let focused = app
        .picker_search
        .read(cx)
        .focus_handle(cx)
        .is_focused(window);
    let picked = shown.clone();

    let mut picker = Picker::new("file-kind", label)
        .items(shown.iter().map(|kind| kind.label()))
        .open(open)
        .anchor(Anchor::BottomLeft)
        .style(PickerStyle::Chip)
        .search(&app.picker_search, focused)
        .on_toggle(handler(&view, |this, window, cx| {
            this.open_viewer_menu(window, cx)
        }))
        .on_pick(indexed(&view, move |this, index, _, cx| {
            if let Some(kind) = picked.get(index).copied() {
                this.set_viewer_kind(&key, kind, cx);
            }
        }))
        .on_dismiss(handler(&view, |this, _, cx| this.close_menu(cx)));
    if let Some(selected) = shown.iter().position(|kind| *kind == current) {
        picker = picker.selected(selected);
    }
    Some(picker.into_any_element())
}

/// The size control, at the bottom-right of the strip — an icon and the panel it opens.
///
/// **It replaced a dropdown that said `13 px`.** That control named a point size, changed four
/// unrelated surfaces with it and moved nothing they sat in; what is here moves the two axes
/// everything follows, and says so with two icons and a track rather than a number (`D151`).
/// Icon-only, so the tooltip is not optional: it names the preset the axes spell, or *Custom*.
fn size_control(app: &AppState, cx: &mut Context<AppState>) -> impl IntoElement {
    let open = size::is_open(app);
    let tip: SharedString = size::trigger_tooltip(app).into();

    let mut trigger = icon_button(
        "size-control",
        KubiqIcon::SizeTextLarge,
        tip.clone(),
        open,
        cx.listener(|this, _, window, cx| this.open_size_menu(window, cx)),
    );
    if open {
        trigger = trigger.child(size::panel(app, cx));
    }
    trigger
}

/// "Update available" / "Restart to update", while the updater has one to offer. Absent when the
/// build cannot update, is current, is checking or failed: the strip reports facts worth acting on,
/// and the Updates section carries the rest. A click opens that section.
fn update_item(app: &AppState, cx: &mut Context<AppState>) -> Option<AnyElement> {
    use kubiq_proto::update::UpdateStatus;

    let state = &app.workbench.updates;
    if !state.pending() {
        return None;
    }
    let (word, tip) = match &state.status {
        UpdateStatus::Ready { .. } if state.on_quit => {
            ("Installs on quit", "Installs when you quit")
        }
        UpdateStatus::Ready { .. } => (
            "Restart to update",
            "An update is ready \u{2014} open Updates",
        ),
        _ => (
            "Update available",
            "A newer build exists \u{2014} open Updates",
        ),
    };
    Some(
        div()
            .id("update-available")
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .cursor_pointer()
            .child(
                Icon::new(KubiqIcon::GitFetch)
                    .size_3()
                    .text_color(theme::accent()),
            )
            .child(mono(word, theme::accent()))
            .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(tip).build(window, cx))
            .on_click(cx.listener(|this, _, _, cx| this.open_updates_settings(cx)))
            .into_any_element(),
    )
}

/// Branch, tracking, working-tree totals — or nothing, when the project is not a repository.
fn git_readout(app: &AppState, cx: &App) -> Option<impl IntoElement> {
    let open = app.open_project(cx)?;
    let overview = open.git.as_ref()?;
    let mut parts = Vec::new();
    if let Some(operation) = overview.operation {
        parts.push(operation_label(operation).to_string());
    }
    parts.push(crate::state::git::head_label(&overview.head));
    match (overview.ahead, overview.behind) {
        (Some(ahead), Some(behind)) if ahead > 0 || behind > 0 => {
            parts.push(format!("↑{} ↓{}", capped(ahead), capped(behind)));
        }
        _ => {}
    }
    if let Some(counts) = overview.counts {
        let label = counts_label(counts);
        if !label.is_empty() {
            parts.push(label);
        }
    }
    if open.git_truncated {
        parts.push("…".to_string());
    }
    Some(mono(parts.join("  "), theme::text_muted()))
}

/// The word for an in-progress operation. Shared with the Git screen's toolbar, so the two say the
/// same thing about the same repository.
pub fn operation_label(operation: GitOperation) -> &'static str {
    match operation {
        GitOperation::Merge => "merge",
        GitOperation::Rebase | GitOperation::RebaseInteractive => "rebase",
        GitOperation::CherryPick => "cherry-pick",
        GitOperation::Revert => "revert",
        GitOperation::Bisect => "bisect",
        GitOperation::ApplyMailbox => "am",
    }
}

/// Ahead or behind, as the number or the cap. Shared with the Git screen for the reason above.
pub fn capped(n: u32) -> String {
    if n >= AHEAD_BEHIND_CAP {
        "99+".to_string()
    } else {
        n.to_string()
    }
}

fn counts_label(counts: GitCounts) -> String {
    let mut parts = Vec::new();
    if counts.conflicted > 0 {
        parts.push(format!("{}!", counts.conflicted));
    }
    if counts.modified > 0 {
        parts.push(format!("{}M", counts.modified));
    }
    if counts.staged > 0 {
        parts.push(format!("{}S", counts.staged));
    }
    if counts.untracked > 0 {
        parts.push(format!("{}U", counts.untracked));
    }
    parts.join(" ")
}

/// "Ln 12, Col 5" — the caret of the editor on screen: the IDE's file, the KB's document or the SQL
/// tab, whichever the rail mode and the active panel make the one being typed in. Absent when the
/// active panel is not a text editor, the way every other value in this strip is.
fn caret_item(app: &AppState, cx: &App) -> Option<impl IntoElement> {
    let (line, column) = if app.workbench.rail_mode.is_editor() {
        app.cursor_line_column(cx)?
    } else {
        let open = app.open_project(cx)?;
        let buffer = match app.workbench.active_panel.as_ref()? {
            PanelKind::Item(item) if item.is_doc() => open.kb.doc(&item.tab)?.buffer()?.clone(),
            PanelKind::DbSql(key) => open.db.sql_tab(key)?.editor.clone()?,
            PanelKind::Item(item) if item.is_store_query() => {
                open.db.query_tab(&item.query_address()?)?.editor.clone()?
            }
            _ => return None,
        };
        let position = buffer.read(cx).cursor_position();
        (position.line + 1, position.character + 1)
    };
    Some(mono(
        format!("Ln {line}, Col {column}"),
        theme::text_muted(),
    ))
}

/// How many project providers answer, the ones that refused, and how old the item list is.
fn providers_line(app: &AppState) -> Vec<AnyElement> {
    let Some((words, refused)) = app.providers.count_line() else {
        return Vec::new();
    };
    let colour = if refused {
        theme::danger()
    } else {
        theme::text_muted()
    };
    let read = app
        .items
        .list
        .read_at()
        .filter(|_| app.items.tab == WorkTab::Items)
        .map(|at| match age(at, chrono::Utc::now()).as_str() {
            "now" => "Refreshed now".to_string(),
            ago => format!("Refreshed {ago} ago"),
        });
    std::iter::once(mono(words, colour))
        .chain(read.map(|read| mono(read, theme::text_faint())))
        .map(IntoElement::into_any_element)
        .collect()
}
