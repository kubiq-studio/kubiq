//! A response body, made ready to draw. [`prepare`] runs off the main thread.

use std::collections::HashSet;
use std::sync::Arc;

use gpui::{Image, ImageFormat};
use kubiq_proto::api::{Pair, ResponseView};

use super::json::JsonTree;

/// The most of a body the tab draws.
pub const SHOWN_MAX: usize = 5 * 1024 * 1024;
/// A text longer than this is drawn with no highlight.
const HIGHLIGHT_MAX: usize = 512 * 1024;
/// A longer line is broken for display. A one-line body of some megabytes stops the text layout.
const LINE_MAX: usize = 4_000;

#[derive(Clone)]
pub enum BodyKind {
    Empty,
    Json(Arc<JsonTree>),
    Text,
    Image(Arc<Image>),
    /// Drawn as its size alone.
    Binary,
}

/// What the Body subtab draws.
#[derive(Clone)]
pub struct BodyView {
    pub kind: BodyKind,
    /// The body as text, for Raw. Empty for an image and a binary body.
    pub text: Arc<str>,
    /// Whether `text` is not all of the body.
    pub cut: bool,
    /// Whether `text` is the body's own characters, with none replaced.
    pub utf8: bool,
    /// Whether a long line of `text` was broken.
    pub wrapped: bool,
    /// The highlighter's language for `text`.
    pub language: &'static str,
    /// The tree nodes that start shut.
    pub shut: HashSet<usize>,
}

/// The header's value, by a name in any case.
pub fn header<'a>(headers: &'a [Pair], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|pair| pair.name.eq_ignore_ascii_case(name))
        .map(|pair| pair.value.as_str())
}

