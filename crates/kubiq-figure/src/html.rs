//! What an `html` figure may contain. A pure check, with no parser behind it.
//!
//! **The figure is a still picture of one string.** It runs no script, it reads no address outside
//! itself, and no field in it works. The host makes this check when the agent draws, so the agent
//! hears the reason in the same turn. The interface makes it again before it draws, because a figure
//! can come from another host.
//!
//! **It is also the memory limit of the engine.** A failed allocation stops the whole process, and
//! nothing can catch it. A page of 100 bytes can ask for ten million grid tracks, so each number
//! that sets a count or a length has a limit here.
//!
//! The scan reads tags as the HTML tokenizer does. What it does not know, it refuses. It refuses
//! also what a browser and an engine can read in two ways, such as a comment with `--!>`.

use std::collections::HashMap;

use crate::model::SOURCE_MAX;

/// The most elements of one page.
pub const ELEMENTS_MAX: usize = 2000;
/// The deepest nesting of elements.
const DEPTH_MAX: usize = 100;
/// The largest number in a style or in an attribute.
const NUMBER_MAX: f64 = 10_000.0;
/// The largest number that multiplies the size of the text or of the page.
const FACTOR_MAX: f64 = 100.0;
/// The largest percentage, of the page or of the parent.
const SHARE_MAX: f64 = 1000.0;
/// The most tracks of one `repeat`, the last line of a grid, and the most cells that one cell spans.
const TRACKS_MAX: f64 = 200.0;
/// The longest value of a property, with its `var()` replaced.
const VALUE_MAX: usize = 8_000;
/// The most parts of a list, such as shadows. The engine draws the text again for each shadow.
const PARTS_MAX: usize = 8;
/// The longest chain of `var()`.
const CHAIN_MAX: usize = 50;
/// A value up to this length costs nothing that matters.
const VALUE_FREE: usize = 200;
/// The most characters of long values, times the elements. Each element can hold its own copy.
const COPIES_MAX: usize = 3_000_000;
/// The deepest nesting of blocks and of functions in a style.
const NESTING_MAX: usize = 16;
/// The most pixels of all the `data:` images. Each one takes four bytes when it is drawn.
const PIXELS_MAX: u64 = 8_000_000;

/// The elements of a page: text, structure, lists, tables and images.
const ELEMENTS: &[&str] = &[
    "html",
    "head",
    "title",
    "meta",
    "style",
    "body",
    "div",
    "span",
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "footer",
    "main",
    "nav",
    "section",
    "article",
    "aside",
    "address",
    "hgroup",
    "figure",
    "figcaption",
    "blockquote",
    "pre",
    "hr",
    "br",
    "wbr",
    "ul",
    "ol",
    "li",
    "menu",
    "dl",
    "dt",
    "dd",
    "table",
    "caption",
    "colgroup",
    "col",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "th",
    "td",
    "a",
    "abbr",
    "b",
    "bdi",
    "bdo",
    "cite",
    "code",
    "data",
    "del",
    "dfn",
    "em",
    "i",
    "ins",
    "kbd",
    "mark",
    "q",
    "s",
    "samp",
    "small",
    "strong",
    "sub",
    "sup",
    "time",
    "u",
    "var",
    "center",
    "big",
    "details",
    "summary",
    "img",
];

/// The elements that have no content and no end tag.
const VOID: &[&str] = &["meta", "hr", "br", "wbr", "col", "img"];

const CONTROLS: &[&str] = &[
    "form", "input", "button", "select", "option", "optgroup", "textarea", "datalist", "output",
    "fieldset", "legend", "label", "progress", "meter", "dialog",
];

/// The attributes that name something to load.
const LOADS: &[&str] = &[
    "src",
    "srcset",
    "poster",
    "background",
    "data",
    "action",
    "formaction",
    "ping",
    "manifest",
    "srcdoc",
];

/// The attributes that set a length or a count.
const NUMBERS: &[&str] = &[
    "width",
    "height",
    "border",
    "cellpadding",
    "cellspacing",
    "size",
    "start",
    "value",
    "hspace",
    "vspace",
    "rows",
    "cols",
];

const SPANS: &[&str] = &["colspan", "rowspan", "span"];

/// The at-rules that load nothing.
const AT_RULES: &[&str] = &[
    "media",
    "supports",
    "layer",
    "container",
    "keyframes",
    "charset",
];

