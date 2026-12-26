//! `Diff`: a unified diff, as `git diff` writes it and as a model writes it.
//!
//! The text is read once for each change of it, and only the lines on screen are drawn.

use std::ops::Range;

use crate::state::a2ui::data;
use crate::state::a2ui::transient::Memo;
use crate::theme::{self, Role};
use crate::ui::a2ui::registry::ExtCtx;
use crate::ui::eid2;
use crate::ui::kit::slab;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, FontWeight, InteractiveElement, IntoElement, ParentElement, Rgba, SharedString,
    StatefulInteractiveElement, Styled, div, px, uniform_list,
};
use gpui_component::tooltip::Tooltip;
use serde_json::Value;

use super::parts::{clip, fixed, font, icon};

/// The lines a diff shows when it has no height of its own.
const ROWS: usize = 18;
/// The most characters of a line that are drawn.
const LONG: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// The head of a file, by its place in [`Diff::files`].
    File(usize),
    Hunk,
    Added,
    Removed,
    Context,
    /// A remark of the program, and every line outside a hunk that is not a header.
    Note,
}

#[derive(Debug, PartialEq)]
pub struct Line {
    pub kind: Kind,
    /// The numbers of the line on both sides, when the hunk says them.
    pub old: Option<u32>,
    pub new: Option<u32>,
    /// Where its text is, without the sign.
    at: Range<usize>,
}

#[derive(Debug, Default, PartialEq)]
pub struct File {
    pub name: String,
    /// `new`, `deleted`, `renamed`, `binary`, or nothing.
    pub state: &'static str,
    pub added: usize,
    pub removed: usize,
}

#[derive(Debug, Default)]
pub struct Diff {
    source: String,
    pub lines: Vec<Line>,
    pub files: Vec<File>,
    /// The digits of the largest line number.
    digits: usize,
}

/// The hunk at hand: the next number on both sides, and the lines it still has to have.
#[derive(Default)]
struct Hunk {
    old: Option<u32>,
    new: Option<u32>,
    left: (u32, u32),
    /// Its header has no numbers, so it goes on until another header.
    loose: bool,
}

impl Hunk {
    /// `@@ -12,7 +12,9 @@ fn main()`.
    fn read(header: &str) -> Self {
        let side = |part: Option<&str>, sign: char| -> Option<(u32, u32)> {
            let part = part?.strip_prefix(sign)?;
            let (at, count) = part.split_once(',').unwrap_or((part, "1"));
            Some((at.parse().ok()?, count.parse().ok()?))
        };
        let mut words = header.split_whitespace().skip(1);
        match (side(words.next(), '-'), side(words.next(), '+')) {
            (Some(old), Some(new)) => Self {
                old: Some(old.0),
                new: Some(new.0),
                left: (old.1, new.1),
                loose: false,
            },
            _ => Self {
                loose: true,
                ..Self::default()
            },
        }
    }

    fn over(&self) -> bool {
        !self.loose && self.left == (0, 0)
    }

    /// The numbers of a line that is on these sides.
    fn step(&mut self, old: bool, new: bool) -> (Option<u32>, Option<u32>) {
        let numbers = (self.old.filter(|_| old), self.new.filter(|_| new));
        if old {
            self.old = self.old.map(|at| at.saturating_add(1));
            self.left.0 = self.left.0.saturating_sub(1);
        }
        if new {
            self.new = self.new.map(|at| at.saturating_add(1));
            self.left.1 = self.left.1.saturating_sub(1);
        }
        numbers
    }
}

/// A path of a header, without the side and the time that some programs write.
fn path(text: &str) -> &str {
    let text = text.split('\t').next().unwrap_or(text);
    let text = text.trim().trim_matches('"');
    let side = text.strip_prefix("a/").or_else(|| text.strip_prefix("b/"));
    side.unwrap_or(text)
}

