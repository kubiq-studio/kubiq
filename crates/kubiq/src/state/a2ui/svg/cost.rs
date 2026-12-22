//! What a picture costs to draw, bounded from its text.
//!
//! The limits on bytes and on elements do not bound the work. A few constructs multiply it:
//! - A marker is drawn at each point of a line. A marker inside a marker is an exponent.
//! - A pattern is a tile that the rasteriser allocates at the size the markup asks for, once for
//!   each shape that uses it. A failed allocation ends the process.
//! - A group with an opacity is a layer as large as the picture.
//! - A dash of a thousandth of a unit makes a million strokes from one line.
//! - The parser of the rasteriser recurses, so deep nesting ends the process too.
//!
//! So each of these has a limit here. The count is an upper bound and it is cheap: an A2UI surface
//! reads its markup in every frame, so nothing here parses the picture.

/// The deepest nesting. The parser downstream overflows a 2 MB stack at about 150 in a debug build.
const DEPTH_MAX: usize = 64;
/// The most elements that markers and patterns can put into the picture, all repeats counted.
const REPEATS_MAX: usize = 6000;
/// The most bytes of marker that the repeats can make the parser read.
const REPEATED_BYTES_MAX: usize = 2 * 1024 * 1024;
/// The most shapes that a pattern can fill.
const PATTERN_USES_MAX: usize = 64;
/// The most elements with an opacity of their own, and how many can be inside each other.
const LAYERS_MAX: usize = 300;
const NESTED_LAYERS_MAX: u32 = 8;
/// What a layer counts for, as elements, in a marker or a pattern.
const LAYER_WEIGHT: usize = 5;
/// The most dashes in one picture.
const DASHES_MAX: f64 = 4_000_000.0;
/// The most stops in one gradient. The rasteriser searches them for each pixel.
const STOPS_MAX: usize = 100;

/// The attributes that say where a shape is and how large it is.
const GEOMETRY: &[&str] = &[
    "d", "points", "x", "y", "x1", "y1", "x2", "y2", "cx", "cy", "r", "rx", "ry", "width", "height",
];

/// What an open element gives to the elements inside it.
#[derive(Clone, Copy, Default)]
struct Frame<'a> {
    name: &'a str,
    fill: Option<&'a str>,
    stroke: Option<&'a str>,
    /// Which of [`super::MARKER_REFS`] name a marker.
    markers: [bool; 4],
    /// The length of one round of the dashes.
    dash: Option<f64>,
    /// A transform here can make the picture larger.
    scaled: bool,
    layers: u32,
    /// The marker or the pattern this is in, as an index in [`Cost::definitions`].
    definition: Option<usize>,
}

/// One `<marker>` or `<pattern>`.
struct Definition<'a> {
    marker: bool,
    id: &'a str,
    from: usize,
    bytes: usize,
    weight: usize,
    /// The size of a pattern tile, when it is in user units and has one.
    tile: Option<(f32, f32)>,
}

/// One `fill` or `stroke` with a reference, on the element that it paints.
struct Paint<'a> {
    id: &'a str,
    scaled: bool,
    marked: bool,
    defined: bool,
}

/// The count, fed by the walk in [`super::walk`].
#[derive(Default)]
pub struct Cost<'a> {
    stack: Vec<Frame<'a>>,
    view: Option<(f32, f32)>,
    rooted: bool,
    definitions: Vec<Definition<'a>>,
    paints: Vec<Paint<'a>>,
    marker_points: usize,
    layers: usize,
    stops: usize,
    dashes: f64,
}

