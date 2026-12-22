//! The HTML engine seam: a page and a palette in, an SVG out, and the registry of engines.
//!
//! An `html` figure is a page that an agent wrote. The interface draws it as a still picture, and an
//! engine is a library behind [`HtmlEngine`]. No type of an engine library appears here. The base
//! registers `takumi` with the Cargo feature `html-figures`, and an edition adds or replaces an
//! engine on `kubiq_app::Contributions::html_engines`. With no engine, the host does not offer the
//! format.
//!
//! [`render`] is the only way in. It checks the page again (`kubiq_figure::html`), because a figure
//! can come from another host. It gives the engine a thread and a time limit, and it refuses a
//! picture that is too large or that names something outside itself. The answer is an SVG, so the
//! card, the dialog, *Copy* and *Save to project* treat it as any other one.
//!
//! **Nothing here may run on the frame thread.** The first page also reads the system fonts.

use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use kubiq_proto::figure::{CHAT_WIDTH, HTML_MAX_HEIGHT, html, limit};

use super::diagrams::{self, DiagramColours, DiagramImage, DiagramPalette};

mod raster;
#[cfg(feature = "html-figures")]
mod takumi;

/// How long an engine can take for one page.
const TIMEOUT: Duration = Duration::from_secs(2);

/// The most engine threads at one time. A page that takes too long keeps its thread until it ends.
const RUNNING_MAX: usize = 4;

/// How long a page waits for one of those threads. A transcript can ask for many pages at once.
const PLACE_WAIT: Duration = Duration::from_secs(10);

/// The largest SVG of one page.
const SVG_MAX: usize = 8 * 1024 * 1024;

/// What an engine draws. The page passed the check of `kubiq_figure::html`.
pub struct Page {
    pub html: String,
    /// The width of the page, in CSS pixels. The engine chooses the height.
    pub width: f32,
    pub dark: bool,
    /// The custom properties and their values: `("--bg", "#101014")`.
    pub palette: Vec<(&'static str, String)>,
}

impl Page {
    fn new(html: &str, colours: &DiagramColours) -> Self {
        Self {
            html: html.to_string(),
            width: CHAT_WIDTH as f32,
            dark: colours.palette == DiagramPalette::Dark,
            palette: palette(colours),
        }
    }

    /// The style sheet that comes before the page's own: the palette, and the text of Kubiq.
    pub fn base_css(&self) -> String {
        let palette: String = self
            .palette
            .iter()
            .map(|(name, value)| format!("{name}:{value};"))
            .collect();
        format!(
            ":root{{{palette}}}body{{margin:0;padding:16px;color:var(--text);\
             font-family:sans-serif;font-size:14px;line-height:1.45}}"
        )
    }
}

/// The tokens a page can use, as opaque colours. `help/html.md` in `kubiq-figure` lists the names.
fn palette(c: &DiagramColours) -> Vec<(&'static str, String)> {
    const SERIES: [&str; 8] = [
        "--c1", "--c2", "--c3", "--c4", "--c5", "--c6", "--c7", "--c8",
    ];
    let named = [
        ("--bg", c.ground),
        ("--surface", c.node),
        ("--border", c.rule),
        ("--text", c.text),
        ("--muted", c.muted),
        ("--accent", c.accent),
        ("--accent-soft", c.accent_fill),
        ("--success", c.series[5]),
        ("--warning", c.note_outline),
        ("--danger", c.danger),
    ];
    named
        .into_iter()
        .chain(SERIES.into_iter().zip(c.series))
        .map(|(name, colour)| (name, format!("#{colour:06x}")))
        .collect()
}

/// One HTML library.
pub trait HtmlEngine: Send + Sync {
    /// The stable id, such as `takumi`. A second engine with the same id replaces the first.
    fn id(&self) -> &'static str;

    /// Read what the first page needs, such as fonts. The time limit does not include it.
    fn prepare(&self) {}

    /// Draw the page as one SVG with a `viewBox`. It must load nothing: no address, no file.
    fn draw(&self, page: &Page) -> Result<String, String>;
}

/// The HTML engines of this build, in order of preference.
#[derive(Clone, Default)]
pub struct Registry {
    engines: Vec<Arc<dyn HtmlEngine>>,
}

impl Registry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// The engines of the base: `takumi`, with the Cargo feature `html-figures`.
    pub fn with_defaults() -> Self {
        #[allow(unused_mut)]
        let mut registry = Self::new();
        #[cfg(feature = "html-figures")]
        registry.register(Arc::new(takumi::Takumi));
        registry
    }

