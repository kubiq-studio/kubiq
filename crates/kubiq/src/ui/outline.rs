//! The outline panel: the symbols in the buffer on screen, and a click that goes to one.
//!
//! **It is answered entirely from the open buffer.** No host message, no index, no project. A file
//! dragged in from outside every project gets its outline the same as one the tree opened, because
//! the only input is text plus an extension. That is the whole point of keeping it here rather than
//! asking the coordinator for it.
//!
//! The extraction itself — grammars, queries, nesting, the filter and the grouping — is
//! `kubiq-code`. This file draws it, top to bottom: the filter with its four switches, a hint and
//! the count, the path of the symbol the caret is in, the tree, and a chip for each kind.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Focusable, FontWeight, HighlightStyle,
    InteractiveElement, IntoElement, ParentElement, Rgba, SharedString, StatefulInteractiveElement,
    Styled, StyledText, Window, div, px, uniform_list,
};
use gpui_component::input::Input;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, Sizable as _, Size};

use kubiq_code::{
    Def, DefKind, Item, TreeOptions, TreeRow, Visibility, enclosing_index, extension,
    filter_needle, grammar, tree_rows,
};

use crate::app::AppState;
use crate::state::MenuId;
use crate::state::editor::{Subject, tab_key};
use crate::state::nav::{Destination, Locus, View, range_for};
use crate::theme::{self, Family, Role};
use crate::ui::empty::empty_panel;
use crate::ui::kit::{
    ButtonStyle, ContextItem, KubiqIcon, context_menu, filter_bar, mono, panel, row_height,
    text_button, twisty,
};

/// The indent of one level, as a share of the text size. The design's 14px at its 12px dense text.
const INDENT: f32 = 1.15;

/// Whether a file with this extension starts with its symbols grouped by kind. A Java class is a
/// long flat list of members, and the kind is how a reader looks for one.
fn groups_by_default(ext: &str) -> bool {
    ext == "java"
}

/// The panel. The list is `AppState`'s, refreshed on a debounce after the last edit — see
/// `AppState::schedule_outline`.
pub fn render(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(file) = app.editor(cx).and_then(|editor| editor.active_file()) else {
        return panel()
            .child(empty_panel("No file open."))
            .into_any_element();
    };
    let ext = extension(&file.path);
    if app.outline.is_empty() {
        let note = if grammar(&ext).is_some() {
            "No definitions in this file."
        } else {
            "No outline for this file type."
        };
        return panel().child(empty_panel(note)).into_any_element();
    }

    let project = app.project(cx);
    let markdown = app.outline.iter().any(|def| def.kind == DefKind::Heading);
    let filter = app.outline_filter.read(cx).value().to_string();
    let by_kind = !markdown
        && app
            .outline_by_kind
            .unwrap_or_else(|| groups_by_default(&ext));
    let options = TreeOptions {
        filter: &filter,
        by_name: app.outline_by_name,
        by_kind,
        hidden: &app.outline_hidden,
    };
    let rows = tree_rows(&app.outline, &options, |key| {
        app.outline_folded.contains(key)
    });

    // The symbol the caret is in. The path above the tree names it whatever the tree shows.
    let caret = app
        .cursor_line_column(cx)
        .and_then(|(line, _)| enclosing_index(&app.outline, line));
    // Its row, lit so the user sees where they stand. When a fold or a filter hides that row, its
    // nearest ancestor on screen is lit instead.
    let here = app
        .outline_follow
        .then(|| caret.and_then(|index| row_of(&app.outline, &rows, index)))
        .flatten();
    // Scroll only when the caret moves to another definition, so a wheel scroll is not undone.
    match here {
        Some(at) => {
            if app.outline_scrolled.get() != caret {
                app.outline_scroll
                    .scroll_to_item(at, gpui::ScrollStrategy::Center);
                app.outline_scrolled.set(caret);
            }
        }
        None => app.outline_scrolled.set(None),
    }

    let filtered = !filter.trim().is_empty() || !app.outline_hidden.is_empty();
    let count = match filtered {
        true => {
            // Counted with every fold open: a fold hides a symbol, and the filter still passes it.
            let shown = passing(&tree_rows(&app.outline, &options, |_| false));
            format!("{shown} of {}", app.outline.len())
        }
        false => format!("{} symbols", app.outline.len()),
    };
    let body = if rows.is_empty() {
        no_match(&filter, cx)
    } else {
        // "Find occurrences" is for code only. A Markdown heading is not a name a reference points
        // at.
        let list = List {
            project,
            key: tab_key(&file.path, Subject::File),
            occurrences: crate::ui::code_nav::navigable(&ext),
            needle: filter_needle(&filter, &app.outline),
            here,
        };
        tree(app, list, rows, cx)
    };

    let focused = app
        .outline_filter
        .read(cx)
        .focus_handle(cx)
        .is_focused(window);
    let mut panel = panel()
        .child(filter_bar(
            Input::new(&app.outline_filter).appearance(false),
            switches(app, markdown, by_kind, cx),
            focused,
        ))
        .child(hint_line(&app.outline, count))
        .child(crumbs(app, project, caret, cx))
        .child(body)
        .child(kind_chips(app, cx));
    // The right-click menu of a row: "Find occurrences" opens the References panel for it.
    if app.workbench.open_menu == Some(MenuId::OutlineRow)
        && let Some(menu) = &app.outline_menu
    {
        let mut item = ContextItem::new("Find occurrences");
        // Occurrences are a project's: a file from outside every project has none to list.
        item.enabled = project.is_some();
        panel = panel.child(context_menu(
            "outline-menu",
            gpui::point(px(menu.x), px(menu.y)),
            vec![item],
            crate::ui::indexed(&cx.entity(), |this, _, window, cx| {
                this.pick_outline_menu(window, cx)
            }),
            crate::ui::handler(&cx.entity(), |this, _, cx| this.dismiss_outline_menu(cx)),
        ));
    }
    panel.into_any_element()
}