impl<'a> Cost<'a> {
    /// An element opens at the byte `at`.
    pub fn open(
        &mut self,
        name: &'a str,
        attrs: &[(&'a str, &'a str)],
        at: usize,
    ) -> Result<(), String> {
        if self.stack.is_empty() && std::mem::replace(&mut self.rooted, true) {
            return Err(format!(
                "`<{name}>` comes after the end of the root `<svg>`"
            ));
        }
        if name == "svg" && !self.stack.is_empty() {
            return Err("the markup has an `<svg>` inside its root `<svg>`".to_string());
        }
        if self.stack.len() == DEPTH_MAX {
            return Err(format!(
                "the elements are nested more than {DEPTH_MAX} deep"
            ));
        }
        let value = |wanted: &str| {
            attrs
                .iter()
                .find(|(attr, _)| *attr == wanted)
                .map(|it| it.1)
        };
        if name == "svg" {
            self.view = value("viewBox").and_then(view_size);
        }

        let parent = self.stack.last().copied().unwrap_or_default();
        let mut frame = Frame { name, ..parent };
        let mut weight = 1;
        for (attr, value) in attrs {
            match *attr {
                "fill" => frame.fill = reference(value),
                "stroke" => frame.stroke = reference(value),
                "stroke-dasharray" => frame.dash = dash(value)?,
                "transform" => {
                    frame.scaled |= ["matrix", "scale", "skew"]
                        .iter()
                        .any(|function| value.contains(function));
                }
                "opacity" if value.trim().parse() != Ok(1.0) => {
                    weight = LAYER_WEIGHT;
                    frame.layers += 1;
                    self.layers += 1;
                }
                _ => {
                    if let Some(at) = super::MARKER_REFS.iter().position(|it| it == attr) {
                        frame.markers[at] = value.trim() != "none";
                    }
                }
            }
        }
        if frame.layers > NESTED_LAYERS_MAX || self.layers > LAYERS_MAX {
            return Err(format!(
                "`opacity` is on more than {LAYERS_MAX} elements, or on more than \
                 {NESTED_LAYERS_MAX} inside each other"
            ));
        }

        let marked = frame.markers.contains(&true);
        if let "marker" | "pattern" = name {
            if parent.definition.is_some() {
                return Err(format!(
                    "`<{name}>` is inside another `<marker>` or `<pattern>`"
                ));
            }
            frame.definition = Some(self.definitions.len());
            let side = |attr| value(attr)?.trim().parse::<f32>().ok();
            self.definitions.push(Definition {
                marker: name == "marker",
                id: value("id").unwrap_or_default(),
                from: at,
                bytes: 0,
                weight: 0,
                tile: (value("patternUnits") == Some("userSpaceOnUse"))
                    .then(|| side("width").zip(side("height")))
                    .flatten(),
            });
        }
        if let Some(definition) = frame.definition {
            // A `<g>` around the definition gives it the attribute too.
            if marked {
                return Err(
                    "a `marker-*` attribute applies inside a `<marker>` or a `<pattern>`"
                        .to_string(),
                );
            }
            if frame.dash.is_some() {
                return Err(
                    "`stroke-dasharray` applies inside a `<marker>` or a `<pattern>`".to_string(),
                );
            }
            self.definitions[definition].weight += weight;
        }
        for id in [frame.fill, frame.stroke].into_iter().flatten() {
            self.paints.push(Paint {
                id,
                scaled: frame.scaled,
                marked,
                defined: frame.definition.is_some(),
            });
        }
        if marked || frame.dash.is_some() {
            let (points, reach) = self.measure(attrs);
            if marked {
                // `marker-start` and `marker-end` draw one each, whatever the line is.
                let [all, _, mid, _] = frame.markers;
                self.marker_points += if all || mid { points } else { 2 };
            }
            if let Some(dash) = frame.dash {
                self.dashes += points as f64 * reach * 8.0 / dash;
            }
        }
        match name {
            "linearGradient" | "radialGradient" => self.stops = 0,
            "stop" => self.stops += 1,
            _ => {}
        }
        if self.stops > STOPS_MAX {
            return Err(format!("a gradient has more than {STOPS_MAX} stops"));
        }
        self.stack.push(frame);
        Ok(())
    }

    /// An element closes, and the byte after it is `at`.
    pub fn close(&mut self, name: &str, at: usize) -> Result<(), String> {
        let frame = self.stack.pop().filter(|frame| frame.name == name);
        let frame = frame.ok_or_else(|| format!("`</{name}>` closes no open `<{name}>`"))?;
        if let ("marker" | "pattern", Some(definition)) = (name, frame.definition) {
            let definition = &mut self.definitions[definition];
            definition.bytes = at - definition.from;
        }
        Ok(())
    }