/// The file name offered for a download: the one the server gives, else the last part of the URL,
/// with an extension from the content type when the name has none.
pub fn download_name(url: &str, headers: &[Pair]) -> String {
    let given = header(headers, "content-disposition").and_then(|value| {
        value.split(';').find_map(|part| {
            let (name, value) = part.trim().split_once('=')?;
            name.trim()
                .eq_ignore_ascii_case("filename")
                .then(|| value.trim().trim_matches('"').to_string())
        })
    });
    let last = || {
        let path = url.split(['?', '#']).next().unwrap_or("");
        let path = path.split_once("://").map_or(path, |(_, rest)| rest);
        path.split_once('/')
            .and_then(|(_, path)| path.trim_end_matches('/').rsplit('/').next())
            .unwrap_or("")
            .to_string()
    };
    // A server's name is a name alone, never a place.
    let clean = |name: String| -> String {
        let name = name.rsplit(['/', '\\']).next().unwrap_or("");
        name.chars()
            .filter(|ch| !ch.is_control() && !r#"<>:"|?*"#.contains(*ch))
            .collect::<String>()
            .trim_matches(['.', ' '])
            .to_string()
    };
    let name = match given.map(clean).filter(|name| !name.is_empty()) {
        Some(name) => name,
        None => clean(last()),
    };
    let name = match name.is_empty() {
        true => "response".to_string(),
        false => name,
    };
    if name.contains('.') {
        return name;
    }
    let mime = header(headers, "content-type")
        .and_then(|value| value.split(';').next())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let extension = match mime.as_str() {
        mime if mime.contains("json") => "json",
        "image/svg+xml" => "svg",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        "text/csv" => "csv",
        mime if mime.contains("html") => "html",
        mime if mime.contains("xml") => "xml",
        mime if mime.contains("yaml") => "yml",
        mime if mime.starts_with("text/") => "txt",
        _ => "bin",
    };
    format!("{name}.{extension}")
}

fn image_format(mime: &str) -> Option<ImageFormat> {
    Some(match mime {
        "image/png" => ImageFormat::Png,
        "image/jpeg" | "image/jpg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        "image/webp" => ImageFormat::Webp,
        "image/bmp" => ImageFormat::Bmp,
        "image/svg+xml" => ImageFormat::Svg,
        _ => return None,
    })
}

/// Classify a body and build what draws it.
pub fn prepare(response: &ResponseView) -> BodyView {
    let bytes = response.body.as_slice();
    let mut view = BodyView {
        kind: BodyKind::Empty,
        text: "".into(),
        cut: false,
        utf8: true,
        wrapped: false,
        language: "text",
        shut: HashSet::new(),
    };
    if bytes.is_empty() {
        return view;
    }
    let mime = header(&response.headers, "content-type")
        .and_then(|value| value.split(';').next())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if let Some(format) = image_format(&mime) {
        view.kind = match response.truncated {
            true => BodyKind::Binary,
            false => BodyKind::Image(Arc::new(Image::from_bytes(format, bytes.to_vec()))),
        };
        return view;
    }
    let shown = &bytes[..bytes.len().min(SHOWN_MAX)];
    let texty = mime.starts_with("text/")
        || ["json", "xml", "javascript", "yaml", "x-www-form-urlencoded"]
            .iter()
            .any(|part| mime.contains(part));
    let text = match std::str::from_utf8(shown) {
        Ok(text) => text.to_string(),
        // A cut can fall inside a character.
        Err(error) if error.error_len().is_none() => {
            String::from_utf8_lossy(&shown[..error.valid_up_to()]).into_owned()
        }
        Err(_) if texty => {
            view.utf8 = false;
            String::from_utf8_lossy(shown).into_owned()
        }
        Err(_) => {
            view.kind = BodyKind::Binary;
            return view;
        }
    };
    if !texty && text.contains('\0') {
        view.kind = BodyKind::Binary;
        return view;
    }
    view.cut = response.truncated || bytes.len() > SHOWN_MAX;
    let looks_json = matches!(text.trim_start().as_bytes().first(), Some(b'{' | b'['));
    let json = mime.contains("json") || (mime.is_empty() || mime == "text/plain") && looks_json;
    view.language = match () {
        _ if text.len() > HIGHLIGHT_MAX => "text",
        _ if json => "json",
        _ if mime.contains("html") => "html",
        _ if mime.contains("javascript") => "javascript",
        _ if mime.contains("css") => "css",
        _ if mime.contains("yaml") => "yaml",
        _ => "text",
    };
    view.kind = BodyKind::Text;
    let whole: Arc<str> = text.into();
    if json
        && !view.cut
        && let Some(tree) = JsonTree::parse(whole.clone())
    {
        view.shut = tree.first_shut();
        view.kind = BodyKind::Json(Arc::new(tree));
    }
    (view.text, view.wrapped) = broken(whole);
    view
}

/// The text with each over-long line broken, and whether one was.
fn broken(text: Arc<str>) -> (Arc<str>, bool) {
    if text.lines().all(|line| line.len() <= LINE_MAX) {
        return (text, false);
    }
    let mut out = String::with_capacity(text.len() + text.len() / LINE_MAX + 1);
    for line in text.split_inclusive('\n') {
        for (at, ch) in line.chars().enumerate() {
            if at > 0 && at % LINE_MAX == 0 {
                out.push('\n');
            }
            out.push(ch);
        }
    }
    (out.into(), true)
}

/// A size for the status row.
pub fn size_label(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

/// A duration for the status row.
pub fn time_label(ms: u64) -> String {
    match ms {
        0..1000 => format!("{ms} ms"),
        _ => format!("{:.2} s", ms as f64 / 1000.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(mime: &str, body: &[u8]) -> ResponseView {
        ResponseView {
            headers: vec![Pair::new("Content-Type", mime)],
            body: body.to_vec(),
            size: body.len() as u64,
            ..Default::default()
        }
    }

    #[test]
    fn a_body_is_drawn_by_what_it_is() {
        let json = prepare(&response("application/json; charset=utf-8", b"{\"a\":1}"));
        assert!(matches!(json.kind, BodyKind::Json(_)));
        assert_eq!(json.language, "json");
        // It says JSON and is not: the text is still there.
        let bad = prepare(&response("application/json", b"<html>"));
        assert!(matches!(bad.kind, BodyKind::Text));
        assert_eq!(&*bad.text, "<html>");
        assert!(matches!(
            prepare(&response("image/png", &[0x89, 0x50])).kind,
            BodyKind::Image(_)
        ));
        assert!(matches!(
            prepare(&response("application/octet-stream", &[0xff, 0, 1])).kind,
            BodyKind::Binary
        ));
        assert!(matches!(
            prepare(&response("text/plain", b"")).kind,
            BodyKind::Empty
        ));
    }

    #[test]
    fn a_large_body_is_cut_on_a_character_and_its_long_line_is_broken() {
        let mut body = vec![b'a'; SHOWN_MAX - 1];
        body.extend("\u{e9}".as_bytes());
        let view = prepare(&response("text/plain", &body));
        assert!(view.cut);
        assert!(view.wrapped);
        assert!(!view.text.contains('\u{fffd}'));
        assert!(view.text.lines().all(|line| line.len() <= LINE_MAX));
    }
}