impl Diff {
    /// Read a diff. Anything is one: a line that fits nowhere is a note.
    pub fn read(source: &str) -> Self {
        let mut at = Vec::new();
        let mut start = 0;
        for line in source.split_inclusive('\n') {
            at.push(start..start + line.trim_end_matches(['\n', '\r']).len());
            start += line.len();
        }
        let line = |index: usize| at.get(index).map_or("", |at| &source[at.clone()]);

        let mut diff = Self::default();
        // Between the head of a file and its first hunk.
        let mut head = false;
        let mut hunk: Option<Hunk> = None;
        let mut index = 0;
        while index < at.len() {
            let (text, place) = (line(index), at[index].clone());
            index += 1;
            let starts = text.starts_with("diff ");
            let sides = text.starts_with("--- ") && line(index).starts_with("+++ ");
            let sides = sides && hunk.as_ref().is_none_or(|h| h.loose || h.left.0 == 0);
            if starts || (sides && !head) {
                let name = match text.rsplit_once(" b/") {
                    Some((_, name)) if starts => name.trim_end_matches('"'),
                    _ => text.rsplit(' ').next().unwrap_or_default(),
                };
                diff.lines.push(Line {
                    kind: Kind::File(diff.files.len()),
                    old: None,
                    new: None,
                    at: place.clone(),
                });
                diff.files.push(File {
                    name: path(name).to_string(),
                    ..File::default()
                });
                (head, hunk) = (true, None);
            }
            if starts {
                continue;
            }
            if sides {
                let (old, new) = (path(&text[4..]), path(&line(index)[4..]));
                index += 1;
                if let Some(file) = diff.files.last_mut() {
                    file.name = if new == "/dev/null" { old } else { new }.to_string();
                    match (old, new) {
                        ("/dev/null", _) => file.state = "new",
                        (_, "/dev/null") => file.state = "deleted",
                        _ => {}
                    }
                }
                continue;
            }
            if text.starts_with("@@ ") {
                diff.push(Kind::Hunk, (None, None), place);
                (head, hunk) = (false, Some(Hunk::read(text)));
                continue;
            }
            if let Some(open) = &mut hunk {
                let sign = text.as_bytes().first().copied();
                // The end of a mail with a patch in it, and an empty line after the last hunk.
                let ends = open.over() && (text == "-- " || sign.is_none());
                let inside = place.start + usize::from(sign.is_some())..place.end;
                match sign {
                    _ if ends => hunk = None,
                    Some(b'+') => {
                        let numbers = open.step(false, true);
                        diff.push(Kind::Added, numbers, inside);
                        continue;
                    }
                    Some(b'-') => {
                        let numbers = open.step(true, false);
                        diff.push(Kind::Removed, numbers, inside);
                        continue;
                    }
                    Some(b'\\') => {
                        let words = place.end - text[1..].trim_start().len()..place.end;
                        diff.push(Kind::Note, (None, None), words);
                        continue;
                    }
                    Some(b' ') | None => {
                        let numbers = open.step(true, true);
                        diff.push(Kind::Context, numbers, inside);
                        continue;
                    }
                    _ => hunk = None,
                }
            }
            if head {
                let state = match text {
                    _ if text.starts_with("new file") => "new",
                    _ if text.starts_with("deleted file") => "deleted",
                    _ if text.starts_with("rename ") => "renamed",
                    _ if text.starts_with("Binary files") => "binary",
                    _ if text.starts_with("GIT binary") => "binary",
                    _ => continue,
                };
                if let Some(file) = diff.files.last_mut() {
                    file.state = state;
                }
                continue;
            }
            // Changes with no header at all are still changes.
            match text.as_bytes().first() {
                Some(b'+') => diff.push(Kind::Added, (None, None), place.start + 1..place.end),
                Some(b'-') => diff.push(Kind::Removed, (None, None), place.start + 1..place.end),
                Some(_) => diff.push(Kind::Note, (None, None), place),
                None => {}
            }
        }
        let numbers = diff.lines.iter().flat_map(|line| [line.old, line.new]);
        let largest = numbers.flatten().max();
        diff.digits = largest.map_or(0, |largest| largest.to_string().len());
        diff.source = source.to_string();
        diff
    }

    fn push(&mut self, kind: Kind, (old, new): (Option<u32>, Option<u32>), at: Range<usize>) {
        if let Some(file) = self.files.last_mut() {
            match kind {
                Kind::Added => file.added += 1,
                Kind::Removed => file.removed += 1,
                _ => {}
            }
        }
        self.lines.push(Line { kind, old, new, at });
    }

    pub fn text(&self, line: &Line) -> &str {
        self.source.get(line.at.clone()).unwrap_or_default()
    }
}

fn line_height() -> f32 {
    theme::scaled(19.)
}

