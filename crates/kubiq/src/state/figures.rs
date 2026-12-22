//! The figures this window draws: what a card, the dialog and a figure's tab read.
//!
//! The record of a figure is the conversation's ([`super::conversation::ConvBlock::Figure`]). What
//! is here is the window's own: the pictures made from a record, the figures that an agent in a
//! terminal pane showed, and which figure the dialog holds. Nothing here draws, and nothing here
//! names a colour.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Deref;
use std::rc::Rc;
use std::sync::Arc;

use kubiq_archify::motion::{GroupAlpha, Overlay};
use kubiq_archify::scene::{GroupId, GroupKind, Scene};
use kubiq_draw::Drawing;
use kubiq_proto::figure::{CARD_MAX_HEIGHT, Drawn, FigureId, FigureRecord, Format, Step};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::work::AgentId;
use sha2::{Digest, Sha256};

use crate::app::DiagramPicture;
use crate::state::a2ui::Parsed;
use crate::state::diagrams::Keyed;
use crate::state::html_engine;
use crate::state::pictures::{Pictures, raster_bytes};

/// How long the playback rests on one step.
pub const STEP_REST: std::time::Duration = std::time::Duration::from_millis(1800);

/// How visible a group outside the step is. A frame stays clearer, because it says where the lit
/// nodes are.
const DIM: f64 = 0.16;
const DIM_FRAME: f64 = 0.55;

/// The height of a card's picture area when nothing says how large the picture is.
const UNKNOWN_HEIGHT: f32 = 160.0;

/// The record of a figure, shared. A record holds each revision with its source and its scene, so a
/// card, a click handler and the dialog hold a pointer to it and never a copy.
///
/// What a revision is found under in a cache is a hash of its source. It is kept here, so a frame
/// does not make it again. A changed record is a new `Shared`.
#[derive(Clone, Debug)]
pub struct Shared(Rc<Kept>);

#[derive(Debug)]
struct Kept {
    record: FigureRecord,
    keys: Vec<Keys>,
}

#[derive(Debug, Default)]
struct Keys {
    picture: OnceCell<Rc<str>>,
    diagram: OnceCell<Keyed>,
}

impl From<FigureRecord> for Shared {
    fn from(record: FigureRecord) -> Self {
        let keys = record.revisions.iter().map(|_| Keys::default()).collect();
        Self(Rc::new(Kept { record, keys }))
    }
}

impl Deref for Shared {
    type Target = FigureRecord;

    fn deref(&self) -> &FigureRecord {
        &self.0.record
    }
}

impl PartialEq for Shared {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0) || self.0.record == other.0.record
    }
}

impl Shared {
    /// What the picture of the revision at `at` is kept under. It names the content: a fork of an
    /// agent has the same figure ids, and its next revisions are its own.
    pub fn picture_key(&self, at: usize) -> Rc<str> {
        let make = || {
            let drawn = &self.revisions[at];
            let mut hash = Sha256::new();
            hash.update(drawn.format.id());
            if let Some(scene) = &drawn.scene {
                hash.update(format!("{:?} {}", scene.view_box, scene.items.len()));
            }
            hash.update([0]);
            hash.update(drawn.source.as_bytes());
            let hash = hash.finalize();
            let hex: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
            hex.into()
        };
        self.0.keys[at].picture.get_or_init(make).clone()
    }

    /// The source of the revision at `at`, as the queue of the diagrams takes it.
    pub fn diagram(&self, at: usize) -> &Keyed {
        self.0.keys[at].diagram.get_or_init(|| {
            let drawn = &self.revisions[at];
            Keyed::new(match drawn.format {
                Format::Html => html_engine::queued(&drawn.source),
                _ => drawn.source.clone(),
            })
        })
    }

    /// What the camera of the revision at `at` is kept under in the dialog.
    pub fn camera(&self, at: usize) -> String {
        format!("figure-{}-{}", self.id, self.number(at))
    }
}