    /// The whole markup was read. Refuse what costs too much.
    pub fn finish(&self) -> Result<(), String> {
        if let Some(open) = self.stack.last() {
            return Err(format!(
                "the markup opens `<{}>` and never closes it",
                open.name
            ));
        }
        if self.dashes > DASHES_MAX {
            return Err("`stroke-dasharray` is too short for the lines it is on".to_string());
        }
        let markers = || self.definitions.iter().filter(|it| it.marker);
        let weight = markers().map(|it| it.weight).max().unwrap_or(0);
        let bytes = markers().map(|it| it.bytes).max().unwrap_or(0);
        if self.marker_points.saturating_mul(weight) > REPEATS_MAX
            || self.marker_points.saturating_mul(bytes) > REPEATED_BYTES_MAX
        {
            return Err(
                "the markers are too large for the number of points they are on".to_string(),
            );
        }

        let (mut uses, mut repeats) = (0, 0);
        for paint in &self.paints {
            let of = |it: &&Definition| !it.marker && it.id == paint.id;
            let Some(pattern) = self.definitions.iter().find(of) else {
                continue;
            };
            let refuse = |why: &str| Err(format!("the pattern `{}` {why}", paint.id));
            if paint.defined {
                return refuse("is used inside a `<marker>` or a `<pattern>`");
            }
            if paint.marked {
                return refuse("is used on a line with markers");
            }
            if paint.scaled {
                return refuse("is used where a `transform` changes the scale");
            }
            let fits = pattern.tile.zip(self.view).is_some_and(|(tile, view)| {
                tile.0 > 0.0 && tile.1 > 0.0 && tile.0 <= view.0 && tile.1 <= view.1
            });
            if !fits {
                return refuse(
                    "needs `patternUnits=\"userSpaceOnUse\"`, and a `width` and a `height` not \
                     larger than the picture",
                );
            }
            uses += 1;
            repeats += pattern.weight;
        }
        if uses > PATTERN_USES_MAX || repeats > REPEATS_MAX {
            return Err(format!(
                "patterns fill more than {PATTERN_USES_MAX} shapes, or are too large to repeat"
            ));
        }
        Ok(())
    }

    /// At least as many points as the shape has, and the largest number in its geometry.
    fn measure(&self, attrs: &[(&str, &str)]) -> (usize, f64) {
        let side = self.view.map_or(0.0, |(w, h)| f64::from(w.max(h)));
        // A circle becomes four curves, and names none of them.
        let (mut points, mut reach) = (8, 0f64);
        for (attr, value) in attrs.iter().filter(|(attr, _)| GEOMETRY.contains(attr)) {
            let path = matches!(*attr, "d" | "points");
            let mut rest = *value;
            while let Some(first) = rest.bytes().next() {
                let length = number(rest.as_bytes());
                if length == 0 {
                    points += usize::from(path && first.is_ascii_alphabetic());
                    rest = &rest[rest.chars().next().map_or(1, char::len_utf8)..];
                    continue;
                }
                let mut size = rest[..length].parse().unwrap_or(f64::INFINITY);
                rest = &rest[length..];
                // No unit is longer than an inch, and a percentage is of the picture.
                if !path && rest.starts_with(|c: char| c == '%' || c.is_ascii_alphabetic()) {
                    size *= side.max(100.0);
                }
                points += usize::from(path);
                reach = reach.max(size);
            }
        }
        (points, reach)
    }
}

/// How many bytes at the start of `text` are a number with no sign. Zero for none.
fn number(text: &[u8]) -> usize {
    let digits = |from: usize| {
        let rest = text.get(from..).unwrap_or_default();
        rest.iter().take_while(|byte| byte.is_ascii_digit()).count()
    };
    let mut end = digits(0);
    if text.get(end) == Some(&b'.') {
        let fraction = digits(end + 1);
        if end + fraction > 0 {
            end += 1 + fraction;
        }
    }
    if end > 0 && matches!(text.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(text.get(end + 1), Some(b'+' | b'-')));
        let exponent = digits(end + 1 + sign);
        if exponent > 0 {
            end += 1 + sign + exponent;
        }
    }
    end
}

/// The id in the first `url(#id)` of a value. [`super::references`] refused any other `url`.
fn reference(value: &str) -> Option<&str> {
    let inner = value.split_once("url(")?.1.split_once(')')?.0;
    inner
        .trim()
        .trim_matches(['"', '\''])
        .trim()
        .strip_prefix('#')
}

/// The length of one round of a dash list. `None` for a line with no dashes.
fn dash(value: &str) -> Result<Option<f64>, String> {
    if value.trim() == "none" {
        return Ok(None);
    }
    let mut sum = 0.0;
    for part in value
        .split([' ', ',', '\t', '\n', '\r'])
        .filter(|it| !it.is_empty())
    {
        let length = part.strip_suffix("px").unwrap_or(part).parse::<f64>();
        sum += length
            .ok()
            .filter(|length| length.is_finite() && *length >= 0.0)
            .ok_or_else(|| {
                format!("`stroke-dasharray` has `{part}`, which is not a plain number")
            })?;
    }
    Ok((sum > 0.0).then_some(sum))
}

