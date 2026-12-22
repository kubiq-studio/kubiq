//! The figures this window draws: what a card, the dialog and a figure's tab read.
//!
//! The record of a figure is the conversation's ([`super::conversation::ConvBlock::Figure`]). What
//! is here is the window's own: the pictures made from a record, the figures that an agent in a
//! terminal pane showed, and which figure the dialog holds. Nothing here draws, and nothing here
//! names a colour.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use kubiq_archify::motion::{GroupAlpha, Overlay};
use kubiq_archify::scene::{GroupId, GroupKind, Scene};
use kubiq_proto::figure::{CARD_MAX_HEIGHT, Drawn, FigureId, FigureRecord, Format, Step};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::work::AgentId;

use crate::app::DiagramPicture;

/// How long the playback rests on one step.
pub const STEP_REST: std::time::Duration = std::time::Duration::from_millis(1800);

/// How visible a group outside the step is. A frame stays clearer, because it says where the lit
/// nodes are.
const DIM: f64 = 0.16;
const DIM_FRAME: f64 = 0.55;

/// The height of a card's picture area when nothing says how large the picture is.
const UNKNOWN_HEIGHT: f32 = 160.0;

/// One revision, as far as this window can draw it.
#[derive(Clone)]
pub enum Picture {
    /// Painted by `ui/archify/paint.rs`.
    Scene(Arc<Scene>),
    /// An SVG that GPUI rasterises.
    Image(DiagramPicture),
    /// The renderer has not answered yet.
    Pending,
    /// The source does not draw, and why.
    Refused(String),
    /// No renderer of this build takes the format.
    Unsupported(Format),
}

impl Picture {
    /// The picture's own size, where there is one.
    pub fn size(&self) -> Option<(f32, f32)> {
        match self {
            Picture::Scene(scene) => Some((scene.view_box[0] as f32, scene.view_box[1] as f32)),
            Picture::Image(image) => Some((image.width, image.height)),
            Picture::Pending | Picture::Refused(_) | Picture::Unsupported(_) => None,
        }
    }
}

/// Where a figure is shown from, which says what its nodes and its actions can reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Home {
    /// A conversation: its project, and its composer.
    Agent(AgentId),
    /// A terminal pane's agent: the project alone.
    Project(ProjectId),
}

/// The figure in the dialog.
#[derive(Clone)]
pub struct Dialog {
    pub home: Home,
    pub record: FigureRecord,
    pub revision: usize,
    /// The step on screen. `None` is the whole picture.
    pub step: Option<usize>,
    /// Which run of the playback the timer belongs to. `None` while it stands still.
    pub playing: Option<u64>,
}

impl Dialog {
    pub fn drawn(&self) -> Option<&Drawn> {
        self.record.revisions.get(self.revision)
    }

    pub fn steps(&self) -> &[Step] {
        self.drawn().map_or(&[], |drawn| drawn.steps.as_slice())
    }

    /// Go one step on. Past the last step the picture is whole again and the playback ends.
    pub fn advance(&mut self) {
        let next = self.step.map_or(0, |at| at + 1);
        self.step = (next < self.steps().len()).then_some(next);
        if self.step.is_none() {
            self.playing = None;
        }
    }

    /// Go one step back. Before the first step the picture is whole.
    pub fn back(&mut self) {
        self.step = match self.step {
            Some(at) => at.checked_sub(1),
            None => self.steps().len().checked_sub(1),
        };
    }
}

/// What the Copy and the Save menus offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Export {
    Png,
    Svg,
    Source,
}

impl Export {
    pub const ALL: [Export; 3] = [Export::Png, Export::Svg, Export::Source];

    pub fn label(self) -> &'static str {
        match self {
            Export::Png => "PNG",
            Export::Svg => "SVG",
            Export::Source => "source",
        }
    }
}

/// What the open menu does with the format that is picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAct {
    Copy,
    Save,
}

/// The open Copy or Save menu.
#[derive(Clone)]
pub struct Menu {
    pub act: MenuAct,
    pub at: (f32, f32),
    pub title: String,
    pub home: Home,
    pub drawn: Arc<Drawn>,
    /// Whether the window has a picture. Without one only the source can go.
    pub pictured: bool,
}

/// The source and the size a scene was read with, and the scene.
type HeldScene = (String, [f64; 2], Arc<Scene>);

#[derive(Default)]
pub struct Figures {
    /// Each scene behind an `Arc`, by revision key, so a frame copies a pointer. The source and the
    /// size say whether the key still names the same revision: the host drops the oldest one of a
    /// long list, and the rest move down.
    scenes: RefCell<HashMap<String, HeldScene>>,
    /// Each agent SVG that was read, by its markup and the text colour it was read with.
    pub svgs: RefCell<HashMap<(String, String), Picture>>,
    /// The figures of terminal panes, each with the project its tab is in.
    pub shown: HashMap<FigureId, (ProjectId, FigureRecord)>,
    pub dialog: Option<Dialog>,
    pub menu: Option<Menu>,
    /// Counts the runs of the playback.
    pub runs: u64,
    /// The figure that the *Save to project* dialog asks a path for.
    pub saving: Option<(ProjectId, Arc<Drawn>)>,
    /// The writes of *Save to project* that the host has not answered.
    pub writes: Vec<(ProjectId, String)>,
    /// Figures of a terminal pane whose project is not on screen. Their tabs open when it is.
    pub waiting: Vec<(ProjectId, FigureId)>,
}