/// One revision, as far as this window can draw it.
#[derive(Clone)]
pub enum Picture {
    /// Painted by `ui/archify/paint.rs`.
    Scene(Arc<Scene>),
    /// An SVG that GPUI rasterises.
    Image(DiagramPicture),
    /// An Excalidraw or a draw.io drawing, painted by `ui/viewer/scene.rs`.
    Drawing(Arc<Drawing>),
    /// An A2UI surface with display components only, laid out by `ui/a2ui.rs`. It takes the width
    /// that it gets, so it has no size of its own.
    Blocks(Arc<Parsed>),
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
            Picture::Drawing(drawing) => Some((drawing.bounds.width(), drawing.bounds.height())),
            Picture::Blocks(_)
            | Picture::Pending
            | Picture::Refused(_)
            | Picture::Unsupported(_) => None,
        }
    }

    /// Whether the window shows it, so the dialog can open on it.
    pub fn is_drawn(&self) -> bool {
        self.size().is_some() || matches!(self, Picture::Blocks(_))
    }

    /// About how much memory it takes, for a source of `source` bytes. Never zero.
    pub fn bytes(&self, source: usize) -> usize {
        // What was read from a source is a tree of small values, which take some times its text.
        1 + match self {
            Picture::Image(image) => source + raster_bytes(image.width, image.height),
            Picture::Scene(scene) => source + 256 * scene.items.len(),
            _ => source * 8,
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
    pub record: Shared,
    /// The index in `record`, which is the dialog's own. A new record can move it.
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

    /// Take the new record of the same figure and stay on the revision on screen, by its number.
    ///
    /// The host keeps a limited list, so it can drop that revision. Then the dialog keeps it, with
    /// the ones after it, from its own record. A record that does not follow on from the revision
    /// on screen changes nothing, and neither does one that is older.
    pub fn refresh(&mut self, record: &FigureRecord) {
        if record.is_older(&self.record) {
            return;
        }
        let number = self.record.number(self.revision);
        if let Some(at) = record.index_of(number) {
            self.record = record.clone().into();
            self.revision = at;
            return;
        }
        // The first number that the new record has.
        let first = record.number(0);
        let Some(after) = first.checked_sub(self.record.number(0)) else {
            return;
        };
        let after = usize::try_from(after).unwrap_or(usize::MAX);
        if record.revisions.is_empty()
            || after <= self.revision
            || after > self.record.revisions.len()
        {
            return;
        }
        let mut merged = record.clone();
        merged.dropped = number - 1;
        merged.revisions = self.record.revisions[self.revision..after].to_vec();
        merged.revisions.extend_from_slice(&record.revisions);
        self.record = merged.into();
        self.revision = 0;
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

/// A source that a frame needs and that nothing has read yet.
pub struct Ask {
    pub key: String,
    pub format: Format,
    pub source: String,
    /// The colour of the text that an SVG is read with.
    pub ink: String,
}

#[derive(Default)]
pub struct Figures {
    /// Each scene and each source that was read, by [`Shared::picture_key`]. An SVG has the colour
    /// of the text in its key too.
    pub pictures: RefCell<Pictures<Picture>>,
    /// What the frame turned out to need. A source is read on another thread.
    pub asks: RefCell<Vec<Ask>>,
    /// The cards whose blocks are taller than the card shows, by element id. A layout says so.
    pub cut: RefCell<HashSet<String>>,
    /// The figures of terminal panes, each with the project its tab is in.
    pub shown: HashMap<FigureId, (ProjectId, Shared)>,
    pub dialog: Option<Dialog>,
    /// The dialog's figure waits for its picture, with the node to select. It opens when it is read.
    pub raising: Option<Option<String>>,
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
                dropped: 0,
                saves: 0,
            }
            .into(),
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

    /// The host drops the oldest revision of a long list, so an index moves. The dialog does not.
    #[test]
    fn the_dialog_stays_on_its_revision_when_the_host_drops_one() {
        let drawn = |source: &str| Drawn::source_only(Format::Svg, source.into());
        let mut host = FigureRecord {
            id: FigureId::generate(),
            title: "T".into(),
            state: FigureState::Ready,
            revisions: vec![drawn("1"), drawn("2"), drawn("3")],
            brief: None,
            model: None,
            dropped: 0,
            saves: 0,
        };
        let mut dialog = Dialog {
            home: Home::Agent(AgentId::generate()),
            record: host.clone().into(),
            revision: 1,
            step: None,
            playing: None,
        };
        let camera = dialog.record.camera(1);
        let next = |host: &mut FigureRecord, source: &str| {
            host.revisions.remove(0);
            host.dropped += 1;
            host.revisions.push(drawn(source));
        };
        let sources = |dialog: &Dialog| -> Vec<String> {
            let revisions = dialog.record.revisions.iter();
            revisions.map(|drawn| drawn.source.clone()).collect()
        };
        next(&mut host, "4");
        dialog.refresh(&host);
        assert_eq!(dialog.drawn().unwrap().source, "2");
        // Now the host drops the revision on screen too, two times.
        for (source, held) in [("5", "2345"), ("6", "23456")] {
            next(&mut host, source);
            dialog.refresh(&host);
            assert_eq!(dialog.drawn().unwrap().source, "2");
            assert_eq!(sources(&dialog).concat(), held);
            assert_eq!(dialog.record.camera(dialog.revision), camera);
        }
        // A record that starts after a gap changes nothing.
        host.dropped += 9;
        dialog.refresh(&host);
        assert_eq!(sources(&dialog).concat(), "23456");
        // An older record that arrives late changes nothing either.
        host.dropped -= 9;
        host.saves = 7;
        dialog.refresh(&host);
        (host.saves, host.title) = (6, "Old".into());
        dialog.refresh(&host);
        assert_eq!(dialog.record.title, "T");
    }

    #[test]
    fn a_picture_is_kept_under_its_content() {
        let record = |sources: [&str; 2]| -> Shared {
            FigureRecord {
                id: FigureId::generate(),
                title: "T".into(),
                state: FigureState::Ready,
                revisions: sources
                    .map(|source| Drawn::source_only(Format::Svg, source.into()))
                    .to_vec(),
                brief: None,
                model: None,
                dropped: 0,
                saves: 0,
            }
            .into()
        };
        let (one, fork) = (record(["a", "b"]), record(["a", "c"]));
        assert_eq!(one.picture_key(0), fork.picture_key(0));
        assert_ne!(one.picture_key(1), fork.picture_key(1));
        assert!(Rc::ptr_eq(&one.picture_key(0), &one.clone().picture_key(0)));
    }
}