    /// Add an engine. An engine with the same id gives up its place to the new one.
    pub fn register(&mut self, engine: Arc<dyn HtmlEngine>) {
        match self.engines.iter_mut().find(|it| it.id() == engine.id()) {
            Some(held) => *held = engine,
            None => self.engines.push(engine),
        }
    }

    /// Take one engine away. The answer says whether it was there.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.engines.len();
        self.engines.retain(|held| held.id() != id);
        before != self.engines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.engines.is_empty()
    }

    fn first(&self) -> Option<&Arc<dyn HtmlEngine>> {
        self.engines.first()
    }
}

static INSTALLED: OnceLock<Registry> = OnceLock::new();

/// Install the engines of this process, before the first window. With no call, the base's own hold.
///
/// # Panics
/// If the engines were already used or installed.
pub fn install(registry: Registry) {
    if INSTALLED.set(registry).is_err() {
        panic!("html_engine: the engines were already installed");
    }
}

fn installed() -> &'static Registry {
    INSTALLED.get_or_init(Registry::with_defaults)
}

/// Whether this build can draw a page.
pub fn available() -> bool {
    !installed().is_empty()
}

/// What stands before a page in the queue of the diagrams, where a source is otherwise Mermaid.
const MARK: &str = "\0html\0";

/// The source under which the diagram queue draws a page.
pub fn queued(page: &str) -> String {
    format!("{MARK}{page}")
}

/// The page of such a source, or `None` for a diagram.
pub fn unqueued(source: &str) -> Option<&str> {
    source.strip_prefix(MARK)
}

/// Draw one page in one set of colours. The error is a sentence for the agent and for the card.
pub fn render(source: &str, colours: &DiagramColours) -> Result<DiagramImage, String> {
    let engine = installed()
        .first()
        .ok_or_else(|| "this build has no HTML engine".to_string())?;
    render_with(engine, source, colours, TIMEOUT)
}

fn render_with(
    engine: &Arc<dyn HtmlEngine>,
    source: &str,
    colours: &DiagramColours,
    timeout: Duration,
) -> Result<DiagramImage, String> {
    html::check(source)?;
    let place = Place::take(PLACE_WAIT).ok_or("the HTML engine is busy with other pages")?;
    engine.prepare();
    let (worker, page) = (engine.clone(), Page::new(source, colours));
    let drawn = limit::within("html", timeout, move || {
        let _place = place;
        let svg = worker.draw(&page)?;
        if svg.len() > SVG_MAX {
            return Err("the picture of this page is too large. Draw a smaller part".into());
        }
        if let Some(address) = outside(&svg) {
            let address: String = address.chars().take(40).collect();
            return Err(format!("the page names \"{address}\", which is outside it"));
        }
        raster::settle(svg)
    });
    let svg = drawn.map_err(|stopped| match stopped {
        limit::Stopped::Late => format!(
            "the page took more than {} seconds. Draw a smaller part",
            timeout.as_secs_f32()
        ),
        limit::Stopped::Panicked => "the HTML engine stopped on this page".into(),
        limit::Stopped::NotStarted(error) => format!("the HTML engine did not start: {error}"),
    })??;
    let (width, height) =
        diagrams::view_box(&svg).ok_or("the page is empty, so there is no picture")?;
    if f64::from(height) > HTML_MAX_HEIGHT {
        return Err(format!(
            "the page is {height:.0} high, and the limit is {HTML_MAX_HEIGHT}. Draw a smaller part"
        ));
    }
    Ok(DiagramImage {
        bytes: svg.into_bytes(),
        width,
        height,
    })
}

/// A reference in the SVG that is not a part of it. The rasteriser reads a file for such a one.
fn outside(svg: &str) -> Option<&str> {
    svg.match_indices("href=\"").find_map(|(at, name)| {
        let value = svg[at + name.len()..].split('"').next().unwrap_or_default();
        let inside = value.starts_with('#')
            || value.starts_with("data:image/png;")
            || value.starts_with("data:image/jpeg;");
        (!inside).then_some(value)
    })
}

/// One of the places for an engine thread. The thread gives it back when it ends.
struct Place;

static RUNNING: Mutex<usize> = Mutex::new(0);
static FREE: Condvar = Condvar::new();

impl Place {
    /// A place, or `None` when none got free in `wait`.
    fn take(wait: Duration) -> Option<Self> {
        let running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut running, waited) = FREE
            .wait_timeout_while(running, wait, |running| *running >= RUNNING_MAX)
            .unwrap_or_else(PoisonError::into_inner);
        if waited.timed_out() {
            return None;
        }
        *running += 1;
        Some(Place)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        *RUNNING.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        FREE.notify_one();
    }
}

#[cfg(test)]
#[path = "html_engine/tests.rs"]
mod tests;