impl Figures {
    /// The scene of a revision, shared. `None` where the host sent none.
    pub fn scene(&self, key: &str, drawn: &Drawn) -> Option<Arc<Scene>> {
        let scene = drawn.scene.as_ref()?;
        let mut held = self.scenes.borrow_mut();
        if let Some((source, size, kept)) = held.get(key)
            && *size == scene.view_box
            && *source == drawn.source
        {
            return Some(kept.clone());
        }
        let shared = Arc::new(scene.clone());
        held.insert(
            key.to_string(),
            (drawn.source.clone(), scene.view_box, shared.clone()),
        );
        Some(shared)
    }
}

/// What one revision of a figure is kept under: its picture, and its camera in the dialog.
pub fn revision_key(id: &FigureId, revision: usize) -> String {
    format!("figure-{id}-{revision}")
}

/// How a picture sits in a card: its scaled size, and how much of the height the card shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub scale: f32,
    pub width: f32,
    pub height: f32,
    /// At most [`CARD_MAX_HEIGHT`].
    pub shown: f32,
}

impl Fit {
    /// Whether the card cuts the picture.
    pub fn cut(&self) -> bool {
        self.height > self.shown + 0.5
    }
}

/// Fit a picture to the width of a card. A small picture keeps its own size.
pub fn fit(natural: (f32, f32), available: f32) -> Fit {
    let (width, height) = natural;
    let scale = if width > available && width > 0.0 {
        available / width
    } else {
        1.0
    };
    let height = (height * scale).max(1.0);
    Fit {
        scale,
        width: width * scale,
        height,
        shown: height.min(CARD_MAX_HEIGHT as f32),
    }
}

/// The size a card holds for a revision: what the record says, else what the picture says.
pub fn natural_size(drawn: &Drawn, picture: &Picture, available: f32) -> (f32, f32) {
    if drawn.width > 0.0 && drawn.height > 0.0 {
        return (drawn.width as f32, drawn.height as f32);
    }
    picture.size().unwrap_or((available, UNKNOWN_HEIGHT))
}

/// The overlay that lights the groups of `step` and dims the rest.
pub fn step_overlay(scene: &Scene, step: &Step) -> Overlay {
    let group_alpha = scene
        .groups
        .iter()
        .enumerate()
        .filter(|(_, group)| !step.groups.contains(&group.id))
        .map(|(ix, group)| GroupAlpha {
            group: GroupId(ix as u32),
            alpha: match group.kind {
                GroupKind::Frame => DIM_FRAME,
                _ => DIM,
            },
        })
        .collect();
    Overlay {
        group_alpha,
        ..Overlay::default()
    }
}

/// The node of a scene at a point of its view box.
pub fn node_at(scene: &Scene, at: [f64; 2], slop: f64) -> Option<&str> {
    let group = scene.group(scene.hit_test(at, slop)?)?;
    match group.kind {
        GroupKind::Node => group.node_id.as_deref(),
        _ => None,
    }
}

/// The start of a question about a figure, or about one node of it, for the composer.
pub fn question(record: &FigureRecord, node: Option<&str>) -> String {
    let figure = format!("About the figure \"{}\" ({})", record.title, record.id);
    let Some(node) = node else {
        return format!("{figure}: ");
    };
    let label = record
        .latest()
        .and_then(|drawn| drawn.nodes.get(node))
        .map(|meta| meta.label.as_str())
        .filter(|label| !label.is_empty())
        .unwrap_or(node);
    format!("{figure}, node \"{label}\" ({node}): ")
}

/// What *Ask the agent to correct it* puts into the composer.
pub fn correction(record: &FigureRecord, reason: &str) -> String {
    format!(
        "Kubiq cannot draw the figure \"{}\" ({}): {reason}. Correct the source and draw it again \
         with the same id.",
        record.title,
        record.id,
        reason = reason.trim_end_matches('.')
    )
}

/// A file name made from a figure's title, without an extension.
pub fn file_stem(title: &str) -> String {
    let mut stem = String::new();
    for c in title.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            stem.push(c);
        } else if !stem.is_empty() && !stem.ends_with('-') {
            stem.push('-');
        }
    }
    let stem: String = stem.trim_matches('-').chars().take(60).collect();
    match stem.trim_end_matches('-') {
        "" => "figure".to_string(),
        stem => stem.to_string(),
    }
}

/// The path that *Save to project* suggests.
pub fn save_path(title: &str, drawn: &Drawn, export: Export) -> String {
    let extension = match export {
        Export::Png => "png",
        Export::Svg => "svg",
        Export::Source => drawn.format.extension(),
    };
    format!("{}.{extension}", file_stem(title))
}

