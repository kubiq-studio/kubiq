//! The colours a Mermaid diagram is drawn in, and the site config that carries them.
//!
//! merman writes its colours into the markup, so they are an argument of the render and not a later
//! step. **They come from the theme tokens.** [`DiagramColours`] is that set as plain data: the
//! frame thread reads it from the theme, and the background thread draws with it. Each value enters
//! the cache key.

use gpui::Rgba;
use serde_json::{Map, Value, json};

use super::DiagramPalette;
use crate::theme::{Mode, Theme};

/// How many hues a chart, a mind map or a git graph takes in turn before it repeats one.
const SERIES: usize = 8;

/// How much of a series hue fills a shape that holds text. The rest is the ground, so the text
/// keeps its contrast in both modes.
const SERIES_FILL: f32 = 0.28;

/// The tokens a diagram uses, as opaque `0xrrggbb` values.
///
/// `Copy` and with no borrow, so a caller takes it on the frame thread and moves it to the thread
/// that draws. Equal values give an equal cache key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DiagramColours {
    pub palette: DiagramPalette,
    /// What the picture lies on. The picture itself has no background.
    pub ground: u32,
    /// The fill of a node, and its outline.
    pub node: u32,
    pub outline: u32,
    /// A group behind nodes, such as a subgraph or a composite state.
    pub band: u32,
    /// The rule around a group, and a grid line.
    pub rule: u32,
    /// An edge and its arrowhead.
    pub line: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub accent_fill: u32,
    pub note: u32,
    pub note_outline: u32,
    pub danger: u32,
    pub danger_fill: u32,
    pub series: [u32; SERIES],
}

impl DiagramColours {
    /// The colours of the theme the window shows now. **Call it on the frame thread**: the current
    /// theme belongs to that thread.
    pub fn current() -> Self {
        Self::of(&Theme::current())
    }

    /// The colours of one resolved theme.
    pub fn of(theme: &Theme) -> Self {
        let p = &theme.palette;
        let ground = p.surface.pane_bg;
        let on = |colour: Rgba| hex(over(colour, ground, 1.0));
        let tint = |colour: Rgba| hex(over(colour, ground, SERIES_FILL * 0.6));
        let s = &p.status;
        Self {
            palette: match theme.mode {
                Mode::Dark => DiagramPalette::Dark,
                Mode::Light => DiagramPalette::Light,
            },
            ground: hex(ground),
            node: on(p.surface.raised),
            outline: on(p.text.faint),
            band: on(p.surface.base),
            rule: on(p.border.default),
            line: on(p.text.muted),
            text: on(p.text.primary),
            muted: on(p.text.muted),
            accent: on(p.accent.primary),
            accent_fill: hex(over(p.accent.primary, ground, SERIES_FILL)),
            note: tint(s.warning),
            note_outline: on(s.warning),
            danger: on(s.danger),
            danger_fill: tint(s.danger),
            // Two neighbours never share a hue: the accent and the first chart colour are both blue
            // in the built-in themes.
            series: [
                p.accent.primary,
                s.db_chart_2,
                s.db_chart_3,
                s.db_chart_4,
                s.db_chart_1,
                s.success,
                s.warning,
                s.info,
            ]
            .map(on),
        }
    }

    /// The bytes these colours add to a cache key.
    pub(super) fn key_bytes(&self) -> String {
        format!("{self:?}")
    }

    /// A series hue as a fill that text can sit on.
    fn series_fill(&self, index: usize) -> u32 {
        mix(self.series[index % SERIES], self.ground, SERIES_FILL)
    }
}

/// `colour` at `strength`, painted on an opaque `ground`.
fn over(colour: Rgba, ground: Rgba, strength: f32) -> Rgba {
    let a = (colour.a * strength).clamp(0.0, 1.0);
    let channel = |c: f32, g: f32| g + (c - g) * a;
    Rgba {
        r: channel(colour.r, ground.r),
        g: channel(colour.g, ground.g),
        b: channel(colour.b, ground.b),
        a: 1.0,
    }
}

fn hex(colour: Rgba) -> u32 {
    let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u32;
    (byte(colour.r) << 16) | (byte(colour.g) << 8) | byte(colour.b)
}

