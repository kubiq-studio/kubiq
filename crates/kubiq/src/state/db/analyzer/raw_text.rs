//! A plan's raw text as the Raw views draw it, on a SQL tab and in the analyzer. It is made once,
//! with the plan, and not on each frame.

use gpui::SharedString;
use kubiq_db::pg::plan::Format;
use kubiq_db::pg::plan::read::detect;
use std::sync::Arc;

/// The largest text drawn as selectable text. A larger one is drawn line by line.
pub const SELECTABLE: usize = 1024 * 1024;

/// The engine's exact output, and the text shown for it.
#[derive(Clone, Debug, Default)]
pub struct RawText {
    /// What **Copy** puts on the clipboard: the engine's output, byte for byte.
    pub exact: SharedString,
    pub shown: Shown,
}

#[derive(Clone, Debug)]
pub enum Shown {
    /// A fenced code block for the selectable text view.
    Selectable(SharedString),
    /// The lines of a text over [`SELECTABLE`], and the place of the longest one.
    Lines(Arc<[SharedString]>, usize),
}

impl Default for Shown {
    fn default() -> Self {
        Shown::Selectable(SharedString::default())
    }
}

impl RawText {
    pub fn new(raw: &str) -> Self {
        let (text, lang) = display(raw);
        let shown = if text.len() <= SELECTABLE {
            Shown::Selectable(fenced(&text, lang).into())
        } else {
            let lines: Arc<[SharedString]> = text.lines().map(|l| l.to_string().into()).collect();
            let longest = (0..lines.len())
                .max_by_key(|i| lines[*i].len())
                .unwrap_or(0);
            Shown::Lines(lines, longest)
        };
        Self {
            exact: raw.to_string().into(),
            shown,
        }
    }
}

/// The text to read, and its language: JSON pretty-printed, a showplan with one element on each
/// line, any other plan as it came.
fn display(raw: &str) -> (String, &'static str) {
    if let Some(json) = serde_json::from_str::<serde_json::Value>(raw)
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
    {
        return (json, "json");
    }
    if kubiq_db::mssql::plan::is_showplan(raw) {
        return (kubiq_db::mssql::plan::xml::pretty(raw), "xml");
    }
    let lang = match detect(raw) {
        Format::Xml => "xml",
        Format::Yaml => "yaml",
        Format::Json | Format::Text => "text",
    };
    (raw.to_string(), lang)
}

/// A fence the text itself does not close.
fn fenced(text: &str, lang: &str) -> String {
    let mut fence = "```".to_string();
    while text.contains(&fence) {
        fence.push('`');
    }
    format!("{fence}{lang}\n{text}\n{fence}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selectable(t: &RawText) -> &str {
        match &t.shown {
            Shown::Selectable(s) => s,
            Shown::Lines(..) => panic!("not selectable"),
        }
    }

    #[test]
    fn the_copy_is_the_exact_output_and_the_text_is_readable() {
        let xml = "<ShowPlanXML><BatchSequence><Batch/></BatchSequence></ShowPlanXML>";
        let t = RawText::new(xml);
        assert_eq!(t.exact.as_ref(), xml);
        assert_eq!(
            selectable(&t),
            "```xml\n<ShowPlanXML>\n  <BatchSequence>\n    <Batch/>\n  </BatchSequence>\n\
             </ShowPlanXML>\n```"
        );
        let t = RawText::new("[{\"Plan\":{}}]");
        assert_eq!(t.exact.as_ref(), "[{\"Plan\":{}}]");
        assert!(selectable(&t).contains("\n    \"Plan\": {}\n"));
        // MySQL's tree keeps its indentation, and a fence in the text does not end the block
        let tree = "-> Filter: (a = '```')\n    -> Table scan on t";
        assert_eq!(
            selectable(&RawText::new(tree)),
            format!("````text\n{tree}\n````")
        );
    }

    #[test]
    fn a_large_text_is_drawn_by_lines_and_copied_whole() {
        let big = format!(
            "<ShowPlanXML>{}</ShowPlanXML>",
            "<RelOp NodeId=\"1\"/>".repeat(SELECTABLE / 20)
        );
        let t = RawText::new(&big);
        assert_eq!(t.exact.as_ref(), big);
        let Shown::Lines(lines, longest) = &t.shown else {
            panic!("selectable")
        };
        assert_eq!(lines.len(), SELECTABLE / 20 + 2);
        assert_eq!(lines[*longest].as_ref(), "  <RelOp NodeId=\"1\"/>");
    }
}