/// The functions that load something, or that bring in text which this check does not read.
const FUNCTIONS: &[&str] = &[
    "image",
    "image-set",
    "-webkit-image-set",
    "cross-fade",
    "-webkit-cross-fade",
    "src",
    "attr",
    "element",
    "expression",
    "env",
    "paint",
    "symbols",
];

/// Check one page. The error names the part to change.
pub fn check(source: &str) -> Result<(), String> {
    if source.len() > SOURCE_MAX {
        return Err(format!(
            "source: it has {} bytes, and the limit is {SOURCE_MAX}. Draw a smaller part",
            source.len()
        ));
    }
    if source.contains('\0') {
        return Err("source: remove the null character".into());
    }
    let mut page = Page::default();
    let mut rest = source;
    while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = match (comment.strip_prefix('>'), comment.strip_prefix("->")) {
                (Some(after), _) | (_, Some(after)) => after,
                _ => {
                    let (text, after) = comment.split_once("-->").unwrap_or((comment, ""));
                    // A browser ends the comment here, and an engine can read on.
                    if text.contains("--!>") {
                        return Err("source: end a comment with `-->` and not with `--!>`".into());
                    }
                    after
                }
            };
        } else if rest.starts_with("<!") || rest.starts_with("<?") {
            rest = rest.split_once('>').map_or("", |(_, after)| after);
        } else if let Some(end) = rest.strip_prefix("</") {
            if !end.starts_with(|c: char| c.is_ascii_alphabetic()) {
                rest = end.split_once('>').map_or("", |(_, after)| after);
                continue;
            }
            let (tag, after) = Tag::read(end);
            page.close(&tag.name);
            rest = after;
        } else if rest[1..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            let (tag, after) = Tag::read(&rest[1..]);
            rest = page.open(&tag, after)?;
        } else {
            rest = &rest[1..];
        }
    }
    if page.elements == 0 && source.trim().is_empty() {
        return Err("source: it is empty".into());
    }
    page.budget.settle(page.elements)
}

#[derive(Default)]
struct Page {
    elements: usize,
    open: Vec<String>,
    budget: Budget,
}

impl Page {
    /// Check one start tag. The answer is the source after it, and after its text where that text
    /// holds no tags.
    fn open<'a>(&mut self, tag: &Tag, after: &'a str) -> Result<&'a str, String> {
        let name = tag.name.as_str();
        allowed(name)?;
        self.elements += 1;
        if self.elements > ELEMENTS_MAX {
            return Err(format!(
                "source: it has more than {ELEMENTS_MAX} elements. Draw a smaller part"
            ));
        }
        for (key, value) in &tag.attributes {
            self.attribute(name, key, value)?;
        }
        if name == "style" || name == "title" {
            let (text, after) = raw_text(name, after)?;
            if name == "style" {
                Style::new("<style>", &mut self.budget).check(text)?;
            }
            return Ok(after);
        }
        if !VOID.contains(&name) {
            self.open.push(tag.name.clone());
            if self.open.len() > DEPTH_MAX {
                return Err(format!(
                    "source: the elements are nested more than {DEPTH_MAX} deep. Close them, or \
                     draw a smaller part"
                ));
            }
        }
        Ok(after)
    }

    fn close(&mut self, name: &str) {
        if let Some(at) = self.open.iter().rposition(|open| open == name) {
            self.open.truncate(at);
        }
    }

    fn attribute(&mut self, tag: &str, key: &str, value: &str) -> Result<(), String> {
        let at = format!("<{tag}>, `{}`", cut(key));
        if key.starts_with("on") {
            return Err(format!(
                "{at}: remove it. A figure is a still picture and runs no script"
            ));
        }
        if key == "tw" {
            return Err(format!("{at}: remove it. Write the style in CSS"));
        }
        if key == "media" {
            // An engine writes it into the style sheet, where nothing checks it.
            return Err(format!("{at}: remove it. Write `@media` in the style"));
        }
        if key == "http-equiv" {
            return Err(format!("{at}: remove it. A figure loads nothing"));
        }
        if LOADS.contains(&key) {
            return match tag == "img" && key == "src" {
                true => self
                    .budget
                    .image(value)
                    .map_err(|reason| format!("{at}: {reason}")),
                false => Err(format!("{at}: remove it. A figure loads nothing")),
            };
        }
        if key == "style" {
            let css = entities(value).ok_or_else(|| {
                format!("{at}: write the characters themselves and not `&` references")
            })?;
            return Style::new(&at, &mut self.budget).check(&css);
        }
        let limit = match key {
            _ if SPANS.contains(&key) => TRACKS_MAX,
            _ if NUMBERS.contains(&key) => NUMBER_MAX,
            _ => return Ok(()),
        };
        if value.contains('&') {
            return Err(format!("{at}: write a plain number"));
        }
        let (number, _) = number(value.trim_start());
        match number.is_none_or(|number| number.abs() <= limit) {
            true => Ok(()),
            false => Err(too_large(&at, value, limit)),
        }
    }
}