/// The closed Mermaid fences of a message, as the sources that its text view hands to a renderer.
///
/// An open fence is still being written, so it is not here: it stays code until it closes.
pub fn closed_mermaid(body: &str) -> Vec<String> {
    if !body.contains("mermaid") {
        return Vec::new();
    }
    let Ok(tree) = markdown::to_mdast(body, &markdown::ParseOptions::gfm()) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    collect(&tree, body, &mut found);
    found
}

fn collect(node: &markdown::mdast::Node, body: &str, found: &mut Vec<String>) {
    let written = node
        .position()
        .and_then(|at| body.get(at.start.offset..at.end.offset));
    if let Some(source) = written.and_then(|written| mermaid_source(node, written)) {
        found.push(source.to_string());
    }
    for child in node.children().into_iter().flatten() {
        collect(child, body, found);
    }
}

/// The source of `node`, when it is a Mermaid fence and `written`, its own markdown, closes it.
pub fn mermaid_source<'a>(node: &'a markdown::mdast::Node, written: &str) -> Option<&'a str> {
    let markdown::mdast::Node::Code(code) = node else {
        return None;
    };
    let mermaid = code
        .lang
        .as_deref()
        .is_some_and(|lang| lang.eq_ignore_ascii_case("mermaid"));
    (mermaid && is_closed(written)).then_some(code.value.as_str())
}

/// Whether a fence's markdown ends in its closing line. A fence in a list or a quote has a prefix
/// on that line.
fn is_closed(written: &str) -> bool {
    let mark = |line: &str, c: char| line.chars().take_while(|it| *it == c).count();
    let Some(open) = written.chars().next().filter(|c| matches!(c, '`' | '~')) else {
        return false;
    };
    let length = mark(written, open);
    let mut lines = written.trim_end().lines();
    lines.next();
    lines.next_back().is_some_and(|last| {
        let last = last.trim_start_matches([' ', '\t', '>']);
        mark(last, open) >= length && last.trim_end().chars().all(|c| c == open)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_proto::figure::FigureState;

    #[test]
    fn a_closed_fence_is_found_and_an_open_one_is_not() {
        let closed = "Text.\n\n```mermaid\nflowchart LR\n  a --> b\n```\n\nMore.";
        assert_eq!(closed_mermaid(closed), vec!["flowchart LR\n  a --> b"]);
        assert!(closed_mermaid("```mermaid\nflowchart LR\n  a --> b").is_empty());
        assert!(closed_mermaid("```mermaid\nflowchart LR\n``").is_empty());
        assert!(closed_mermaid("```mermaid").is_empty());
        assert!(closed_mermaid("```rust\n// mermaid\n```").is_empty());
        let listed = "- one\n\n  ```mermaid\n  flowchart LR\n  ```\n";
        assert_eq!(closed_mermaid(listed), vec!["flowchart LR"]);
    }

    #[test]
    fn a_picture_shrinks_to_the_card_and_never_grows() {
        let small = fit((300.0, 100.0), 700.0);
        assert_eq!(
            (small.width, small.height, small.cut()),
            (300.0, 100.0, false)
        );
        let wide = fit((1400.0, 400.0), 700.0);
        assert_eq!((wide.width, wide.height, wide.scale), (700.0, 200.0, 0.5));
        let tall = fit((700.0, 900.0), 700.0);
        assert!(tall.cut());
        assert_eq!(tall.shown, CARD_MAX_HEIGHT as f32);
    }

    #[test]
    fn a_title_becomes_a_file_name() {
        assert_eq!(
            file_stem("How a prompt gets to the harness"),
            "how-a-prompt-gets-to-the-harness"
        );
        assert_eq!(file_stem("../../etc/passwd"), "etc-passwd");
        assert_eq!(file_stem("  "), "figure");
        let drawn = Drawn::source_only(Format::Mermaid, String::new());
        assert_eq!(save_path("A b", &drawn, Export::Source), "a-b.mmd");
    }

    #[test]
    fn the_playback_goes_through_the_steps_and_back_to_the_whole_picture() {
        let mut drawn = Drawn::source_only(Format::Graph, String::new());
        drawn.steps = vec![Step::default(), Step::default()];
        let mut dialog = Dialog {
            home: Home::Agent(AgentId::generate()),
            record: FigureRecord {
                id: FigureId::generate(),
                title: "T".into(),
                state: FigureState::Ready,
                revisions: vec![drawn],
                brief: None,
                model: None,
            },
            revision: 0,
            step: None,
            playing: Some(1),
        };
        let mut seen = Vec::new();
        for _ in 0..3 {
            dialog.advance();
            seen.push(dialog.step);
        }
        assert_eq!(seen, vec![Some(0), Some(1), None]);
        assert_eq!(dialog.playing, None, "the last step ends the playback");
        dialog.back();
        assert_eq!(dialog.step, Some(1));
        dialog.back();
        dialog.back();
        assert_eq!(dialog.step, None);
    }
}