/// The row that stands for the definition at `index`: its own, the overload set that holds it, or
/// the nearest ancestor on screen.
fn row_of(defs: &[Def], rows: &[TreeRow], mut index: usize) -> Option<usize> {
    loop {
        let def = defs.get(index)?;
        let own = rows.iter().position(|row| row.item == Item::Def(index));
        let set = || {
            rows.iter().position(|row| match row.item {
                Item::Overloads { first, .. } => {
                    let first = &defs[first];
                    (first.parent, first.kind, &first.name) == (def.parent, def.kind, &def.name)
                }
                _ => false,
            })
        };
        if let Some(at) = own.or_else(set) {
            return Some(at);
        }
        index = def.parent?;
    }
}

/// How many symbols pass the filter, from rows with every fold open. A group and a set of overloads
/// are not symbols, and a dim row is there only for what is under it.
fn passing(rows: &[TreeRow]) -> usize {
    rows.iter()
        .filter(|row| !row.dim && matches!(row.item, Item::Def(_)))
        .count()
}

// ── Above the tree ──────────────────────────────────────────────────

/// The four switches at the end of the filter: sort, group, follow, and fold or unfold all.
fn switches(
    app: &AppState,
    markdown: bool,
    by_kind: bool,
    cx: &mut Context<AppState>,
) -> impl IntoElement {
    let any_open = foldable(&app.outline).any(|key| !app.outline_folded.contains(&key));
    let (fold_icon, fold_tip) = match any_open {
        true => (KubiqIcon::ViewCollapseAll, "Collapse all"),
        false => (KubiqIcon::ViewExpandAll, "Expand all"),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_0p5()
        .child(switch(
            "outline-sort",
            Glyph::Text("Az"),
            "Sort by name",
            app.outline_by_name,
            cx.listener(|this, _, _, cx| {
                this.outline_by_name = !this.outline_by_name;
                cx.notify();
            }),
        ))
        // A heading has one kind, so there is nothing to group in Markdown.
        .when(!markdown, |this| {
            this.child(switch(
                "outline-group",
                Glyph::Icon(KubiqIcon::ViewByKind),
                "Group by kind",
                by_kind,
                cx.listener(move |this, _, _, cx| {
                    this.outline_by_kind = Some(!by_kind);
                    cx.notify();
                }),
            ))
        })
        .child(switch(
            "outline-follow",
            Glyph::Icon(KubiqIcon::ExplorerFollow),
            "Follow cursor",
            app.outline_follow,
            cx.listener(|this, _, _, cx| {
                this.outline_follow = !this.outline_follow;
                this.outline_scrolled.set(None);
                cx.notify();
            }),
        ))
        .child(switch(
            "outline-fold-all",
            Glyph::Icon(fold_icon),
            fold_tip,
            false,
            cx.listener(move |this, _, _, cx| {
                this.outline_folded.clear();
                if any_open {
                    this.outline_folded = foldable(&this.outline).collect();
                }
                cx.notify();
            }),
        ))
}

/// The fold keys "Collapse all" folds: every symbol with children. A single root stays open, so
/// the first level under it can still be read.
fn foldable(defs: &[Def]) -> impl Iterator<Item = (String, u32)> + '_ {
    let mut parents: Vec<usize> = defs.iter().filter_map(|def| def.parent).collect();
    parents.sort_unstable();
    parents.dedup();
    let one_root = defs.iter().filter(|def| def.parent.is_none()).count() == 1;
    parents
        .into_iter()
        .filter(move |&index| !(one_root && defs[index].parent.is_none()))
        .map(|index| Item::Def(index).fold_key(defs))
}