/// Whether a page can have this element, or what to do in its place.
fn allowed(name: &str) -> Result<(), String> {
    if ELEMENTS.contains(&name) {
        return Ok(());
    }
    let shown = cut(name);
    Err(match name {
        "script" | "noscript" | "template" | "slot" => {
            format!("<{shown}>: remove it. A figure is a still picture and runs no script")
        }
        "iframe" | "frame" | "frameset" | "object" | "embed" | "applet" | "portal" => {
            format!("<{shown}>: remove it. A figure holds no other page")
        }
        "link" | "base" => {
            format!("<{shown}>: remove it. A figure loads nothing. Write the CSS in a <style>")
        }
        "svg" | "math" => {
            format!("<{shown}>: a page cannot hold it. Use CSS shapes, or draw the figure as `svg`")
        }
        _ if CONTROLS.contains(&name) => format!(
            "<{shown}>: remove it. Nothing in a figure can be used. Draw it with a <div> and CSS"
        ),
        _ => format!("<{shown}>: this is not an element of a figure. Use a <div> or a <span>"),
    })
}

/// A tag, with its names in lower case.
struct Tag {
    name: String,
    attributes: Vec<(String, String)>,
}

impl Tag {
    /// Read a tag from its name to the `>` that ends it.
    fn read(source: &str) -> (Tag, &str) {
        let end = |c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>');
        let (name, mut rest) = split(source, end);
        let mut attributes: Vec<(String, String)> = Vec::new();
        loop {
            rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
            if rest.is_empty() {
                break;
            }
            if let Some(after) = rest.strip_prefix('>') {
                rest = after;
                break;
            }
            // A name can start with `=`.
            let first = rest.chars().next().map_or(0, char::len_utf8);
            let (more, _) = split(&rest[first..], |c| end(c) || c == '=');
            let (key, after) = rest.split_at(first + more.len());
            rest = after;
            let mut value = "";
            if let Some(after) = after
                .trim_start_matches(|c: char| c.is_ascii_whitespace())
                .strip_prefix('=')
            {
                let after = after.trim_start_matches(|c: char| c.is_ascii_whitespace());
                (value, rest) = match after.chars().next() {
                    Some(quote @ ('"' | '\'')) => {
                        after[1..].split_once(quote).unwrap_or((&after[1..], ""))
                    }
                    _ => split(after, |c| c.is_ascii_whitespace() || c == '>'),
                };
            }
            attributes.push((key.to_ascii_lowercase(), value.to_string()));
        }
        let name = name.to_ascii_lowercase();
        (Tag { name, attributes }, rest)
    }
}

/// `text` before the first character that `end` accepts, and the rest.
fn split(text: &str, end: impl Fn(char) -> bool) -> (&str, &str) {
    text.split_at(text.find(end).unwrap_or(text.len()))
}

/// The text of an element that holds no tags, and the source after its end tag.
///
/// The end tag has nothing but its name. A browser reads attributes in it, and an engine can end it
/// at the first `>`, so a quote there makes two pages of one source.
fn raw_text<'a>(name: &str, source: &'a str) -> Result<(&'a str, &'a str), String> {
    for (at, _) in source.match_indices("</") {
        let after = &source[at + 2..];
        let ends = after
            .get(..name.len())
            .is_some_and(|word| word.eq_ignore_ascii_case(name))
            && after[name.len()..]
                .chars()
                .next()
                .is_none_or(|c| c.is_ascii_whitespace() || matches!(c, '/' | '>'));
        if ends {
            let (rest, after) = after[name.len()..].split_once('>').unwrap_or_default();
            if !rest.trim_ascii().is_empty() {
                return Err(format!("</{name}>: write nothing else in this end tag"));
            }
            return Ok((&source[..at], after));
        }
    }
    Ok((source, ""))
}

