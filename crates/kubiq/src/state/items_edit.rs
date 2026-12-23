//! The title or the text of an item while the user edits it in the preview.
//!
//! A provider keeps a text as markdown or as HTML. Markdown is edited as it is. HTML is edited
//! only when it is lines of plain words: those lines, written again, give the same HTML. Any other
//! HTML has something that the field cannot show, so an edit would lose it.

use kubiq_proto::providers::{Action, BodyFormat, ItemRef};
use kubiq_proto::tasksrc::Revision;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditPart {
    Title,
    Body,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Editing {
    pub item: ItemRef,
    pub part: EditPart,
    /// What the item had when the edit began, as the provider keeps it.
    pub was: String,
    /// How a text goes back. It is the one of the start, whatever the item has later.
    pub style: TextStyle,
    /// The item that `was` is from.
    pub revision: Revision,
    /// What is typed, while another item is on screen. The field has it otherwise.
    pub text: String,
}

/// What the item has under an edit: the value that the preview shows, and the version it is from.
/// *Save* is about this one, so a change that nobody saw is a conflict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Base {
    pub value: String,
    pub revision: Revision,
    /// Somebody changed the value since the edit began.
    pub changed: bool,
}

/// What was typed under an item and is not at the provider yet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Typed {
    pub comment: String,
    pub step: String,
    pub edit: Option<Editing>,
}

impl Editing {
    /// Whether a write of this action sends this edit.
    pub fn sends(&self, item: &ItemRef, action: Action) -> bool {
        let own = match self.part {
            EditPart::Title => Action::Title,
            EditPart::Body => Action::Body,
        };
        self.item == *item && own == action
    }

    /// The body to write for what is typed. `None` when it is what the item has, by `was`.
    pub fn body(&self, typed: &str, was: &str) -> Option<String> {
        let was = match self.style {
            TextStyle::Markdown => was.replace("\r\n", "\n"),
            _ => was.trim().to_string(),
        };
        let body = stored(typed, self.style);
        (body != was).then_some(body)
    }
}

impl Typed {
    /// A write of `action` arrived, with `sent` as its text. Only that text goes away: words that
    /// were typed after it stay. `now` is what the item has now, at `revision`.
    pub fn arrived(&mut self, action: Action, sent: &str, now: &str, revision: &Revision) {
        let field = match action {
            Action::Comment => &mut self.comment,
            Action::CreateStep => &mut self.step,
            Action::Title | Action::Body => {
                let part = if action == Action::Title {
                    EditPart::Title
                } else {
                    EditPart::Body
                };
                if let Some(edit) = self.edit.as_mut().filter(|edit| edit.part == part) {
                    if edit.text == sent {
                        self.edit = None;
                    } else {
                        edit.was = now.into();
                        edit.revision = revision.clone();
                    }
                }
                return;
            }
            _ => return,
        };
        if field.trim() == sent {
            field.clear();
        }
    }
}

/// How a text goes back to the provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextStyle {
    Markdown,
    /// HTML with each line in one element.
    Lines(&'static str),
    /// HTML with a break between the lines.
    Breaks,
}

/// The text for the field, and its way back. `None` is HTML that the field cannot keep.
pub fn editable(source: &str, format: BodyFormat) -> Option<(String, TextStyle)> {
    if format == BodyFormat::Markdown {
        return Some((source.replace("\r\n", "\n"), TextStyle::Markdown));
    }
    let source = source.trim();
    let style = if source.is_empty() || source.starts_with("<div>") {
        TextStyle::Lines("div")
    } else if source.starts_with("<p>") {
        TextStyle::Lines("p")
    } else {
        TextStyle::Breaks
    };
    let marked = match style {
        TextStyle::Lines(tag) => source
            .replace(&format!("</{tag}><{tag}>"), "\n")
            .replace(&format!("<{tag}>"), "")
            .replace(&format!("</{tag}>"), "")
            .replace("<br>", ""),
        _ => source.replace("<br>", "\n"),
    };
    // `&amp;` is last, or it would make new entities.
    let text = marked
        .replace("&nbsp;", "\u{a0}")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    (stored(&text, style) == source).then_some((text, style))
}

/// The text as the provider keeps it.
pub fn stored(text: &str, style: TextStyle) -> String {
    if style == TextStyle::Markdown {
        return text.to_string();
    }
    if text.trim().is_empty() {
        return String::new();
    }
    let words = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\u{a0}', "&nbsp;");
    match style {
        TextStyle::Lines(tag) => words
            .split('\n')
            .map(|line| {
                let line = if line.is_empty() { "<br>" } else { line };
                format!("<{tag}>{line}</{tag}>")
            })
            .collect(),
        _ => words.replace('\n', "<br>"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(source: &str) -> Option<String> {
        let (text, style) = editable(source, BodyFormat::Html)?;
        assert_eq!(stored(&text, style), source, "an unchanged text goes back");
        Some(text)
    }

    #[test]
    fn plain_lines_of_html_can_be_edited() {
        for (source, text) in [
            ("", ""),
            (
                "<div>One &amp; two</div><div><br></div><div>&lt;b&gt;</div>",
                "One & two\n\n<b>",
            ),
            ("<p>One</p><p>Two&nbsp;</p>", "One\nTwo\u{a0}"),
            ("One<br><br>&amp;lt;", "One\n\n&lt;"),
        ] {
            assert_eq!(html(source).as_deref(), Some(text));
        }
    }

    #[test]
    fn html_that_would_lose_something_cannot() {
        for source in [
            "<div>One <b>two</b></div>",
            "<div style=\"color:red\">One</div>",
            "<div>One<br></div>",
            "<div><div>One</div></div>",
            "<p>One</p>\n<p>Two</p>",
            "<ul><li>One</li></ul>",
            "One &quot;two&quot;",
            "<img src=x>",
        ] {
            assert_eq!(html(source), None, "{source}");
        }
    }

    #[test]
    fn typed_markup_stays_words() {
        let typed = stored("<script>x</script>", TextStyle::Lines("div"));
        assert_eq!(typed, "<div>&lt;script&gt;x&lt;/script&gt;</div>");
    }
}