fn mix(colour: u32, ground: u32, strength: f32) -> u32 {
    let channel = |shift: u32| {
        let (c, g) = ((colour >> shift) & 0xff, (ground >> shift) & 0xff);
        ((g as f32 + (c as f32 - g as f32) * strength).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// The Mermaid site config for one set of colours.
///
/// Theme `base` is the one whose variables are all open, and the look `classic` draws a flat
/// outline. The defaults of merman 0.8.0 stroke a box with a gradient, which has no visible end in
/// dark. Its two widths of 120 make a short state box too wide and wrap a label too early, so both
/// go back to what mermaid.js uses.
///
/// `gantt_width` is for the second pass over a Gantt chart. See `super::gantt_width`.
pub(super) fn site_config(
    colours: &DiagramColours,
    font_family: &str,
    gantt_width: Option<f32>,
) -> merman::MermaidConfig {
    let mut config = json!({
        "theme": "base",
        "look": "classic",
        "fontFamily": font_family,
        "themeVariables": theme_variables(colours, font_family),
        "flowchart": { "minNodeWidth": 0, "wrappingWidth": 200 },
        "state": { "minNodeWidth": 0 },
    });
    if let Some(width) = gantt_width {
        config["gantt"] = json!({ "useWidth": width });
    }
    merman::MermaidConfig::from_value(config)
}

fn theme_variables(c: &DiagramColours, font_family: &str) -> Value {
    let mut vars = Map::new();
    vars.insert(
        "darkMode".into(),
        Value::Bool(c.palette == DiagramPalette::Dark),
    );
    vars.insert("useGradient".into(), Value::Bool(false));
    vars.insert("dropShadow".into(), "none".into());
    vars.insert("fontFamily".into(), font_family.into());

    let mut set = |names: &[&str], colour: u32| {
        for name in names {
            vars.insert((*name).into(), css(colour).into());
        }
    };
    set(
        &[
            "background",
            "edgeLabelBackground",
            "labelBackgroundColor",
            "relationLabelBackground",
            "commitLabelBackground",
            "altSectionBkgColor",
        ],
        c.ground,
    );
    set(
        &[
            "primaryColor",
            "secondaryColor",
            "mainBkg",
            "nodeBkg",
            "actorBkg",
            "labelBoxBkgColor",
            "stateBkg",
            "personBkg",
            "rowEven",
            "attributeBackgroundColorEven",
            "requirementBackground",
            "tagLabelBackground",
        ],
        c.node,
    );
    set(
        &[
            "tertiaryColor",
            "clusterBkg",
            "compositeBackground",
            "compositeTitleBackground",
            "altBackground",
            "rectBkgColor",
            "sectionBkgColor",
            "sectionBkgColor2",
            "excludeBkgColor",
            "rowOdd",
            "attributeBackgroundColorOdd",
        ],
        c.band,
    );
    set(
        &[
            "primaryBorderColor",
            "secondaryBorderColor",
            "nodeBorder",
            "actorBorder",
            "actorLineColor",
            "labelBoxBorderColor",
            "personBorder",
            "requirementBorderColor",
            "tagLabelBorder",
            "doneTaskBorderColor",
            "stateBorder",
        ],
        c.outline,
    );
    set(
        &[
            "tertiaryBorderColor",
            "clusterBorder",
            "compositeBorder",
            "border2",
            "gridColor",
        ],
        c.rule,
    );
    set(
        &[
            "lineColor",
            "arrowheadColor",
            "defaultLinkColor",
            "signalColor",
            "transitionColor",
            "relationColor",
            "specialStateColor",
        ],
        c.line,
    );
    set(
        &[
            "primaryTextColor",
            "secondaryTextColor",
            "tertiaryTextColor",
            "textColor",
            "nodeTextColor",
            "titleColor",
            "actorTextColor",
            "labelTextColor",
            "loopTextColor",
            "signalTextColor",
            "noteTextColor",
            "classText",
            "stateLabelColor",
            "transitionLabelColor",
            "taskTextColor",
            "taskTextLightColor",
            "taskTextDarkColor",
            "taskTextOutsideColor",
            "relationLabelColor",
            "requirementTextColor",
            "commitLabelColor",
            "tagLabelColor",
            "pieTitleTextColor",
            "pieLegendTextColor",
            "scaleLabelColor",
        ],
        c.text,
    );
    set(&["sequenceNumberColor"], c.ground);
    set(&["doneTaskBkgColor"], mix(c.muted, c.ground, SERIES_FILL));
    set(&["noteBkgColor"], c.note);
    set(&["noteBorderColor"], c.note_outline);
    set(
        &["activationBkgColor", "activeTaskBkgColor", "taskBkgColor"],
        c.accent_fill,
    );
    set(
        &[
            "activationBorderColor",
            "activeTaskBorderColor",
            "taskBorderColor",
            "taskTextClickableColor",
        ],
        c.accent,
    );
    set(&["critBkgColor", "errorBkgColor"], c.danger_fill);
    set(
        &[
            "critBorderColor",
            "errorTextColor",
            "todayLineColor",
            "vertLineColor",
        ],
        c.danger,
    );
    // A slice is a full hue, so its text takes the ground and not the text colour.
    set(
        &[
            "pieStrokeColor",
            "pieOuterStrokeColor",
            "pieSectionTextColor",
        ],
        c.ground,
    );

    // The numbered families: mind map and timeline scales, pie slices, git branches, journey fills.
    for index in 0..12 {
        let (hue, fill) = (c.series[index % SERIES], c.series_fill(index));
        set(&[&format!("cScale{index}")], fill);
        set(&[&format!("cScalePeer{index}")], hue);
        set(&[&format!("cScaleInv{index}")], hue);
        set(&[&format!("cScaleLabel{index}")], c.text);
        set(&[&format!("pie{}", index + 1)], hue);
        if index < 8 {
            set(&[&format!("git{index}")], hue);
            set(&[&format!("gitInv{index}")], c.ground);
            set(&[&format!("gitBranchLabel{index}")], c.ground);
            set(&[&format!("fillType{index}")], fill);
            set(&[&format!("actor{index}")], hue);
        }
    }
    vars.insert("pieOpacity".into(), "1".into());
    Value::Object(vars)
}

/// A colour as the CSS a theme variable takes. The value is a token's, never one named here.
pub(super) fn css(colour: u32) -> String {
    format!("#{colour:06x}")
}