/// The text of a `style` attribute. `None` for a reference that this check does not decode.
fn entities(value: &str) -> Option<String> {
    const KNOWN: &[(&str, &str)] = &[
        ("&quot;", "\""),
        ("&#34;", "\""),
        ("&apos;", "'"),
        ("&#39;", "'"),
        ("&gt;", ">"),
        ("&lt;", "<"),
    ];
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let (name, text) = KNOWN.iter().find(|(name, _)| rest.starts_with(name))?;
        out.push_str(text);
        rest = &rest[name.len()..];
    }
    out.push_str(rest);
    Some(out)
}

/// The number at the start of `text`, and what follows it. `None` where there is none.
fn number(text: &str) -> (Option<f64>, &str) {
    let bytes = text.as_bytes();
    let digits = |mut at: usize| {
        while bytes.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        at
    };
    let start = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let mut end = digits(start);
    if bytes.get(end) == Some(&b'.') && bytes.get(end + 1).is_some_and(u8::is_ascii_digit) {
        end = digits(end + 1);
    }
    if end == start {
        return (None, text);
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        let power = digits(end + 1 + sign);
        if power > end + 1 + sign {
            end = power;
        }
    }
    // A number that does not read is a very large one.
    let read = text[..end].parse().unwrap_or(f64::INFINITY);
    (Some(read), &text[end..])
}

fn too_large(at: &str, what: &str, limit: f64) -> String {
    format!("{at}: {} is too large. The limit is {limit}", cut(what))
}

/// A short form of a part of the source, for an error.
fn cut(text: &str) -> String {
    let mut out: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(40)
        .collect();
    if text.chars().nth(40).is_some() {
        out.push('…');
    }
    out
}

/// What a whole page uses, over all its styles and images.
#[derive(Default)]
struct Budget {
    /// Each declaration that is long, that is a list, or that names a custom property.
    values: Vec<Value>,
    /// The pixels of the images so far.
    pixels: u64,
}

/// The value of one declaration, as far as its size goes.
struct Value {
    at: String,
    property: String,
    size: Size,
    /// The custom properties that it names.
    vars: Vec<String>,
}

/// A length in characters, the commas outside brackets, and the longest chain of `var()`.
#[derive(Clone, Copy, Default)]
struct Size {
    length: usize,
    commas: usize,
    chain: usize,
}

impl Budget {
    /// Check the values together, when the whole page is read.
    fn settle(&self, elements: usize) -> Result<(), String> {
        let mut custom: HashMap<&str, Vec<&Value>> = HashMap::new();
        for value in &self.values {
            if value.property.starts_with("--") {
                custom.entry(&value.property).or_default().push(value);
            }
        }
        let mut known = HashMap::new();
        let mut long = 0_usize;
        for value in &self.values {
            let at = format!("{}, `{}`", value.at, cut(&value.property));
            let Some(size) = value.size(&custom, &mut known, 0) else {
                return Err(format!("{at}: the chain of `var()` is too long"));
            };
            if size.length > VALUE_MAX {
                return Err(format!(
                    "{at}: the value is longer than {VALUE_MAX} characters, with its `var()` \
                     replaced. Write a shorter one"
                ));
            }
            if size.commas >= PARTS_MAX && !value.property.starts_with("--") {
                return Err(format!("{at}: the list has more than {PARTS_MAX} parts"));
            }
            long = long.saturating_add(size.length.saturating_sub(VALUE_FREE));
        }
        match long.saturating_mul(elements) > COPIES_MAX {
            true => Err(format!(
                "source: the long values in its styles are too many for {elements} elements. Write \
                 shorter ones"
            )),
            false => Ok(()),
        }
    }

