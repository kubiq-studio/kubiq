//! What Kubiq reads and changes in the markup merman hands back.

use std::sync::LazyLock;

use regex::Regex;

use super::colours::{DiagramColours, css};
use super::text;

/// One flat CSS rule: its selectors and its body. A rule in an `@keyframes` block matches too, and
/// passes through because it holds no id selector.
static RULE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([^{}]+)\{([^{}]*)\}").expect("a fixed pattern"));

/// The attribute selector `resvg` cannot parse: an id that ends in a suffix.
static ID_SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\[id\$=(?:"|'|&quot;)?([^"'\]&]+)(?:"|'|&quot;)?\]"#).expect("a fixed pattern")
});

static STYLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)(<style[^>]*>)(.*?)(</style>)").expect("a fixed pattern"));

static ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\sid="([^"]+)""#).expect("a fixed pattern"));

/// Replace each `[id$="…"]` selector with the ids that it matches in this document.
///
/// The CSS parser of `resvg` drops a **whole rule** when it cannot read one of its selectors. The
/// rules that empty the aggregation and inheritance markers of a class diagram start with such a
/// selector, so without this pass an aggregation shows as a composition. The other selectors of a
/// rule stay as they are. A selector that matches nothing goes, and a rule with no selector left
/// goes with it.
pub(super) fn resolve_id_suffixes(svg: &str) -> String {
    if !svg.contains("[id$=") {
        return svg.to_string();
    }
    let ids: Vec<&str> = ID
        .captures_iter(svg)
        .map(|found| found.get(1).expect("the group always matches").as_str())
        .collect();

    STYLE
        .replace_all(svg, |sheet: &regex::Captures| {
            let css = RULE.replace_all(&sheet[2], |rule: &regex::Captures| {
                let selectors: Vec<String> = rule[1]
                    .split(',')
                    .flat_map(|selector| expand(selector, &ids))
                    .collect();
                if selectors.is_empty() {
                    String::new()
                } else {
                    format!("{}{{{}}}", selectors.join(","), &rule[2])
                }
            });
            format!("{}{css}{}", &sheet[1], &sheet[3])
        })
        .into_owned()
}

fn expand(selector: &str, ids: &[&str]) -> Vec<String> {
    let Some(found) = ID_SUFFIX.captures(selector) else {
        return vec![selector.to_string()];
    };
    let whole = found.get(0).expect("group 0 always matches").range();
    ids.iter()
        .filter(|id| id.ends_with(&found[1]))
        .map(|id| {
            format!(
                "{}#{id}{}",
                &selector[..whole.start],
                &selector[whole.end..]
            )
        })
        .collect()
}

/// Whether a kept picture was set in this font family.
pub(super) fn names_font(svg: &[u8], family: &str) -> bool {
    let name = family.split(',').next().unwrap_or(family).trim_matches('"');
    std::str::from_utf8(svg).is_ok_and(|svg| svg.contains(name))
}

/// The width merman gives a Gantt chart, and the widest one Kubiq asks for.
const GANTT_DEFAULT: f32 = 800.0;
const GANTT_MAX: f32 = 4000.0;
/// The two margins beside the time axis: the section names, and the room after the last bar.
const GANTT_MARGINS: f32 = 150.0;
/// The gap between one date and the next.
const GANTT_GAP: f32 = 14.0;

/// How wide a Gantt chart has to be for its dates not to touch, or `None` when the default width
/// is enough or the picture is not a Gantt chart.
///
/// The number of ticks comes from the length of the time axis and not from the width, so one more
/// pass at this width settles it.
pub(super) fn gantt_width(svg: &str) -> Option<f32> {
    if !svg.contains(r#"aria-roledescription="gantt""#) {
        return None;
    }
    let document = usvg::roxmltree::Document::parse(svg).ok()?;
    let grid = document.descendants().find(|node| {
        node.attribute("class")
            .is_some_and(|class| class.split(' ').any(|name| name == "grid"))
    })?;
    let labels: Vec<String> = grid
        .descendants()
        .filter(|node| node.has_tag_name("text"))
        .map(|node| {
            node.descendants()
                .filter_map(|n| n.is_text().then(|| n.text()).flatten())
                .collect()
        })
        .collect();
    let widest = labels
        .iter()
        .map(|label| tick_label_width(label))
        .fold(0.0, f32::max);
    let wanted = (labels.len() as f32 * (widest + GANTT_GAP) + GANTT_MARGINS).min(GANTT_MAX);
    (wanted > GANTT_DEFAULT).then(|| wanted.ceil())
}

/// The width of a date under the time axis. merman sets one at 10 px.
fn tick_label_width(label: &str) -> f32 {
    let style = merman::svg::TextStyle {
        font_size: 10.0,
        ..Default::default()
    };
    text::width(label, &style) as f32
}

/// One tick of a time axis: its position, its line, its text element and the date.
static TICK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(<g class="tick"[^>]*translate\(([-0-9.]+),[^>]*>)(<line [^>]*>)(<text [^>]*>([^<]*)</text>)"#)
        .expect("a fixed pattern")
});

static ACTOR_DOT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r##"(<circle [^>]*stroke=)"#000""##).expect("a fixed pattern"));

/// The colours merman writes as literals and offers no theme variable for, and the dates of a Gantt
/// chart that still touch.
pub(super) fn finish(svg: &str, colours: &DiagramColours) -> String {
    let is = |family: &str| svg.contains(&format!(r#"aria-roledescription="{family}""#));
    if is("er") {
        // The circle that means zero hides the edge under it.
        let ground = format!(r#"<circle fill="{}""#, css(colours.ground));
        return svg.replace(r#"<circle fill="white""#, &ground);
    }
    if is("journey") {
        let ground = format!(r#"${{1}}"{}""#, css(colours.ground));
        return ACTOR_DOT.replace_all(svg, ground).into_owned();
    }
    if is("gantt") {
        return thin_ticks(svg, colours);
    }
    svg.to_string()
}

/// Draw the grid in the rule colour, and drop each date that would touch the one before it.
///
/// An axis that steps by two days starts again at each month, so the last date of a month and the
/// first one of the next can be a day apart. The grid line of a dropped date stays.
fn thin_ticks(svg: &str, colours: &DiagramColours) -> String {
    let rule = css(colours.rule);
    let mut last: Option<(f32, f32)> = None;
    TICK.replace_all(svg, |tick: &regex::Captures| {
        let x: f32 = tick[2].parse().unwrap_or(0.0);
        let half = tick_label_width(&tick[5]) / 2.0;
        // A smaller position is the start of the second axis, which `topAxis` draws.
        let touches = last.is_some_and(|(at, right)| x > at && x - half < right + 2.0);
        if !touches {
            last = Some((x, x + half));
        }
        let line = tick[3].replace("currentColor", &rule);
        let label = if touches { "" } else { &tick[4] };
        format!("{}{line}{label}", &tick[1])
    })
    .into_owned()
}