enum Glyph {
    Text(&'static str),
    Icon(KubiqIcon),
}

/// A small switch in the filter bar, lit when on.
fn switch(
    id: &'static str,
    glyph: Glyph,
    tip: &'static str,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let ink = match active {
        true => theme::accent(),
        false => theme::text_muted(),
    };
    div()
        .id(id)
        .size(px(20.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(active, |this| this.bg(theme::accent_soft()))
        .hover(|this| this.bg(theme::hover()))
        .child(match glyph {
            Glyph::Text(text) => mono(text, ink)
                .text_size(theme::font(Family::Content, Role::Meta))
                .font_weight(FontWeight::SEMIBOLD)
                .into_any_element(),
            Glyph::Icon(icon) => Icon::new(icon)
                .with_size(Size::XSmall)
                .text_color(ink)
                .into_any_element(),
        })
        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
        .on_click(on_click)
}

/// What the filter understands beyond a name, in the terms of the file on screen, and the count.
fn hint_line(defs: &[Def], count: String) -> impl IntoElement {
    let mut line = div()
        .flex()
        .flex_1()
        .min_w(px(0.))
        .gap_1()
        .overflow_hidden()
        .whitespace_nowrap()
        .child("Try");
    for (code, what) in hints(defs) {
        line = line
            .child(
                div()
                    .px_0p5()
                    .bg(theme::surface_raised())
                    .font_family(theme::MONO_FONT)
                    .text_color(theme::text())
                    .child(code),
            )
            .when(!what.is_empty(), |this| this.child(what));
    }
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .px_3()
        .py_1()
        .text_size(theme::font(Family::Chrome, Role::Micro))
        .text_color(theme::text_muted())
        .child(line)
        .child(div().flex_none().child(count))
}

/// Up to three filters that match something here, each with the word that explains it.
fn hints(defs: &[Def]) -> Vec<(String, String)> {
    let mut kinds = kinds_in(defs);
    if kinds.iter().any(|(kind, _)| *kind == DefKind::Heading) {
        let mut hints = vec![("#2".to_string(), "top sections".to_string())];
        kinds.retain(|(kind, _)| *kind != DefKind::Heading);
        hints.extend(kinds.iter().map(|(kind, _)| prefix_hint(*kind)));
        return hints;
    }
    // The kinds a file has most of are the ones worth a filter.
    kinds.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let mut hints: Vec<_> = kinds
        .iter()
        .filter(|(kind, _)| *kind != DefKind::Other)
        .take(2)
        .map(|(kind, _)| prefix_hint(*kind))
        .collect();
    let annotation = defs
        .iter()
        .flat_map(|def| &def.facts.annotations)
        .find(|text| text.starts_with('@'));
    hints.extend(annotation.map(|text| (short_annotation(text), String::new())));
    hints
}

fn prefix_hint(kind: DefKind) -> (String, String) {
    let key = kind.keys().first().copied().unwrap_or_default();
    (format!("{key}:"), kind.plural().to_lowercase())
}

/// The kinds in the file with their counts, in the order they first appear.
fn kinds_in(defs: &[Def]) -> Vec<(DefKind, usize)> {
    let mut kinds: Vec<(DefKind, usize)> = Vec::new();
    for def in defs {
        match kinds.iter_mut().find(|(kind, _)| *kind == def.kind) {
            Some((_, count)) => *count += 1,
            None => kinds.push((def.kind, 1)),
        }
    }
    kinds
}

/// The path of the symbol the caret is in. Each step goes to its symbol.
fn crumbs(
    app: &AppState,
    project: Option<kubiq_proto::ids::ProjectId>,
    caret: Option<usize>,
    cx: &mut Context<AppState>,
) -> impl IntoElement {
    let mut path = Vec::new();
    let mut at = caret;
    while let Some(def) = at.and_then(|index| app.outline.get(index)) {
        path.push(def);
        at = def.parent;
    }
    path.reverse();
    let last = path.len().saturating_sub(1);
    let steps: Vec<AnyElement> = path
        .into_iter()
        .enumerate()
        .flat_map(|(step, def)| {
            let line = def.line;
            let name: SharedString = def.name.clone().into();
            let tip = name.clone();
            let separator = (step > 0).then(|| {
                div()
                    .flex_none()
                    .text_color(theme::text_faint())
                    .child("\u{203a}")
                    .into_any_element()
            });
            let crumb = div()
                .id(("outline-crumb", step))
                .min_w(px(0.))
                .flex_shrink(1.)
                .px_1()
                .truncate()
                .cursor_pointer()
                .when(step < last, |this| this.max_w(px(110.)))
                .text_color(match step == last {
                    true => theme::text(),
                    false => theme::text_muted(),
                })
                .hover(|this| this.bg(theme::hover()).text_color(theme::text_strong()))
                .child(name)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(key) = this.outline_tab(cx) {
                        this.goto_outline(project, &key, line, cx);
                    }
                }))
                .into_any_element();
            separator.into_iter().chain([crumb])
        })
        .collect();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_0p5()
        .px_2()
        .pb_1()
        .overflow_hidden()
        .whitespace_nowrap()
        .border_b_1()
        .border_color(theme::border())
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::text_muted())
        .when(steps.is_empty(), |this| {
            this.child(div().px_1().child("Cursor is outside any symbol"))
        })
        .children(steps)
}