    /// Check one address. Only a PNG or a JPEG inside the source is good.
    fn image(&mut self, address: &str) -> Result<(), String> {
        const FORM: &str = "write the image as `data:image/png;base64,…` or as a JPEG";
        let Some(("data", rest)) = address.trim().split_once(':') else {
            return Err(format!(
                "a figure loads nothing. Remove \"{}\", or {FORM}",
                cut(address)
            ));
        };
        let (kind, data) = rest.split_once(',').unwrap_or((rest, ""));
        // Nothing else in it: a parameter or an `&` reference can hide another image.
        if !["image/png;base64", "image/jpeg;base64"].contains(&kind) {
            return Err(FORM.into());
        }
        let bytes = base64(data).ok_or("the base64 text does not read")?;
        let [width, height] =
            image_size(&bytes).ok_or("this is not a PNG or a JPEG, and no other image works")?;
        self.pixels += u64::from(width) * u64::from(height);
        if self.pixels > PIXELS_MAX {
            return Err(format!(
                "the images have more than {PIXELS_MAX} pixels together. Use smaller ones"
            ));
        }
        Ok(())
    }
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut held, mut bits) = (0_u32, 0);
    for byte in text.trim_end_matches('=').bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        held = (held << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
            held &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The size of a custom property with its own `var()` replaced. `None` is a chain that is too long.
/// A cycle has no value in CSS.
fn expanded<'a>(
    name: &'a str,
    custom: &HashMap<&'a str, Vec<&'a Value>>,
    known: &mut HashMap<&'a str, Size>,
    depth: usize,
) -> Option<Size> {
    if let Some(size) = known.get(name) {
        return Some(*size);
    }
    if depth > CHAIN_MAX {
        return None;
    }
    known.insert(name, Size::default());
    let mut most = Size::default();
    for value in custom.get(name).into_iter().flatten() {
        let size = value.size(custom, known, depth)?;
        most.length = most.length.max(size.length);
        most.commas = most.commas.max(size.commas);
        most.chain = most.chain.max(size.chain);
    }
    known.insert(name, most);
    Some(most)
}

impl Value {
    fn size<'a>(
        &'a self,
        custom: &HashMap<&'a str, Vec<&'a Value>>,
        known: &mut HashMap<&'a str, Size>,
        depth: usize,
    ) -> Option<Size> {
        let mut size = self.size;
        for name in &self.vars {
            let more = expanded(name, custom, known, depth + 1)?;
            size.length = size.length.saturating_add(more.length);
            size.commas = size.commas.saturating_add(more.commas);
            size.chain = size.chain.max(more.chain + 1);
        }
        (size.chain <= CHAIN_MAX).then_some(size)
    }
}

/// The width and the height that a PNG or a JPEG states.
fn image_size(bytes: &[u8]) -> Option<[u32; 2]> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let side = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        return Some([side(16)?, side(20)?]);
    }
    if !bytes.starts_with(b"\xff\xd8") {
        return None;
    }
    let mut at = 2;
    loop {
        let [0xff, marker, high, low] = *bytes.get(at..at + 4)? else {
            return None;
        };
        // A frame header states the size. The other markers of this range are tables.
        if matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
            let side = |at: usize| {
                Some(u32::from(u16::from_be_bytes(
                    bytes.get(at..at + 2)?.try_into().ok()?,
                )))
            };
            return Some([side(at + 7)?, side(at + 5)?]);
        }
        at += 2 + usize::from(u16::from_be_bytes([high, low]));
    }
}

/// What the reader of a style is inside of.
#[derive(Clone, Copy, PartialEq)]
enum Inside {
    /// The declarations of a rule.
    Rule,
    /// The rules of an at-rule such as `@media`.
    AtRule,
    /// `(` or `[`.
    Brackets,
    /// The first argument of `repeat()`, which counts tracks.
    Repeat,
    /// `var()`.
    Var,
}

/// One style sheet, or the text of one `style` attribute.
struct Style<'a> {
    at: &'a str,
    budget: &'a mut Budget,
    inside: Vec<Inside>,
    /// An at-rule started, and its block did not.
    at_rule: bool,
    /// The name before the colon, while its value is read.
    property: String,
    /// The last name, which a colon can turn into the property.
    name: String,
    /// The value so far.
    vars: Vec<String>,
    commas: usize,
    /// The characters that were left at the colon, and that are left now. An image is not in them.
    from: usize,
    left: usize,
    images: usize,
}

impl<'a> Style<'a> {
    fn new(at: &'a str, budget: &'a mut Budget) -> Self {
        Self {
            at,
            budget,
            inside: Vec::new(),
            at_rule: false,
            property: String::new(),
            name: String::new(),
            vars: Vec::new(),
            commas: 0,
            from: 0,
            left: 0,
            images: 0,
        }
    }

