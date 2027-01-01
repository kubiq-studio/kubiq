//! A Plotly figure that a notebook printed, as data. [`from_json`] reads
//! `application/vnd.plotly.v1+json`. [`from_html`] takes the same data out of the page that
//! `fig.to_html()` writes: it reads the arguments of `Plotly.newPlot` and runs nothing.
//!
//! Only the data, the layout and the frames are kept. The `config` of the notebook is not: it can
//! name servers.

use crate::html::{self, Token};
use crate::json::{self, Json, Style};

/// The MIME type of a figure.
pub const MIME: &str = "application/vnd.plotly.v1+json";
/// The largest figure that is read.
pub const MAX_BYTES: usize = 32 * 1024 * 1024;
/// Trace types that are counted by name. The others are counted as `other`.
const MAX_KINDS: usize = 50;
/// Calls of `newPlot` that are read in one page. Each can read the page to its end.
const MAX_CALLS: usize = 16;
/// The trace types on a map.
const MAPS: [&str; 8] = [
    "choropleth",
    "scattergeo",
    "scattermap",
    "densitymap",
    "choroplethmap",
    "scattermapbox",
    "densitymapbox",
    "choroplethmapbox",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Figure {
    /// `{"data": […], "layout": {…}, "frames": […]}`, strict JSON.
    pub json: String,
    /// The title, without its markup.
    pub title: Option<String>,
    /// How many traces there are of each type, in the order of their first one.
    pub traces: Vec<(String, usize)>,
}

impl Figure {
    /// The figure of an output's MIME bundle.
    pub fn of(bundle: &[(String, String)]) -> Option<Figure> {
        let get = |mime: &str| {
            bundle
                .iter()
                .find(|(m, _)| m == mime)
                .map(|(_, v)| v.as_str())
        };
        get(MIME)
            .and_then(from_json)
            .or_else(|| get("text/html").and_then(from_html))
    }

    pub fn count(&self) -> usize {
        self.traces.iter().map(|(_, count)| count).sum()
    }

    /// One line on what the chart draws: `3 traces: 2 scatter, 1 bar`.
    pub fn facts(&self) -> String {
        let count = self.count();
        let kinds: Vec<String> = self
            .traces
            .iter()
            .map(|(kind, count)| format!("{count} {kind}"))
            .collect();
        match (count, self.traces.len()) {
            (0, _) => "No traces".to_string(),
            (1, _) => format!("1 trace: {}", self.traces[0].0),
            (_, 1) => format!("{count} traces: {}", self.traces[0].0),
            _ => format!("{count} traces: {}", kinds.join(", ")),
        }
    }

    /// Whether a trace is on a map. Its outlines and tiles are on the internet.
    pub fn on_a_map(&self) -> bool {
        self.traces
            .iter()
            .any(|(kind, _)| MAPS.contains(&kind.as_str()))
    }
}

/// The figure of an `application/vnd.plotly.v1+json` text.
pub fn from_json(text: &str) -> Option<Figure> {
    if text.len() > MAX_BYTES {
        return None;
    }
    let root = json::parse(text).ok()?;
    let take = |key: &str| root.get(key).cloned();
    figure(take("data")?, take("layout"), take("frames"))
}

/// The figure of a page that `fig.to_html()` or `fig.show()` wrote. `None` for a page that draws
/// no chart or several, or that calls `newPlot` more than [`MAX_CALLS`] times.
pub fn from_html(source: &str) -> Option<Figure> {
    // The page can hold the whole library. Its own limit is higher for that reason.
    if source.len() > 2 * MAX_BYTES || !source.contains("Plotly.newPlot") {
        return None;
    }
    let mut found = None;
    let mut calls = 0;
    for token in html::tokens(source) {
        let Token::Raw("script", script) = token else {
            continue;
        };
        // The library names `newPlot` too, but never as a call on `Plotly` with a figure.
        for (at, call) in script.match_indices("Plotly.newPlot(") {
            calls += 1;
            if calls > MAX_CALLS {
                return None;
            }
            let rest = &script[at + call.len()..];
            let Some((_, rest)) = argument(rest) else {
                continue;
            };
            let Some((data @ Json::Arr(_), rest)) = argument(rest) else {
                continue;
            };
            let layout = argument(rest).map(|(layout, _)| layout);
            let frames = script[at..]
                .split_once("Plotly.addFrames(")
                .and_then(|(_, rest)| argument(rest))
                .and_then(|(_, rest)| argument(rest))
                .map(|(frames, _)| frames);
            if found.is_some() {
                return None;
            }
            found = figure(data, layout, frames);
        }
    }
    found
}

/// The next argument of a call, when it is a JSON value, and the text after it.
fn argument(text: &str) -> Option<(Json, &str)> {
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
    let end = value_end(text)?;
    let value = json::parse(&text[..end]).ok()?;
    Some((value, &text[end..]))
}

/// Where the JSON value at the start of `text` ends: a string, an array or an object.
fn value_end(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for (at, byte) in text.bytes().enumerate() {
        if quoted {
            match byte {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => quoted = false,
                _ => {}
            }
        } else {
            match byte {
                b'"' => quoted = true,
                b'[' | b'{' => depth += 1,
                b']' | b'}' => depth = depth.checked_sub(1)?,
                _ if depth == 0 => return None,
                _ => {}
            }
        }
        if depth == 0 && !quoted {
            return Some(at + 1);
        }
    }
    None
}

fn figure(data: Json, layout: Option<Json>, frames: Option<Json>) -> Option<Figure> {
    let mut traces: Vec<(String, usize)> = Vec::new();
    for trace in data.as_array()? {
        let kind = trace
            .get("type")
            .and_then(Json::as_str)
            .unwrap_or("scatter");
        let mut kind: String = kind.chars().take(40).collect();
        let mut at = traces.iter().position(|(known, _)| *known == kind);
        // A map keeps its name: what it loads depends on it.
        if at.is_none() && traces.len() >= MAX_KINDS && !MAPS.contains(&kind.as_str()) {
            kind = "other".into();
            at = traces.iter().position(|(known, _)| *known == kind);
        }
        match at {
            Some(at) => traces[at].1 += 1,
            None => traces.push((kind, 1)),
        }
    }
    let layout = layout.filter(|layout| matches!(layout, Json::Obj(_)));
    let title = layout.as_ref().and_then(|layout| layout.get("title"));
    let title = title
        .and_then(|title| title.as_str().or_else(|| title.get("text")?.as_str()))
        .map(|title| {
            html::text(title)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|title| !title.is_empty());
    let mut root = vec![
        ("data".to_string(), data),
        (
            "layout".to_string(),
            layout.unwrap_or(Json::Obj(Vec::new())),
        ),
    ];
    if let Some(frames @ Json::Arr(_)) = frames {
        root.push(("frames".to_string(), frames));
    }
    let mut root = Json::Obj(root);
    strict(&mut root);
    let style = Style {
        indent: None,
        trailing_newline: false,
    };
    Some(Figure {
        json: json::write(&root, style),
        title,
        traces,
    })
}

/// Python writes `NaN` and `Infinity`, which JSON does not have. Plotly draws `null` as a gap.
fn strict(value: &mut Json) {
    match value {
        Json::Num(text) if !text.ends_with(|c: char| c.is_ascii_digit()) => *value = Json::Null,
        Json::Arr(items) => items.iter_mut().for_each(strict),
        Json::Obj(pairs) => pairs.iter_mut().for_each(|(_, value)| strict(value)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plotly_express_figure() {
        let f = from_json(include_str!("../fixtures/figure.json")).unwrap();
        assert_eq!(f.title.as_deref(), Some("Sales by shop"));
        assert_eq!(
            f.traces,
            [("bar".to_string(), 1), ("scatter".to_string(), 1)]
        );
        assert_eq!(f.facts(), "2 traces: 1 bar, 1 scatter");
        assert!(f.json.starts_with(r#"{"data":["#) && f.json.contains(r#""bdata":"AwU=""#));
        assert!(!f.on_a_map());
    }

    /// The name of the trace closes the script, a string and a comment.
    #[test]
    fn a_page_gives_its_data_and_no_script() {
        let f = from_html(include_str!("../fixtures/figure.html")).unwrap();
        assert_eq!(f.title.as_deref(), Some("Line"));
        assert_eq!(f.facts(), "1 trace: scatter");
        let data = json::parse(&f.json).unwrap();
        let name = data.get("data").unwrap().as_array().unwrap()[0].get("name");
        assert_eq!(name.and_then(Json::as_str), Some("</script> ; ) \" ' // x"));
        assert!(!f.json.contains("responsive"), "the config is not taken");
    }

    #[test]
    fn frames_come_along() {
        let html = r#"<script>Plotly.newPlot("i", [{"y":[1,NaN]}], {"title":"T"}, {}).then(function(){
            Plotly.addFrames('i', [{"name":"1"}]); Plotly.addFrames("i", [{"name":"2"}]);})</script>"#;
        // The first call has a quote that JSON does not know, so its frames are not read.
        assert!(!from_html(html).unwrap().json.contains("frames"));
        let html = html.replace("'i'", "\"i\"");
        let f = from_html(&html).unwrap();
        assert_eq!(
            f.json,
            r#"{"data":[{"y":[1,null]}],"layout":{"title":"T"},"frames":[{"name":"1"}]}"#
        );
    }

    #[test]
    fn what_is_not_one_chart() {
        let one = "<script>Plotly.newPlot(\"i\", [], {})</script>";
        assert!(from_html(one).is_some());
        assert_eq!(from_html(&format!("{one}{one}")), None);
        assert_eq!(
            from_html("<script>Plotly.newPlot(\"i\", steal(), {})</script>"),
            None
        );
        assert_eq!(from_html("<p>Plotly.newPlot(\"i\", [], {})</p>"), None);
        assert_eq!(from_json("[1]"), None);
        assert_eq!(from_json(r#"{"data":1}"#), None);
        let html = include_str!("../fixtures/figure.html");
        for (at, _) in html.char_indices() {
            let _ = from_html(&html[..at]);
        }
        assert_eq!(
            from_json(&format!("{{\"data\":{}", "[".repeat(100_000))),
            None
        );
    }

    #[test]
    fn trace_types_are_counted_up_to_a_limit() {
        let long = "k".repeat(100);
        let mut kinds: Vec<String> = vec![format!("{long}1"), format!("{long}2")];
        kinds.extend((0..2_000).map(|n| format!("t{n}")));
        kinds.push("scattergeo".into());
        let data: Vec<String> = kinds
            .iter()
            .map(|k| format!(r#"{{"type":"{k}"}}"#))
            .collect();
        let f = from_json(&format!(r#"{{"data":[{}]}}"#, data.join(","))).unwrap();
        assert_eq!(f.traces[0], ("k".repeat(40), 2), "the cut names are one");
        assert_eq!(f.traces.len(), MAX_KINDS + 2);
        assert_eq!(f.traces[MAX_KINDS], ("other".to_string(), 1_951));
        assert_eq!(f.count(), kinds.len());
        assert!(f.on_a_map(), "a map is seen after the limit too");
    }

    #[test]
    fn a_page_of_calls_is_read_up_to_a_limit() {
        let one = "Plotly.newPlot(\"i\", [], {});";
        let open = "Plotly.newPlot([";
        let page = |n: usize| format!("<script>{}</script>", one.to_string() + &open.repeat(n));
        assert!(from_html(&page(MAX_CALLS - 1)).is_some());
        assert_eq!(from_html(&page(MAX_CALLS)), None);
        // Across scripts too.
        assert_eq!(from_html(&page(MAX_CALLS / 2).repeat(2)), None);
    }

    #[test]
    fn maps() {
        let on = |kind: &str| {
            from_json(&format!(r#"{{"data":[{{"type":"{kind}"}}]}}"#))
                .unwrap()
                .on_a_map()
        };
        assert!(on("choropleth") && on("scattergeo") && on("scattermap") && on("densitymapbox"));
        assert!(!on("heatmap") && !on("scatter") && !on("treemap"));
    }
}