// ── The tree ────────────────────────────────────────────────────────

/// What every row of the list needs, whatever it draws.
struct List {
    project: Option<kubiq_proto::ids::ProjectId>,
    key: String,
    /// Whether a row's right-click offers "Find occurrences".
    occurrences: bool,
    /// The filter's text, lower case, to mark in the names.
    needle: String,
    /// The position of the lit row.
    here: Option<usize>,
}

fn tree(app: &AppState, list: List, rows: Vec<TreeRow>, cx: &mut Context<AppState>) -> AnyElement {
    // The definitions themselves stay where they are: the list reads them back out of the window
    // when it builds the rows on screen, so a two-thousand-definition file costs a viewport.
    let view = cx.entity();
    crate::ui::kit::scroll_area_with(
        &app.outline_scroll,
        uniform_list("outline-list", rows.len(), move |range, window, cx| {
            let defs = &view.read(cx).outline;
            range
                .filter_map(|at| tree_row(&list, at, rows.get(at)?, defs, &view, window))
                .collect::<Vec<AnyElement>>()
        })
        .flex_1()
        .min_h(px(0.)),
    )
    .into_any_element()
}

/// One row: the indent with its guides, the fold, then what the item is.
fn tree_row(
    list: &List,
    at: usize,
    row: &TreeRow,
    defs: &[Def],
    view: &Entity<AppState>,
    window: &Window,
) -> Option<AnyElement> {
    // The list follows the content family's dense size, the way the search results and the tree do.
    let font = f32::from(theme::font(Family::Content, Role::Dense));
    let indent = (font * INDENT).round();
    let here = list.here == Some(at);
    let fold = row.item.fold_key(defs);
    let toggle = window.listener_for(view, move |this: &mut AppState, _: &ClickEvent, _, cx| {
        cx.stop_propagation();
        if !this.outline_folded.remove(&fold) {
            this.outline_folded.insert(fold.clone());
        }
        cx.notify();
    });
    let toggle = std::rc::Rc::new(toggle);
    let base = div()
        .id(("outline-row", at))
        .relative()
        .h(px(row_height(font)))
        .w_full()
        .pl(px(8. + row.depth as f32 * indent))
        .pr_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .overflow_hidden()
        .whitespace_nowrap()
        .cursor_pointer()
        .text_size(px(font))
        .when(here, |this| {
            this.bg(theme::selected()).child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(theme::accent_edge()))
                    .bg(theme::accent()),
            )
        })
        .hover(|this| this.bg(theme::hover()))
        .children((0..row.depth).map(|level| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(16. + level as f32 * indent))
                .w(px(1.))
                .bg(theme::border())
        }))
        .child(match row.has_children {
            true => {
                let toggle = toggle.clone();
                twisty(("outline-fold", at), row.open, move |event, window, cx| {
                    toggle(event, window, cx)
                })
                .into_any_element()
            }
            false => div().size(px(16.)).flex_none().into_any_element(),
        });

    let first = match row.item {
        Item::Group { group, count, .. } => {
            return Some(
                base.child(
                    div()
                        .flex_1()
                        .text_size(theme::font(Family::Content, Role::Micro))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_muted())
                        .child(group.label().to_uppercase()),
                )
                .child(meta(count.to_string()))
                .on_click(move |event, window, cx| toggle(event, window, cx))
                .into_any_element(),
            );
        }
        Item::Def(index) => index,
        Item::Overloads { first, .. } => first,
    };
    let def = defs.get(first)?;
    let (project, key, line) = (list.project, list.key.clone(), def.line);
    let tip: SharedString = describe(def, &row.item).into();
    let base = base
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .on_click(window.listener_for(view, move |this, _, _, cx| {
            this.goto_outline(project, &key, line, cx)
        }))
        .when(list.occurrences, |this| {
            let name = def.name.clone();
            this.on_mouse_down(
                gpui::MouseButton::Right,
                window.listener_for(view, move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let at = event.position;
                    this.open_outline_menu(name.clone(), (f32::from(at.x), f32::from(at.y)), cx);
                }),
            )
        });
    Some(
        base.children(def.facts.visibility.map(visibility_mark))
            .child(kind_badge(def).w(px((font * 1.85).round())))
            .child(symbol_name(def, row.dim, &list.needle, font))
            .child(signature(def, &row.item))
            .children(chips(def, &row.item))
            .children(extent(def).map(meta))
            .child(
                div()
                    .flex_none()
                    .min_w(px(font * 2.4))
                    .text_right()
                    .font_family(theme::MONO_FONT)
                    .text_size(theme::font(Family::Content, Role::Meta))
                    .text_color(match here {
                        true => theme::accent(),
                        false => theme::text_muted(),
                    })
                    .when(here, |this| this.font_weight(FontWeight::BOLD))
                    .child(def.line.to_string()),
            )
            .into_any_element(),
    )
}