    fn refuse<T>(&self, reason: impl std::fmt::Display) -> Result<T, String> {
        Err(format!("{}: {reason}", self.at))
    }

    fn check(mut self, css: &str) -> Result<(), String> {
        let mut rest = css;
        while let Some(c) = rest.chars().next() {
            self.left = rest.len();
            if let Some(comment) = rest.strip_prefix("/*") {
                rest = comment.split_once("*/").map_or("", |(_, after)| after);
                continue;
            }
            if let (Some(read), after) = number(rest) {
                rest = self.number(read, rest, after)?;
            } else if is_name(c) {
                rest = self.word(rest)?;
            } else {
                rest = &rest[c.len_utf8()..];
                match c {
                    '"' | '\'' => rest = self.string(c, rest)?,
                    '\\' => {
                        return self.refuse("remove the `\\`. It works only in a quoted text");
                    }
                    '#' => rest = split(rest, |c| !is_name(c)).1,
                    '@' => rest = self.at_rule(rest)?,
                    '(' | '[' => self.enter(Inside::Brackets)?,
                    '{' => self.block()?,
                    ')' | ']' => self.leave(false),
                    '}' if self.in_block() => {
                        self.settle();
                        self.leave(true);
                    }
                    ',' => match self.inside.last_mut() {
                        Some(inside @ Inside::Repeat) => *inside = Inside::Brackets,
                        Some(Inside::Rule) | None => self.commas += 1,
                        _ => {}
                    },
                    ';' if self.in_block() => {
                        self.at_rule = false;
                        self.settle();
                    }
                    ':' if self.in_block() && self.property.is_empty() => {
                        self.property = std::mem::take(&mut self.name);
                        self.from = self.left;
                        self.images = 0;
                        self.commas = 0;
                        self.vars.clear();
                    }
                    _ => {}
                }
            }
        }
        self.left = 0;
        self.settle();
        Ok(())
    }

    /// Whether the reader is between declarations and not inside brackets.
    fn in_block(&self) -> bool {
        matches!(
            self.inside.last(),
            None | Some(Inside::Rule | Inside::AtRule)
        )
    }

    fn enter(&mut self, inside: Inside) -> Result<(), String> {
        self.inside.push(inside);
        match self.inside.len() > NESTING_MAX {
            true => self.refuse(format_args!(
                "the blocks are nested more than {NESTING_MAX} deep"
            )),
            false => Ok(()),
        }
    }

    /// A `{`. A rule inside a rule repeats every selector around it, and a few levels of them use
    /// all the memory.
    fn block(&mut self) -> Result<(), String> {
        // What came before it is a selector, such as `a:hover`.
        if std::mem::take(&mut self.property).starts_with("--") {
            return self.refuse("a custom property cannot hold a block");
        }
        (self.commas, self.vars) = (0, Vec::new());
        self.name.clear();
        if std::mem::take(&mut self.at_rule) {
            return self.enter(Inside::AtRule);
        }
        if self.inside.contains(&Inside::Rule) {
            return self.refuse("a rule is inside another rule. Write each rule by itself");
        }
        self.enter(Inside::Rule)
    }

    fn leave(&mut self, block: bool) {
        if !self.inside.is_empty() && self.in_block() == block {
            self.inside.pop();
        }
    }

    /// A declaration ends.
    fn settle(&mut self) {
        let property = std::mem::take(&mut self.property);
        let vars = std::mem::take(&mut self.vars);
        self.name.clear();
        let size = Size {
            length: self.from.saturating_sub(self.left + self.images),
            commas: std::mem::take(&mut self.commas),
            chain: 0,
        };
        let matters = property.starts_with("--")
            || !vars.is_empty()
            || size.commas >= PARTS_MAX
            || size.length > VALUE_FREE;
        if !property.is_empty() && matters {
            self.budget.values.push(Value {
                at: self.at.to_string(),
                property,
                size,
                vars,
            });
        }
    }

    /// The property counts grid lines or columns, so its value is a plain whole number.
    fn counts(&self) -> bool {
        self.inside.last() == Some(&Inside::Repeat)
            || matches!(
                self.property.as_str(),
                "grid-row"
                    | "grid-row-start"
                    | "grid-row-end"
                    | "grid-column"
                    | "grid-column-start"
                    | "grid-column-end"
                    | "grid-area"
                    | "column-count"
                    | "columns"
            )
    }