/// The width and the height in a `viewBox`.
fn view_size(value: &str) -> Option<(f32, f32)> {
    let mut numbers = value
        .split([' ', ',', '\t', '\n', '\r'])
        .filter(|part| !part.is_empty())
        .skip(2)
        .map(|part| part.parse().ok());
    numbers.next()?.zip(numbers.next()?)
}

#[cfg(test)]
mod tests {
    use super::super::sanitize;
    use std::time::{Duration, Instant};

    fn picture(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">{body}</svg>"#)
    }

    fn refused(body: &str, says: &str) {
        let error = sanitize(&picture(body)).expect_err(says);
        assert!(error.contains(says), "`{error}` does not say `{says}`");
    }

    /// What an agent draws in good faith stays allowed.
    #[test]
    fn an_ordinary_picture_passes() {
        let tip = r#"<defs><marker id="tip" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse"><path d="M0 0L10 5L0 10z" fill="context-stroke"/></marker><pattern id="hatch" patternUnits="userSpaceOnUse" width="8" height="8"><path d="M0 8L8 0" stroke="red"/></pattern><linearGradient id="g"><stop offset="0"/><stop offset="1"/></linearGradient></defs>"#;
        let edges = r#"<path d="M10 20C30 40 50 60 70 80" stroke="red" stroke-dasharray="4 2" marker-end="url(#tip)"/>"#.repeat(150);
        let boxes = r#"<g transform="translate(5 5)"><rect width="40" height="20" fill="url(#hatch)" opacity="0.5"/><rect width="9" height="9" fill="url(#g)" transform="scale(2)"/></g>"#.repeat(40);
        let points: String = (0..600).map(|x| format!("{x},{} ", x % 90)).collect();
        let chart = format!(r#"<polyline points="{points}" marker-mid="url(#tip)" fill="none"/>"#);
        sanitize(&picture(&format!("{tip}{edges}{boxes}{chart}"))).unwrap();
    }

    #[test]
    fn a_marker_or_a_pattern_does_not_multiply_itself() {
        let line = r#"<path d="M0 0h1h1h1h1h1" marker-mid="url(#b)"/>"#;
        let leaf = r#"<marker id="b"><path d="M0 0h1"/></marker>"#;
        let applies = "a `marker-*` attribute applies inside";
        refused(&format!(r#"{leaf}<marker id="a">{line}</marker>"#), applies);
        refused(
            &format!(r#"{leaf}<pattern id="a">{line}</pattern>"#),
            applies,
        );
        // Inherited, from the marker and from around it.
        refused(
            &format!(r#"{leaf}<marker id="a" marker-mid="url(#b)"><path d="M0 0h1h1"/></marker>"#),
            applies,
        );
        refused(
            &format!(
                r#"{leaf}<g marker-mid="url(#b)"><marker id="a"><path d="M0 0h1h1"/></marker></g>"#
            ),
            applies,
        );
        // By class or by style: neither can carry a rule.
        refused(
            &format!(r#"{leaf}<style>.a{{marker-mid:url(#b)}}</style>"#),
            "<style>",
        );
        refused(
            &format!(r#"{leaf}<path style="marker-mid:url(#b)"/>"#),
            "`style=`",
        );
        refused("<marker><marker/></marker>", "inside another");

        let tile = r#"<pattern id="p" patternUnits="userSpaceOnUse" width="9" height="9"/>"#;
        let inside = "is used inside";
        refused(
            &format!(r#"{tile}<pattern id="q"><rect fill="url(#p)"/></pattern>"#),
            inside,
        );
        refused(
            &format!(r#"{tile}<marker id="q"><rect stroke="url(#p)"/></marker>"#),
            inside,
        );
        refused(
            &format!(r#"{tile}<g fill="url(#p)"><marker id="q"><rect/></marker></g>"#),
            inside,
        );
        refused(
            &format!(r#"{leaf}{tile}<path d="M0 0h1" fill="url(#p)" marker-end="url(#b)"/>"#),
            "on a line with markers",
        );
        // A name in entities is not read here, so it is refused.
        refused(&format!(r#"{tile}<rect fill="&#117;rl(#p)"/>"#), "&");
    }

    #[test]
    fn a_pattern_tile_is_not_larger_than_the_picture() {
        let with = |pattern: &str, shape: &str| {
            format!(
                r#"<pattern id="p" {pattern}/><rect width="9" height="9" fill="url(#p)" {shape}/>"#
            )
        };
        let units = r#"patternUnits="userSpaceOnUse""#;
        let fits = format!(r#"{units} width="100" height="100""#);
        assert!(sanitize(&picture(&with(&fits, ""))).is_ok());
        for bad in [
            r#"width="1" height="1""#.to_string(),
            units.to_string(),
            format!(r#"{units} width="1e9" height="1""#),
            format!(r#"{units} width="NaN" height="1""#),
            format!(r#"{units} width="1in" height="1""#),
        ] {
            refused(&with(&bad, ""), "not larger than the picture");
        }
        refused(
            &with(&fits, r#"transform="scale(1e6)""#),
            "changes the scale",
        );
        refused(&with(&fits, "").repeat(65), "patterns fill more than");
        // A comment cannot claim another size for the picture.
        let huge = with(&format!(r#"{units} width="1e6" height="1e6""#), "");
        let markup = format!(r#"<!--<svg viewBox="0 0 1e9 1e9">-->{}"#, picture(&huge));
        assert!(sanitize(&markup).is_err());
    }

    #[test]
    fn what_repeats_or_nests_has_a_limit() {
        let nested = |open: &str, count: usize| open.repeat(count) + &"</g>".repeat(count);
        assert!(sanitize(&picture(&nested("<g>", 60))).is_ok());
        refused(&nested("<g>", 64), "nested more than");
        refused(&nested(r#"<g opacity=".9">"#, 9), "`opacity`");
        refused(&r#"<g opacity=".9"/>"#.repeat(301), "`opacity`");
        refused("<svg/>", "inside its root");
        refused("<g></defs></g>", "closes no open");
        refused("<g>", "`</svg>` closes no open");
        refused(
            &format!("<linearGradient>{}</linearGradient>", "<stop/>".repeat(101)),
            "stops",
        );
        assert!(sanitize(r#"<svg viewBox="0 0 1 1"/><svg viewBox="0 0 1 1"/>"#).is_err());

        let dashed = |value: &str| format!(r#"<path d="M0 0H1e5" stroke-dasharray="{value}"/>"#);
        for fine in ["none", "0", "4", "4 2", "4,2px"] {
            assert!(sanitize(&picture(&dashed(fine))).is_ok(), "{fine}");
        }
        refused(&dashed("0.001"), "too short");
        refused(&dashed("1%"), "not a plain number");
        refused(&dashed("-1 2"), "not a plain number");
        refused(
            r#"<rect width="100000%" height="1" stroke-dasharray="0.01"/>"#,
            "too short",
        );
    }

    /// The worst that passes still draws in a time and in a memory that a window can wait for. The
    /// limit is generous, because a debug build is slow.
    #[test]
    fn hostile_markup_is_refused_or_drawn_soon() {
        let path = "M0 0".to_string() + &"h1".repeat(20_000);
        let marked = format!(r#"<path d="{path}" marker-mid="url(#m)"/>"#);
        let small = r#"<marker id="m"><path d="M0 0h1v1z"/></marker>"#;
        refused(&format!("{small}{marked}"), "the markers are too large");
        refused(
            &format!(
                r#"<marker id="m">{}</marker><path d="{}" marker-mid="url(#m)"/>"#,
                r#"<path d="M0 0h1v1z"/>"#.repeat(200),
                "M0 0".to_string() + &"h1".repeat(100)
            ),
            "the markers are too large",
        );

        let worst = [
            // As many markers as pass.
            format!(
                r#"{small}<path d="{}" marker-mid="url(#m)"/>"#,
                "M0 0".to_string() + &"h1".repeat(1400)
            ),
            // As many dashes.
            r#"<path d="M0 0H100" stroke="red" stroke-width=".1" stroke-dasharray="0.02"/>"#
                .repeat(7),
            // As many layers, and as many of the largest tiles.
            r#"<g opacity=".9"><rect width="100" height="100"/><rect width="50" height="50"/></g>"#
                .repeat(300),
            r#"<pattern id="p" patternUnits="userSpaceOnUse" width="100" height="100"><rect width="9" height="9"/></pattern>"#
                .to_string()
                + &r#"<rect width="100" height="100" fill="url(#p)"/>"#.repeat(64),
            // As deep as passes.
            "<g>".repeat(60) + &"</g>".repeat(60),
        ];
        for body in worst {
            let clean = sanitize(&picture(&body)).unwrap().bytes("#000000");
            let begun = Instant::now();
            kubiq_archify::svg::svg_to_png(std::str::from_utf8(&clean).unwrap(), 2.0).unwrap();
            assert!(begun.elapsed() < Duration::from_secs(20), "{body:.80}");
        }
    }
}