/// The name, with the filter's text marked in it. A heading's number is drawn quieter.
fn symbol_name(def: &Def, dim: bool, needle: &str, font: f32) -> impl IntoElement {
    let facts = &def.facts;
    let private = def.name.starts_with('_') && facts.visibility.is_none();
    let quiet = dim || private || matches!(def.kind, DefKind::Code | DefKind::Table);
    let mut marks = Vec::new();
    if let Some(end) = heading_number(def) {
        marks.push((
            0..end,
            HighlightStyle {
                color: Some(theme::text_muted().into()),
                font_weight: Some(FontWeight::NORMAL),
                ..Default::default()
            },
        ));
    }
    let hit = HighlightStyle {
        color: Some(theme::text_strong().into()),
        background_color: Some(theme::accent_soft().into()),
        ..Default::default()
    };
    if let Some(range) = find(&def.name, needle) {
        marks.push((range, hit));
    }
    // One run can lie inside the other, and the element takes them in order and apart.
    let marks = match marks.as_slice() {
        [number, found] if found.0.start < number.0.end => vec![found.clone()],
        _ => marks,
    };
    div()
        .min_w(px(font * 2.4))
        .flex_shrink(1.)
        .truncate()
        .font_family(theme::MONO_FONT)
        .text_color(match (quiet, facts.level) {
            (true, _) => theme::text_muted(),
            (false, 1) => theme::text_strong(),
            (false, _) => theme::text(),
        })
        .when(facts.level == 1, |this| this.font_weight(FontWeight::BOLD))
        .when(facts.level == 2, |this| {
            this.font_weight(FontWeight::SEMIBOLD)
        })
        .when(facts.is_static, |this| {
            this.underline().text_decoration_color(theme::text_muted())
        })
        .when(facts.is_abstract, |this| this.italic())
        .child(StyledText::new(def.name.clone()).with_highlights(marks))
}

/// The end of the number a heading starts with (`4.2.1`, `3.`), when it has one.
fn heading_number(def: &Def) -> Option<usize> {
    let end = def.name.find(' ').filter(|_| def.facts.level > 0)?;
    let number = &def.name[..end];
    (number.starts_with(|c: char| c.is_ascii_digit())
        && number.chars().all(|c| c.is_ascii_digit() || c == '.'))
    .then_some(end)
}

/// Where `needle` (lower case) is in `text`, as a byte range of `text`. A character whose lower
/// case has another length ends the search: the range would not fit the text.
fn find(text: &str, needle: &str) -> Option<std::ops::Range<usize>> {
    let lower = text.to_lowercase();
    if needle.is_empty() || lower.len() != text.len() {
        return None;
    }
    let start = lower.find(needle)?;
    let range = start..start + needle.len();
    (text.is_char_boundary(range.start) && text.is_char_boundary(range.end)).then_some(range)
}

/// The parameters and the type, after the name. It takes the room that is left, so the name is the
/// last thing to be cut.
fn signature(def: &Def, item: &Item) -> impl IntoElement {
    let text = match item {
        // A set of overloads has as many signatures as members.
        Item::Overloads { .. } => String::new(),
        _ => signature_text(def),
    };
    div()
        .flex_1()
        .min_w(px(0.))
        .truncate()
        .font_family(theme::MONO_FONT)
        .text_color(theme::text_muted())
        .child(text)
}

fn signature_text(def: &Def) -> String {
    let facts = &def.facts;
    let params = facts.params.as_ref().map(|params| format!("({params})"));
    let returns = facts.returns.as_ref().map(|ty| format!(": {ty}"));
    params.into_iter().chain(returns).collect()
}