    /// Check a number, with its unit. `after` is what follows the digits.
    fn number<'b>(&self, read: f64, text: &str, after: &'b str) -> Result<&'b str, String> {
        let (unit, after) = split(after, |c| !(is_name(c) || c == '%'));
        let limit = match unit.to_ascii_lowercase().as_str() {
            "" if self.counts() => TRACKS_MAX,
            "" if matches!(self.property.as_str(), "zoom" | "line-height") => FACTOR_MAX,
            "em" | "rem" | "ex" | "ch" | "cap" | "ic" | "lh" | "rlh" => FACTOR_MAX,
            // A share of the page or of the parent, and a nested one multiplies.
            unit if unit == "%" || unit.starts_with('v') || unit.starts_with("cq") => SHARE_MAX,
            _ => NUMBER_MAX,
        };
        if read.abs() <= limit {
            return Ok(after);
        }
        let at = match self.property.as_str() {
            "" => self.at.to_string(),
            property => format!("{}, `{}`", self.at, cut(property)),
        };
        Err(too_large(&at, &text[..text.len() - after.len()], limit))
    }

    fn word<'b>(&mut self, text: &'b str) -> Result<&'b str, String> {
        let (word, rest) = split(text, |c| !is_name(c));
        let word = word.to_ascii_lowercase();
        let Some(inside) = rest.strip_prefix('(') else {
            if self.inside.last() == Some(&Inside::Var) && word.starts_with("--") {
                self.vars.push(word);
            } else {
                self.name = word;
            }
            return Ok(rest);
        };
        if word == "url" {
            return self.url(inside);
        }
        if FUNCTIONS.contains(&word.as_str()) {
            return self.refuse(format_args!(
                "`{word}()`: remove it. A figure loads nothing"
            ));
        }
        if self.counts() {
            return self.refuse(format_args!(
                "`{}()`: write a plain whole number where rows or columns are counted",
                cut(&word)
            ));
        }
        self.enter(match word.as_str() {
            "repeat" => Inside::Repeat,
            "var" => Inside::Var,
            _ => Inside::Brackets,
        })?;
        Ok(inside)
    }

    /// `url(…)`. Only an image inside the source is good.
    fn url<'b>(&mut self, text: &'b str) -> Result<&'b str, String> {
        let text = text.trim_start();
        let (address, rest) = match text.chars().next() {
            Some(quote @ ('"' | '\'')) => {
                let after = self.string(quote, &text[1..])?;
                (&text[1..text.len() - after.len() - 1], after)
            }
            _ => split(text, |c| c == ')'),
        };
        if address.contains('\\') {
            return self.refuse("`url()`: remove the `\\`");
        }
        if let Err(reason) = self.budget.image(address) {
            return self.refuse(format_args!("`url()`: {reason}"));
        }
        self.images += address.len();
        match rest.trim_start().strip_prefix(')') {
            Some(after) => Ok(after),
            None => self.refuse("`url()`: it has no end"),
        }
    }

    /// The rest after a quoted text.
    fn string<'b>(&self, quote: char, text: &'b str) -> Result<&'b str, String> {
        let mut chars = text.char_indices();
        while let Some((at, c)) = chars.next() {
            match c {
                '\\' => {
                    chars.next();
                }
                '\n' | '\r' | '\u{c}' => break,
                c if c == quote => return Ok(&text[at + 1..]),
                _ => {}
            }
        }
        self.refuse("a quoted text has no end")
    }

    fn at_rule<'b>(&mut self, text: &'b str) -> Result<&'b str, String> {
        let (name, rest) = split(text, |c| !is_name(c));
        let name = name.to_ascii_lowercase();
        let plain = name.strip_prefix("-webkit-").unwrap_or(&name);
        if AT_RULES.contains(&plain) {
            self.at_rule = true;
            return Ok(rest);
        }
        self.refuse(match plain {
            "import" => "`@import`: remove it. A figure loads nothing".to_string(),
            "font-face" => {
                "`@font-face`: remove it. Use `sans-serif`, `serif` or `monospace`".into()
            }
            _ => format!("`@{}`: remove it", cut(&name)),
        })
    }
}

fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_') || !c.is_ascii()
}