pub fn draw(ext: &ExtCtx) -> AnyElement {
    let given = ext.value("text");
    let diff = ext.remembered::<Memo<Diff>>().get_from(
        ext.ctx.revision,
        |held| given.as_str() == Some(&held.source),
        || match &*given {
            Value::String(text) => Diff::read(text),
            other => Diff::read(&data::text(other)),
        },
    );
    let count = diff.lines.len();
    let natural = px(count.clamp(1, ROWS) as f32 * line_height());
    let root = slab(theme::border())
        .when(ext.across, |this| this.w_full())
        .min_w(px(0.))
        .max_w_full()
        .bg(theme::pane_bg())
        .overflow_hidden()
        .map(|this| match ext.height() {
            Some(height) => this.h(px(height)).flex_none(),
            None if ext.fills() => this.flex_1().min_h(px(theme::scaled(96.))),
            None => this.h(natural).flex_none(),
        });
    if count == 0 {
        return root
            .justify_center()
            .px_3()
            .child(fixed("no changes", theme::text_faint(), Role::Meta))
            .into_any_element();
    }
    let key = SharedString::from(ext.key.to_string());
    let rows = move |range: Range<usize>, _: &mut gpui::Window, _: &mut gpui::App| {
        range
            .filter_map(|index| Some((index, diff.lines.get(index)?)))
            .map(|(index, line)| match line.kind {
                Kind::File(file) => head(&diff.files[file]),
                _ => body(&key, &diff, index, line),
            })
            .collect::<Vec<_>>()
    };
    root.child(crate::ui::kit::scroll_area(
        uniform_list(ext.eid("diff"), count, rows)
            .flex_1()
            .min_h(px(0.)),
    ))
    .into_any_element()
}

fn head(file: &File) -> AnyElement {
    let count = |sign: char, count: usize, ink: Rgba| {
        (count > 0).then(|| fixed(format!("{sign}{count}"), ink, Role::Micro).flex_none())
    };
    div()
        .flex()
        .w_full()
        .h(px(line_height()))
        .items_center()
        .gap_2()
        .px_2()
        .bg(theme::surface_raised())
        .children(icon("file", theme::text_muted()).map(|icon| div().flex_none().child(icon)))
        // The end of a path says more than its start.
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis_start()
                .font_family(theme::MONO_FONT)
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(font(Role::Meta))
                .text_color(theme::text())
                .child(SharedString::from(clip(&file.name, LONG))),
        )
        .children(
            (!file.state.is_empty())
                .then(|| fixed(file.state, theme::text_faint(), Role::Micro).flex_none()),
        )
        .children(count('+', file.added, theme::success()))
        .children(count('\u{2212}', file.removed, theme::danger()))
        .into_any_element()
}

fn body(key: &SharedString, diff: &Diff, index: usize, line: &Line) -> AnyElement {
    let (ink, sign, ground) = match line.kind {
        Kind::Added => (theme::success(), "+", Some(theme::success_soft())),
        Kind::Removed => (theme::danger(), "\u{2212}", Some(theme::danger_soft())),
        Kind::Hunk => (theme::info(), "", Some(theme::info_soft())),
        _ => (theme::text_faint(), "", None),
    };
    let words = match line.kind {
        Kind::Hunk => theme::text_muted(),
        Kind::Note | Kind::File(_) => theme::text_faint(),
        _ => theme::text(),
    };
    let text = diff.text(line);
    let long = text.len() > 60;
    let text = SharedString::from(clip(text, LONG).replace('\t', "    ").replace('\r', ""));
    // A number of the fixed font is 0.62 of its size wide.
    let wide = diff.digits.min(7) as f32 * f32::from(font(Role::Micro)) * 0.62 + 6.0;
    let number = |number: Option<u32>| {
        let number = number.map(|number| number.to_string()).unwrap_or_default();
        div()
            .flex()
            .flex_none()
            .justify_end()
            .w(px(wide))
            .overflow_hidden()
            .text_size(font(Role::Micro))
            .text_color(theme::text_faint())
            .child(SharedString::from(number))
    };
    let numbered = matches!(line.kind, Kind::Added | Kind::Removed | Kind::Context);
    let columns = numbered && diff.digits > 0;
    div()
        .id(eid2("space-diff", key, index))
        .flex()
        .w_full()
        .h(px(line_height()))
        .items_center()
        .gap_1()
        .px_1()
        .font_family(theme::MONO_FONT)
        .text_size(font(Role::Label))
        .when_some(ground, |this, ground| this.bg(ground))
        .children(columns.then(|| number(line.old)))
        .children(columns.then(|| number(line.new)))
        .children(numbered.then(|| {
            div()
                .flex_none()
                .w(px(theme::scaled(12.)))
                .pl_1()
                .text_color(ink)
                .child(sign)
        }))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .when(!numbered, |this| this.pl_1())
                .text_color(words)
                .child(text.clone()),
        )
        // Long enough to be cut in a narrow panel.
        .when(long, |this| {
            this.tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
        })
        .into_any_element()
}