fn chips(def: &Def, item: &Item) -> Vec<AnyElement> {
    let facts = &def.facts;
    if let Item::Overloads { count, .. } = item {
        let text = format!("\u{d7}{count} overloads");
        return vec![chip(text, theme::symbol_function())];
    }
    let mut chips = Vec::new();
    if facts.is_async {
        chips.push(chip("async".into(), theme::info()));
    }
    if facts.is_synchronized {
        chips.push(chip("sync".into(), theme::text_muted()));
    }
    for annotation in &facts.annotations {
        chips.push(chip(
            short_annotation(annotation),
            theme::symbol_annotation(),
        ));
    }
    if facts.todos > 0 {
        chips.push(chip(format!("TODO {}", facts.todos), theme::warning()));
    }
    chips
}

/// An annotation without its arguments. The row's tooltip has them.
fn short_annotation(text: &str) -> String {
    let Some((name, _)) = text.split_once('(') else {
        return text.trim().to_string();
    };
    // Rust, C# and PHP write one in brackets: `#[derive(Debug)]`.
    let close = if name.contains('[') { "]" } else { "" };
    format!("{}{close}", name.trim())
}

fn chip(text: String, ink: Rgba) -> AnyElement {
    // In a narrow panel a long chip gives way before the name. The row's tooltip has it whole.
    let long = text.chars().count() > 12;
    div()
        .map(|this| match long {
            true => this.flex_shrink(20.).min_w(px(52.)).truncate(),
            false => this.flex_none(),
        })
        .px_1()
        .bg(theme::symbol_ground(ink))
        .text_size(theme::font(Family::Content, Role::Micro))
        .text_color(ink)
        .child(text)
        .into_any_element()
}

/// How much is under a Markdown row: a section's words, or a block's lines.
fn extent(def: &Def) -> Option<String> {
    match def.kind {
        DefKind::Heading => Some(match def.facts.words {
            0 => return None,
            words if words >= 1000 => format!("{:.1}kw", words as f32 / 1000.),
            words => format!("{words}w"),
        }),
        DefKind::Code | DefKind::Table => Some(format!("{} ln", lines(def))),
        _ => None,
    }
}

fn lines(def: &Def) -> u32 {
    def.end_line.saturating_sub(def.start_line) + 1
}

fn meta(text: String) -> gpui::Div {
    div()
        .flex_none()
        .text_right()
        .font_family(theme::MONO_FONT)
        .text_size(theme::font(Family::Content, Role::Micro))
        .text_color(theme::text_muted())
        .child(text)
}

fn visibility_mark(visibility: Visibility) -> impl IntoElement {
    div()
        .w(px(12.))
        .flex_none()
        .text_center()
        .font_family(theme::MONO_FONT)
        .font_weight(FontWeight::BOLD)
        .text_color(match visibility {
            Visibility::Public => theme::success(),
            Visibility::Protected => theme::warning(),
            Visibility::Package => theme::text_muted(),
            Visibility::Private => theme::danger(),
        })
        .child(visibility.mark())
}

/// The kind's mark on its own colour. A heading's says its level.
fn kind_badge(def: &Def) -> gpui::Div {
    let mark = match def.facts.level {
        0 => def.kind.sigil().to_string(),
        level => format!("H{level}"),
    };
    let ink = match def.facts.level {
        0..=2 => kind_ink(def.kind),
        _ => theme::text_muted(),
    };
    badge(mark, ink)
}

fn badge(mark: String, ink: Rgba) -> gpui::Div {
    div()
        .flex_none()
        .text_center()
        .bg(theme::symbol_ground(ink))
        .font_family(theme::MONO_FONT)
        .text_size(theme::font(Family::Content, Role::Micro))
        .font_weight(FontWeight::BOLD)
        .text_color(ink)
        .child(mark)
}

fn kind_ink(kind: DefKind) -> Rgba {
    match kind {
        DefKind::Class
        | DefKind::Interface
        | DefKind::Enum
        | DefKind::Record
        | DefKind::Type
        | DefKind::Module => theme::symbol_type(),
        DefKind::Function | DefKind::Method | DefKind::Macro => theme::symbol_function(),
        DefKind::Constructor => theme::symbol_constructor(),
        DefKind::Field | DefKind::Variable | DefKind::Property => theme::symbol_field(),
        DefKind::Constant => theme::symbol_constant(),
        DefKind::Entry => theme::symbol_entry(),
        DefKind::Heading => theme::accent(),
        DefKind::Code | DefKind::Table | DefKind::Other => theme::text_muted(),
    }
}

/// The row's tooltip: what the symbol is in words, its whole signature, and its lines.
fn describe(def: &Def, item: &Item) -> String {
    let facts = &def.facts;
    if let Item::Overloads { count, .. } = item {
        return format!("{} {}: {count} overloads", def.kind.one(), def.name);
    }
    let words = [
        (facts.visibility.map(Visibility::word), true),
        (Some("static"), facts.is_static),
        (Some("abstract"), facts.is_abstract),
        (Some("synchronized"), facts.is_synchronized),
        (Some("async"), facts.is_async),
        (Some(def.kind.one()), true),
    ];
    let mut text = facts.annotations.join(" ");
    for (word, on) in words {
        if let Some(word) = word.filter(|_| on) {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(word);
        }
    }
    let (first, last) = (def.start_line, def.end_line);
    let place = match first == last {
        true => format!("line {first}"),
        false => format!("lines {first}\u{2013}{last}"),
    };
    format!("{text} {}{} \u{b7} {place}", def.name, signature_text(def))
}

/// The tree's place when the filter and the chips leave nothing.
fn no_match(filter: &str, cx: &mut Context<AppState>) -> AnyElement {
    let note = match filter.trim() {
        "" => "No symbols of the visible kinds.".to_string(),
        filter => format!("No symbols match \u{201c}{filter}\u{201d}."),
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .items_start()
        .gap_2()
        .p_3()
        .text_size(theme::font(Family::Chrome, Role::Label))
        .text_color(theme::text_muted())
        .child(note)
        .child(text_button(
            "outline-clear",
            ButtonStyle::Secondary,
            None,
            "Clear filter",
            cx.listener(|this, _, window, cx| {
                this.outline_hidden.clear();
                this.outline_filter.clone().update(cx, |field, cx| {
                    field.set_value("", window, cx);
                    field.focus(window, cx);
                });
                cx.notify();
            }),
        ))
        .into_any_element()
}

// ── Under the tree ──────────────────────────────────────────────────

/// One chip for each kind in the file: the legend of the badges, and the switch that hides a kind.
fn kind_chips(app: &AppState, cx: &mut Context<AppState>) -> impl IntoElement {
    let mut kinds = kinds_in(&app.outline);
    kinds.sort_by_key(|(kind, _)| kind.group());
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .gap_1()
        .px_3()
        .py_2()
        .border_t_1()
        .border_color(theme::border())
        .children(kinds.into_iter().enumerate().map(|(at, (kind, count))| {
            let hidden = app.outline_hidden.contains(&kind);
            let mark = match kind {
                DefKind::Heading => "H",
                kind => kind.sigil(),
            };
            let tip = match hidden {
                true => format!("Show {}", kind.plural().to_lowercase()),
                false => format!("Hide {}", kind.plural().to_lowercase()),
            };
            div()
                .id(("outline-kind", at))
                .h(px(22.))
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .pl_0p5()
                .pr_2()
                .border_1()
                .border_color(theme::border())
                .when(hidden, |this| this.border_dashed())
                .cursor_pointer()
                .hover(|this| this.bg(theme::hover()))
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(match hidden {
                    true => theme::text_muted(),
                    false => theme::text(),
                })
                .child(
                    badge(mark.to_string(), kind_ink(kind))
                        .min_w(px(18.))
                        .px_0p5()
                        .when(hidden, |this| this.opacity(0.45)),
                )
                .child(
                    div()
                        .when(hidden, |this| this.line_through())
                        .child(kind.plural()),
                )
                .child(
                    div()
                        .text_color(theme::text_muted())
                        .child(count.to_string()),
                )
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.outline_hidden.remove(&kind) {
                        this.outline_hidden.insert(kind);
                    }
                    cx.notify();
                }))
        }))
}

impl AppState {
    /// The key of the tab the outline is of.
    fn outline_tab(&self, cx: &App) -> Option<String> {
        let file = self.editor(cx)?.active_file()?;
        Some(tab_key(&file.path, Subject::File))
    }

    /// Follow an outline row.
    ///
    /// With a project on screen this is exactly the search panel's jump — one `Destination` through
    /// [`AppState::navigate`], so the row is written into the history like every other arrival.
    /// Without one there is no `ProjectId` to build a destination from, and none is needed: the row
    /// names a spot in the buffer already on screen, so moving the caret *is* the jump.
    fn goto_outline(
        &mut self,
        project: Option<kubiq_proto::ids::ProjectId>,
        key: &str,
        line: u32,
        cx: &mut Context<Self>,
    ) {
        self.cancel_nav_pending();
        if let Some(project) = project {
            self.navigate(
                Destination {
                    project,
                    view: View::Ide {
                        key: key.to_string(),
                    },
                    lens: None,
                    workspace: None,
                    locus: Some(Locus::Line { line }),
                },
                cx,
            );
            return;
        }
        let Some(buffer) = self
            .editor(cx)
            .and_then(|editor| editor.active_file())
            .and_then(|file| file.buffer())
            .cloned()
        else {
            return;
        };
        let text = buffer.read(cx).value().to_string();
        if let Some(range) = range_for(&text, &Locus::Line { line }) {
            buffer.update(cx, |state, cx| state.set_selected_range(range, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JAVA: &str = "\
@Service
public class NoticeService {
    private static final Logger LOG = null;
    public NoticeService(Clock clock) {}
    private static AuditRef of(Notice notice) { return null; }
    private static AuditRef of(NoticeId id, String title) { return null; }
    public void send(Notice notice) {}
}
";

    fn index(defs: &[Def], name: &str, kind: DefKind) -> usize {
        defs.iter()
            .position(|def| def.name == name && def.kind == kind)
            .unwrap_or_else(|| panic!("no {name}"))
    }

    #[test]
    fn a_hidden_symbol_is_lit_through_what_holds_it() {
        let defs = kubiq_code::outline(JAVA, "java");
        let hidden = Default::default();
        let options = TreeOptions {
            filter: "",
            by_name: false,
            by_kind: false,
            hidden: &hidden,
        };
        let class = index(&defs, "NoticeService", DefKind::Class);
        let of = index(&defs, "of", DefKind::Method);
        let rows = tree_rows(&defs, &options, |_| false);
        assert_eq!(rows[row_of(&defs, &rows, of).unwrap()].item, Item::Def(of));
        // The set of overloads folded: its row stands for the member.
        let rows = tree_rows(&defs, &options, |key| {
            *key == Item::Overloads {
                first: of,
                count: 2,
            }
            .fold_key(&defs)
        });
        let at = row_of(&defs, &rows, of + 1).unwrap();
        assert!(matches!(rows[at].item, Item::Overloads { .. }));
        // The class folded: the class stands for everything in it.
        let rows = tree_rows(&defs, &options, |key| {
            *key == Item::Def(class).fold_key(&defs)
        });
        assert_eq!(row_of(&defs, &rows, of), Some(0));
    }

    #[test]
    fn collapse_all_keeps_a_single_root_open() {
        let defs = kubiq_code::outline(JAVA, "java");
        assert_eq!(foldable(&defs).count(), 0);
        let two = kubiq_code::outline("# A\n## B\n# C\n## D\n", "md");
        assert_eq!(foldable(&two).count(), 2);
    }

    #[test]
    fn the_hint_names_filters_that_match_this_file() {
        let codes = |text, ext| {
            hints(&kubiq_code::outline(text, ext))
                .into_iter()
                .map(|(code, _)| code)
                .collect::<Vec<_>>()
        };
        assert_eq!(codes(JAVA, "java"), ["m:", "c:", "@Service"]);
        assert_eq!(codes("# A\n\n```sql\nx\n```\n", "md"), ["#2", "code:"]);
    }

    #[test]
    fn the_count_is_of_the_symbols_that_pass() {
        let defs = kubiq_code::outline(JAVA, "java");
        let count = |filter, hidden: &[DefKind]| {
            let options = TreeOptions {
                filter,
                by_name: false,
                by_kind: true,
                hidden: &hidden.iter().copied().collect(),
            };
            passing(&tree_rows(&defs, &options, |_| false))
        };
        assert_eq!(count("", &[]), defs.len());
        assert_eq!(count("of", &[]), 2, "both overloads, and not their set");
        assert_eq!(count("", &[DefKind::Method]), defs.len() - 3);
    }

    #[test]
    fn a_chip_closes_the_bracket_it_opens() {
        assert_eq!(
            short_annotation("@Transactional(readOnly = true)"),
            "@Transactional"
        );
        assert_eq!(short_annotation("#[derive(Debug)]"), "#[derive]");
        assert_eq!(short_annotation("[Serializable]"), "[Serializable]");
    }

    #[test]
    fn the_filter_is_marked_whatever_its_case() {
        assert_eq!(find("NoticeService", "service"), Some(6..13));
        assert_eq!(find("NoticeService", ""), None);
        assert_eq!(find("\u{130}x", "x"), None, "the lower case is longer");
    }

    #[test]
    fn a_number_is_told_from_a_heading_that_starts_with_a_word() {
        let defs = kubiq_code::outline("# 4.2.1 Failures\n# Goal\n# 3 ways\n", "md");
        let ends: Vec<_> = defs.iter().map(heading_number).collect();
        assert_eq!(ends, [Some(5), None, Some(1)]);
    }
}
