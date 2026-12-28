//! The `kubiq-figure` server: one tool, `draw_figure`, that puts a picture into the conversation of
//! the agent that calls it (`crate::figures`). Served on a thread per call
//! ([`super::ServiceReach`]).
//!
//! 1. **Read.** The source is an argument, or a file under the agent's own project folder, resolved
//!    exactly as `kubiq-archify` resolves its paths.
//! 2. **Draw.** The host draws `graph`, `chart` and `archify` and checks their geometry. It reads
//!    `blocks`, `excalidraw` and `drawio` for their errors, and the interface draws them.
//! 3. **Ask a window.** Only the interface can draw `mermaid`, `svg` and `html`, so one window
//!    reports the size and the findings. A preview is the same round trip for every format, because
//!    a picture is drawn in
//!    a window only (`D44`). It says [`Message::FigureRender`] through the host's own voice and
//!    waits in [`crate::browser::Commands`], as a `kubiq-browser` call does, and it takes one of that
//!    server's places. With no window the figure is accepted, and the answer says so.
//! 4. **File.** [`Figures::accept`] keeps the figure, or holds it back once for its findings.
//!
//! A `brief` takes another way: [`Figures::brief`] files a figure that is being drawn, and the call
//! answers at once. The background agent that draws it calls this same tool. Its calls are attempts
//! at that one figure ([`sketch`]), and it can send no brief itself.
//!
//! An error is in-band, for the agent to correct in the same turn.

use std::path::{Path, PathBuf};
use std::time::Duration;

use kubiq_proto::bus::Voice;
use kubiq_proto::figure::{
    Drawn, FIGURE_RENDER_TIMEOUT_SECS, FigureId, FigureRenderAsk, FigureRendered, Format, NodeMeta,
    SOURCE_MAX,
};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use serde_json::{Value, json};

use super::archify::{PathError, relative, resolve, resolve_any};
use super::catalogue::{DRAW_FIGURE, KUBIQ_FIGURE};
use super::registry::AgentFacts;
use super::{BrowserReach, ServiceReach};
use crate::figures::illustrator::Brief;
use crate::figures::store::{Commission, Detail};
use crate::figures::{Attempt, Figures, Filed};

/// The formats this build always draws, in the order the tool prefers them. [`Figures::formats`]
/// adds `html` where the interface has an engine for it.
pub const FORMATS: &[Format] = &[
    Format::Graph,
    Format::Chart,
    Format::Archify,
    Format::Mermaid,
    Format::Blocks,
    Format::Svg,
    Format::Excalidraw,
    Format::Drawio,
];

/// The most files a brief names, and the most bytes in all of them.
const FILES_MAX: usize = 10;
const FILES_BYTES_MAX: usize = 256 * 1024;

/// How the tool reaches a window: the browser's table and its places, and the host's voice.
#[derive(Clone)]
pub struct Window {
    reach: BrowserReach,
    voice: Voice,
}

pub fn reach(figures: Figures, windows: BrowserReach, voice: Voice) -> ServiceReach {
    let window = Window::new(windows, voice);
    ServiceReach {
        slug: KUBIQ_FIGURE,
        call: std::sync::Arc::new(move |tool, args, facts| match tool {
            DRAW_FIGURE => draw_figure(&figures, &window, args, facts),
            _ => Err(format!("unknown tool: {KUBIQ_FIGURE}/{tool}")),
        }),
    }
}

pub(super) fn str_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn format_names(figures: &Figures) -> String {
    let names: Vec<&str> = figures.formats().map(Format::id).collect();
    names.join(", ")
}

/// A format this build draws, or the error that lists them.
fn format_of(figures: &Figures, name: &str) -> Result<Format, String> {
    Format::parse(name)
        .filter(|format| figures.formats().any(|it| it == *format))
        .ok_or_else(|| {
            format!(
                "`format`: this build does not draw \"{name}\". Use one of {}.",
                format_names(figures)
            )
        })
}

fn draw_figure(
    figures: &Figures,
    window: &Window,
    args: &Value,
    facts: &AgentFacts,
) -> Result<Value, String> {
    let asker = figures.asker_of(&facts.key);
    // A brief replaces the format and the source: a background agent draws it (proposal, §6).
    if args.get("brief").is_some_and(|brief| !brief.is_null()) {
        if asker.is_some() {
            return Err(
                "you draw this figure yourself, so you cannot send a brief. Give `format` and \
                 `source`."
                    .to_string(),
            );
        }
        return brief(figures, args, facts);
    }
    if let Some(asker) = asker
        && str_arg(args, "format") != Some("help")
    {
        return sketch(figures, window, args, facts, asker);
    }
    let format = str_arg(args, "format").ok_or_else(|| {
        format!(
            "`format` is required: one of {}, or help",
            format_names(figures)
        )
    })?;
    if format == "help" {
        return help(figures, args).map(Value::String);
    }
    let format = format_of(figures, format)?;
    let (title, replaces) = title_and_replaces(args)?;
    let preview = args
        .get("preview")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    figures.admits(&facts.key, replaces.as_ref())?;

    let roots = [PathBuf::from(&facts.project.path)];
    let source = source_of(&roots, args)?;
    let project = facts.project.id.parse::<ProjectId>().ok();
    let made = make(
        figures,
        window,
        facts,
        Ask {
            title: title.clone().unwrap_or_default(),
            format,
            source: &source,
            preview,
            roots: &roots,
            project,
        },
    )
    .inspect_err(|_| figures.failed(&facts.key, &text_of(&source)))?;

    let described = describe(&made.drawn);
    let findings = made.drawn.findings.join("; ");
    let notes: Vec<String> = made.drawn.notes.iter().cloned().chain(made.said).collect();
    let filed = figures.accept(
        &facts.key,
        Attempt {
            title,
            drawn: made.drawn,
            replaces,
            project,
        },
    )?;
    let mut line = match filed {
        Filed::Shown { id, revision: 1 } => format!("figure {id} drawn, {described}"),
        Filed::Shown { id, revision } => {
            format!("figure {id} drawn as revision {revision}, {described}")
        }
        Filed::Held { id, earlier } => {
            let still = if earlier {
                " The user still sees the revision before it."
            } else {
                ""
            };
            format!(
                "figure {id} is not shown yet. Findings: {findings}.{still} Correct the source and \
                 call {DRAW_FIGURE} again with replaces={id}. The next attempt always shows. If \
                 there is none, the user sees this one at the end of your turn."
            )
        }
    };
    if !findings.is_empty() && !line.contains("Findings:") {
        line.push_str(&format!(". Findings: {findings}"));
    }
    if !notes.is_empty() {
        line.push_str(&format!(". Notes: {}", notes.join("; ")));
    }
    Ok(answer(line, made.picture))
}

/// The caption and the figure to change. One of the two has to be there.
fn title_and_replaces(args: &Value) -> Result<(Option<String>, Option<FigureId>), String> {
    let replaces = match str_arg(args, "replaces") {
        Some(id) => Some(
            FigureId::parse(id)
                .ok_or_else(|| format!("`replaces`: \"{id}\" is not a figure id"))?,
        ),
        None => None,
    };
    let title = str_arg(args, "title").map(str::to_string);
    if title.is_none() && replaces.is_none() {
        return Err("`title` is required: it is the caption of the figure".to_string());
    }
    Ok((title, replaces))
}

fn text_of(source: &Value) -> String {
    match source {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// `brief`: queue the figure for a background agent and answer at once.
fn brief(figures: &Figures, args: &Value, facts: &AgentFacts) -> Result<Value, String> {
    let text = str_arg(args, "brief").ok_or("`brief`: say in words what the figure must show")?;
    within(text.len() as u64, "`brief`")?;
    for other in ["source", "path"] {
        if args.get(other).is_some_and(|value| !value.is_null()) {
            return Err(format!("give `brief` or `{other}`, not both"));
        }
    }
    let (title, replaces) = title_and_replaces(args)?;
    let format = str_arg(args, "format")
        .map(|name| format_of(figures, name))
        .transpose()?;
    let detail = match args.get("detail").filter(|detail| !detail.is_null()) {
        Some(detail) => serde_json::from_value::<Detail>(detail.clone())
            .map_err(|_| "`detail`: use simple or rich".to_string())?,
        None => Detail::default(),
    };
    let files = match args.get("files").filter(|files| !files.is_null()) {
        Some(files) => serde_json::from_value::<Vec<String>>(files.clone())
            .map_err(|_| "`files`: give a list of paths".to_string())?,
        None => Vec::new(),
    };
    let project = facts
        .project
        .id
        .parse::<ProjectId>()
        .map_err(|_| "`brief`: this agent has no project".to_string())?;
    // Read here for the refusal, and again when the background agent starts.
    brief_files(Path::new(&facts.project.path), &files)?;
    let id = figures.brief(
        &facts.key,
        Brief {
            title,
            brief: text.to_string(),
            commission: Commission {
                detail,
                files,
                format,
            },
            replaces,
            project,
        },
    )?;
    let mut line = format!(
        "figure {id} is being drawn in the background. The user sees it when it is ready, so \
         continue your work. To change it after that, send replaces={id}."
    );
    if args.get("preview").and_then(Value::as_bool) == Some(true) {
        line.push_str(" Notes: a brief returns no picture. The background agent looks at it.");
    }
    Ok(Value::String(line))
}

/// The files of a brief, each as its name and its text. Every one is confined to the project as
/// `path` is, symlinks included.
pub fn brief_files(root: &Path, files: &[String]) -> Result<Vec<(String, String)>, String> {
    if files.len() > FILES_MAX {
        return Err(format!("`files`: give {FILES_MAX} at most"));
    }
    let roots = [root.to_path_buf()];
    let mut read = Vec::new();
    let mut size = 0;
    for path in files {
        let text = file(&roots, path).map_err(|reason| format!("`files`: {reason}"))?;
        size += text.len();
        if size > FILES_BYTES_MAX {
            return Err(format!(
                "`files`: they are larger than {} KB in all. Name fewer.",
                FILES_BYTES_MAX / 1024
            ));
        }
        read.push((path.clone(), text));
    }
    Ok(read)
}

/// One attempt of a background agent. It files nothing: the drawing is a draft until the agent
/// ends its turn.
fn sketch(
    figures: &Figures,
    window: &Window,
    args: &Value,
    facts: &AgentFacts,
    asker: String,
) -> Result<Value, String> {
    figures.attempt(&facts.key)?;
    // A window is found by the conversation it shows, which is the one that asked.
    let facts_of_asker = AgentFacts {
        key: asker,
        ..facts.clone()
    };
    let roots = [PathBuf::from(&facts.project.path)];
    let mut text = String::new();
    let made = (|| {
        let format = str_arg(args, "format")
            .ok_or_else(|| format!("`format` is required: one of {}", format_names(figures)))?;
        let format = format_of(figures, format)?;
        let source = source_of(&roots, args)?;
        text = text_of(&source);
        let ask = Ask {
            title: str_arg(args, "title").unwrap_or_default().to_string(),
            format,
            source: &source,
            preview: args.get("preview").and_then(Value::as_bool).unwrap_or(true),
            roots: &roots,
            project: facts.project.id.parse::<ProjectId>().ok(),
        };
        make(figures, window, &facts_of_asker, ask)
    })();
    let kept = made
        .as_ref()
        .map(|made| made.drawn.clone())
        .map_err(String::clone);
    let left = match figures.sketched(&facts.key, &text, kept) {
        0 => "No attempt is left, so end your turn.".to_string(),
        1 => "1 attempt is left.".to_string(),
        left => format!("{left} attempts are left."),
    };
    let made = made.map_err(|error| format!("{error}. {left}"))?;
    let mut line = format!("drawn, {}.", describe(&made.drawn));
    if made.drawn.findings.is_empty() {
        line.push_str(" No findings. End your turn if the figure shows what the brief asks.");
    } else {
        let findings = made.drawn.findings.join("; ");
        line.push_str(&format!(
            " Findings: {findings}. Correct the source and call {DRAW_FIGURE} again."
        ));
    }
    let notes: Vec<String> = made.drawn.notes.iter().cloned().chain(made.said).collect();
    if !notes.is_empty() {
        line.push_str(&format!(" Notes: {}.", notes.join("; ")));
    }
    line.push_str(&format!(" {left}"));
    Ok(answer(line, made.picture))
}

/// The line, with the picture beside it where there is one.
fn answer(line: String, picture: Option<String>) -> Value {
    match picture {
        Some(png) => json!({"png_base64": png, "text": line}),
        None => Value::String(line),
    }
}

/// `format: "help"`: the grammar of the format that `source` names, or the list of formats.
fn help(figures: &Figures, args: &Value) -> Result<String, String> {
    match str_arg(args, "source") {
        Some(name) => Ok(kubiq_figure::help(format_of(figures, name)?)),
        None => Ok(format!(
            "Formats, in the order to prefer them: {}. Call with format=help and source set to one \
             of these names for its grammar, an example and its rules.",
            format_names(figures)
        )),
    }
}

/// `4 nodes, 3 edges, 720x180`, or what is known of it.
fn describe(drawn: &Drawn) -> String {
    let mut parts = Vec::new();
    if drawn.counts.is_empty() {
        parts.push(drawn.format.id().to_string());
    } else {
        parts.push(drawn.counts.clone());
    }
    if drawn.width > 0.0 && drawn.height > 0.0 {
        parts.push(format!("{:.0}x{:.0}", drawn.width, drawn.height));
    }
    parts.join(", ")
}

/// The source: the argument, or the text of the project file `path` names.
fn source_of(roots: &[PathBuf], args: &Value) -> Result<Value, String> {
    let source = args.get("source").filter(|source| !source.is_null());
    match (source, str_arg(args, "path")) {
        (Some(_), Some(_)) => Err("give `source` or `path`, not both".to_string()),
        (None, None) => {
            Err("`source` is required, or `path` for a file in the project".to_string())
        }
        (Some(source), None) => {
            let size = match source {
                Value::String(text) => text.len(),
                other => other.to_string().len(),
            };
            within(size as u64, "`source`")?;
            Ok(source.clone())
        }
        (None, Some(path)) => {
            let text = file(roots, path).map_err(|reason| format!("`path`: {reason}"))?;
            Ok(Value::String(text))
        }
    }
}

/// The text of one file inside the project.
fn file(roots: &[PathBuf], path: &str) -> Result<String, String> {
    let found = resolve(roots, path).map_err(|error| match error {
        PathError::Outside(reason) => reason,
        PathError::Missing(reason) => format!("{path}: {reason}"),
    })?;
    read(&found).map_err(|reason| format!("{path}: {reason}"))
}

fn within(size: u64, what: &str) -> Result<(), String> {
    if size > SOURCE_MAX as u64 {
        return Err(format!(
            "{what} is larger than {} KB. Draw less in one figure.",
            SOURCE_MAX / 1024
        ));
    }
    Ok(())
}

/// `file` is a path that [`resolve`] answered. A link that took its place since then is refused.
fn read(file: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    let (handle, _) = crate::publish::open_checked(file)
        .ok_or("the file cannot be opened, or it changed while Kubiq read it")?;
    handle
        .take(SOURCE_MAX as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    within(bytes.len() as u64, "the file")?;
    String::from_utf8(bytes).map_err(|_| "the file is not UTF-8 text".to_string())
}

struct Ask<'a> {
    title: String,
    format: Format,
    source: &'a Value,
    preview: bool,
    roots: &'a [PathBuf],
    project: Option<ProjectId>,
}

struct Made {
    drawn: Drawn,
    /// A PNG in base64, for a preview that a window drew.
    picture: Option<String>,
    /// What to tell the agent about the window, beside the notes of the drawing.
    said: Vec<String>,
}

/// Draw it, check the paths of its nodes, and ask a window where one is needed.
fn make(
    figures: &Figures,
    window: &Window,
    facts: &AgentFacts,
    ask: Ask<'_>,
) -> Result<Made, String> {
    let mut drawn = figures.draw(ask.format, ask.source)?;
    let mut said = Vec::new();
    for (id, meta) in &mut drawn.nodes {
        said.extend(check_node(ask.roots, id, meta)?);
    }
    let by_window = ask.format.needs_window();
    if !by_window && !ask.preview {
        return Ok(Made {
            drawn,
            picture: None,
            said,
        });
    }
    let asked = window.render(facts, ask.project, &ask.title, &drawn, ask.preview)?;
    let mut picture = None;
    match asked {
        Rendered::Drawn(rendered) => {
            picture = rendered.png_base64.filter(|png| !png.is_empty());
            if by_window {
                drawn.width = rendered.width;
                drawn.height = rendered.height;
                drawn.findings.extend(rendered.findings);
            }
            if ask.preview && picture.is_none() {
                said.push("the window sent no picture".to_string());
            }
        }
        // The host read the source, and it was right. Only the picture is missing.
        Rendered::Refused(reason) if !by_window => {
            said.push(format!("there is no picture: {reason}"));
        }
        Rendered::Refused(reason) => return Err(reason),
        Rendered::NoWindow => {
            if by_window {
                said.push(
                    "no Kubiq window drew it, so its size is unknown and nothing checked it"
                        .to_string(),
                );
            }
            if ask.preview {
                said.push("there is no picture, because no Kubiq window answered".to_string());
            }
        }
    }
    Ok(Made {
        drawn,
        picture,
        said,
    })
}

/// Check the `path` of one node. Outside the project is an error. A file that does not exist is a
/// remark, because an agent can draw what it is about to write. A good path becomes relative to the
/// project.
fn check_node(roots: &[PathBuf], id: &str, meta: &mut NodeMeta) -> Result<Option<String>, String> {
    let Some(path) = meta.path.clone() else {
        return Ok(None);
    };
    match resolve_any(roots, &path) {
        Ok(found) => {
            meta.path = relative(roots, &found);
            Ok(None)
        }
        Err(PathError::Outside(reason)) => Err(format!("node `{id}`, `path`: {reason}")),
        Err(PathError::Missing(_)) => {
            // Nothing is there, so its nearest folder that exists has to be inside.
            let parents = Path::new(&path).ancestors().skip(1);
            for parent in parents.filter(|parent| !parent.as_os_str().is_empty()) {
                match resolve_any(roots, &parent.to_string_lossy()) {
                    Ok(_) => break,
                    Err(PathError::Outside(_)) => {
                        return Err(format!(
                            "node `{id}`, `path`: {path} is not inside a project root"
                        ));
                    }
                    Err(PathError::Missing(_)) => {}
                }
            }
            Ok(Some(format!("node `{id}`: {path} does not exist")))
        }
    }
}

/// What became of a round trip to a window.
enum Rendered {
    Drawn(FigureRendered),
    /// The window cannot draw it, and says why.
    Refused(String),
    /// No window was there, or it did not answer in time.
    NoWindow,
}

impl Window {
    pub fn new(reach: BrowserReach, voice: Voice) -> Self {
        Self { reach, voice }
    }

    /// Check an SVG as a figure of the agent `facts` names, and draw it. Answers the drawing and
    /// its PNG in base64, where a window made one.
    pub fn draw_svg(
        &self,
        figures: &Figures,
        facts: &AgentFacts,
        title: &str,
        svg: String,
    ) -> Result<(Drawn, Option<String>), String> {
        let made = make(
            figures,
            self,
            facts,
            Ask {
                title: title.to_string(),
                format: Format::Svg,
                source: &Value::String(svg),
                preview: true,
                roots: &[],
                project: facts.project.id.parse().ok(),
            },
        )?;
        Ok((made.drawn, made.picture))
    }

    /// Ask one window to draw. An error is that every place is taken.
    fn render(
        &self,
        facts: &AgentFacts,
        project: Option<ProjectId>,
        title: &str,
        drawn: &Drawn,
        picture: bool,
    ) -> Result<Rendered, String> {
        let Some(project_id) = project else {
            return Ok(Rendered::NoWindow);
        };
        let _slot = self.reach.claim().ok_or_else(|| {
            format!(
                "busy: {} calls already wait for a window. Wait for one to finish and try again.",
                super::browser::MAX_CALLS
            )
        })?;
        let (req_id, waiting) = self.reach.commands.raise(&facts.key);
        self.voice.say(Message::FigureRender {
            project_id,
            req_id,
            ask: Box::new(FigureRenderAsk {
                title: title.to_string(),
                drawn: drawn.clone(),
                picture,
            }),
        });
        let bound = Duration::from_secs(FIGURE_RENDER_TIMEOUT_SECS);
        // The table carries text, and its own `Err` is a window that is missing or silent. The
        // answer of a window that did reply is inside the text ([`answered`]).
        let text = match self.reach.commands.wait(req_id, &waiting, bound) {
            Ok(text) => text,
            Err(reason) => {
                tracing::debug!(agent = %facts.key, "no window drew a figure: {reason}");
                return Ok(Rendered::NoWindow);
            }
        };
        Ok(
            match serde_json::from_str::<Result<FigureRendered, String>>(&text) {
                Ok(Ok(rendered)) => Rendered::Drawn(rendered),
                Ok(Err(reason)) => Rendered::Refused(reason),
                Err(error) => {
                    tracing::warn!("a window's figure answer does not read: {error}");
                    Rendered::NoWindow
                }
            },
        )
    }
}

/// A window's answer as [`crate::browser::Commands`] carries it.
pub fn answered(result: &Result<Box<FigureRendered>, String>) -> crate::browser::Outcome {
    serde_json::to_string(result).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::Commands;
    use crate::figures::test_support::figures_with;
    use crate::mcp::registry::{ProjectFacts, Registry};
    use crate::mcp::server::{Serving, start};
    use kubiq_proto::bus::{FromClient, HostEnd, Hub};
    use std::sync::Arc;

    /// A 1x1 answer is enough: the listener does not read the picture.
    const PNG: &str = "iVBORw0KGgo=";
    const GRAPH: &str =
        r#"{"nodes": {"a": {"label": "A"}, "b": {"label": "B"}}, "edges": ["a -> b"]}"#;

    struct Rig {
        figures: Figures,
        root: tempfile::TempDir,
        project: tempfile::TempDir,
        commands: Arc<Commands>,
        reach: ServiceReach,
        facts: AgentFacts,
        host: HostEnd,
        _hub: Hub,
    }

    fn rig() -> Rig {
        rig_with(false)
    }

    /// `html` says that the interface has an HTML engine.
    fn rig_with(html: bool) -> Rig {
        let (figures, root, hub, host) = figures_with(html);
        let project = tempfile::tempdir().unwrap();
        let commands = Arc::new(Commands::new());
        let facts = AgentFacts {
            key: kubiq_proto::work::AgentId::generate().to_string(),
            project: ProjectFacts {
                id: ProjectId::generate().to_string(),
                path: project.path().display().to_string(),
                ..Default::default()
            },
            ..Default::default()
        };
        Rig {
            reach: reach(
                figures.clone(),
                BrowserReach::new(commands.clone()),
                host.voice(),
            ),
            figures,
            root,
            project,
            commands,
            facts,
            host,
            _hub: hub,
        }
    }

    impl Rig {
        fn call(&self, args: Value) -> Result<Value, String> {
            (self.reach.call)(DRAW_FIGURE, &args, &self.facts)
        }

        fn text(&self, args: Value) -> String {
            match self.call(args).expect("the call is answered") {
                Value::String(text) => text,
                other => panic!("expected text, got {other}"),
            }
        }

        /// Call while something answers the render that the call asks for.
        fn call_with(
            &self,
            args: Value,
            answer: impl FnOnce(FigureRenderAsk) -> crate::browser::Outcome,
        ) -> Result<Value, String> {
            std::thread::scope(|scope| {
                let calling = scope.spawn(|| (self.reach.call)(DRAW_FIGURE, &args, &self.facts));
                let Ok(FromClient::Said {
                    message: Message::FigureRender { req_id, ask, .. },
                    ..
                }) = self.host.recv_timeout(Duration::from_secs(5))
                else {
                    panic!("the call asked no window");
                };
                assert!(self.commands.finish(req_id, answer(*ask)));
                calling.join().unwrap()
            })
        }

        fn files(&self) -> usize {
            let dir = self
                .root
                .path()
                .join("sessions")
                .join(&self.facts.key)
                .join("figures");
            std::fs::read_dir(dir).map_or(0, |entries| entries.count())
        }
    }

    fn window_said(rendered: FigureRendered) -> crate::browser::Outcome {
        answered(&Ok(Box::new(rendered)))
    }

    #[test]
    fn a_graph_is_drawn_with_no_window_and_answers_one_line() {
        let rig = rig();
        let source: Value = serde_json::from_str(GRAPH).unwrap();
        let text = rig.text(json!({"title": "T", "format": "graph", "source": source}));
        let id = FigureId::find_all(&text);
        assert_eq!(id.len(), 1, "{text}");
        assert!(text.contains("drawn"), "{text}");
        assert_eq!(rig.files(), 1);
    }

    /// The host reads these formats itself, so an error comes back with no window.
    #[test]
    fn blocks_and_the_drawings_are_read_with_no_window() {
        let rig = rig();
        for format in ["blocks", "excalidraw", "drawio", "archify"] {
            let help = rig.text(json!({"format": "help", "source": format}));
            let example = help
                .split("```")
                .nth(1)
                .unwrap()
                .split_once('\n')
                .unwrap()
                .1;
            let text = rig.text(json!({"title": "T", "format": format, "source": example}));
            assert!(text.contains("drawn"), "{format}: {text}");
            assert!(!text.contains("window"), "{format}: {text}");
        }
        assert_eq!(rig.files(), 4);
        let button = json!({"components": [{"id": "root", "component": "Button"}]});
        for (format, source, says) in [
            ("blocks", button, "components[0] \"root\": Button is not"),
            (
                "excalidraw",
                json!({"elements": [{"type": "text"}]}),
                "elements[0].x",
            ),
            ("drawio", json!("<mxfile>"), "did not parse"),
        ] {
            let args = json!({"title": "T", "format": format, "source": source});
            let error = rig.call(args).unwrap_err();
            assert!(error.contains(says), "{format}: {error}");
        }
        let mut document = kubiq_archify::guide::starter("architecture", "T", "t").unwrap();
        document["components"][0]["sources"] = json!([{"path": "/etc/passwd"}]);
        let args = json!({"title": "T", "format": "archify", "source": document});
        assert!(
            rig.call(args)
                .unwrap_err()
                .contains("not inside a project root")
        );
    }

    #[test]
    fn help_and_the_refusals_file_nothing() {
        let rig = rig();
        assert!(rig.text(json!({"format": "help"})).contains("graph"));
        assert!(
            !rig.text(json!({"format": "help", "source": "graph"}))
                .is_empty()
        );
        for (args, says) in [
            (json!({"title": "T", "brief": "draw it"}), "brief"),
            (json!({"title": "T"}), "`format` is required"),
            (
                json!({"title": "T", "format": "html", "source": "x"}),
                "does not draw",
            ),
            (json!({"format": "help", "source": "html"}), "does not draw"),
            (
                json!({"format": "mermaid", "source": "graph TD"}),
                "`title`",
            ),
            (
                json!({"title": "T", "format": "mermaid"}),
                "`source` is required",
            ),
            (
                json!({"title": "T", "format": "mermaid", "source": "a", "path": "b"}),
                "not both",
            ),
            (
                json!({"format": "mermaid", "source": "a", "replaces": "../../x"}),
                "is not a figure id",
            ),
            (
                json!({"format": "mermaid", "source": "a", "replaces": FigureId::generate().as_str()}),
                "has no figure",
            ),
            (
                json!({"title": "T", "format": "svg", "source": "x".repeat(SOURCE_MAX + 1)}),
                "larger than 64 KB",
            ),
        ] {
            let error = rig.call(args.clone()).unwrap_err();
            assert!(error.contains(says), "{args} -> {error}");
        }
        assert_eq!(rig.files(), 0);
    }

    #[test]
    fn html_is_a_format_only_where_the_interface_draws_it() {
        let help = json!({"format": "help"});
        assert!(!rig().text(help.clone()).contains("html"));
        let rig = rig_with(true);
        assert!(rig.text(help).contains("drawio, html"));
        let grammar = rig.text(json!({"format": "help", "source": "html"}));
        assert!(grammar.contains("--accent"), "{grammar}");
        // The host's own check answers, with no window.
        let script = json!({"title": "T", "format": "html", "source": "<script>1</script>"});
        let error = rig.call(script).unwrap_err();
        assert!(error.contains("script"), "{error}");
        assert_eq!(rig.files(), 0);
    }

    #[test]
    fn a_window_reports_the_size_of_a_mermaid_figure_and_its_findings_hold_it_back_once() {
        let rig = rig();
        let _feed = rig.figures.feed(rig.facts.key.parse().unwrap());
        let flawed = || {
            window_said(FigureRendered {
                width: 300.0,
                height: 200.0,
                findings: vec!["\"A\" is cut".to_string()],
                png_base64: None,
            })
        };
        let args = json!({"title": "T", "format": "mermaid", "source": "graph TD; A-->B"});
        let held = rig
            .call_with(args, |ask| {
                assert!(!ask.picture);
                flawed()
            })
            .unwrap();
        let held = held.as_str().unwrap();
        assert!(held.contains("is not shown yet"), "{held}");
        assert!(held.contains("\"A\" is cut"), "{held}");
        let id = FigureId::find_all(held).remove(0);
        assert!(held.contains(&format!("replaces={id}")), "{held}");

        let args =
            json!({"format": "mermaid", "source": "graph TD; A-->B", "replaces": id.as_str()});
        let shown = rig.call_with(args, |_| flawed()).unwrap();
        let shown = shown.as_str().unwrap();
        assert!(
            shown.starts_with(&format!("figure {id} drawn, ")),
            "{shown}"
        );
        assert!(shown.contains("300x200"), "{shown}");
        assert_eq!(rig.files(), 1);
    }

    #[test]
    fn a_window_s_refusal_is_an_error_and_a_missing_window_is_not() {
        let rig = rig();
        let args = || json!({"title": "T", "format": "mermaid", "source": "graph TD; A-->B"});
        let refused = rig.call_with(args(), |_| answered(&Err("line 1: bad arrow".to_string())));
        assert_eq!(refused.unwrap_err(), "line 1: bad arrow");
        assert_eq!(rig.files(), 0);

        let alone = rig
            .call_with(args(), |_| Err(crate::browser::NO_WINDOW.to_string()))
            .unwrap();
        assert!(
            alone.as_str().unwrap().contains("size is unknown"),
            "{alone}"
        );
        assert_eq!(rig.files(), 1);
    }

    #[test]
    fn a_path_is_confined_to_the_project() {
        let rig = rig();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.json");
        std::fs::write(&secret, GRAPH).unwrap();
        std::fs::write(rig.project.path().join("ok.json"), GRAPH).unwrap();
        std::fs::write(
            rig.project.path().join("big.json"),
            "x".repeat(SOURCE_MAX + 1),
        )
        .unwrap();
        let ask = |path: &str| json!({"title": "T", "format": "graph", "path": path});

        assert!(rig.text(ask("ok.json")).contains("drawn"));
        for path in ["../x/secret.json", secret.to_str().unwrap()] {
            let error = rig.call(ask(path)).unwrap_err();
            assert!(error.contains("not inside a project root"), "{error}");
        }
        assert!(rig.call(ask("none.json")).is_err());
        assert!(rig.call(ask("big.json")).unwrap_err().contains("64 KB"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&secret, rig.project.path().join("link.json")).unwrap();
            let error = rig.call(ask("link.json")).unwrap_err();
            assert!(error.contains("not inside a project root"), "{error}");
        }
    }

    /// The path was checked, and then a link took the place of the file or of its folder.
    #[cfg(unix)]
    #[test]
    fn a_link_that_is_swapped_in_after_the_check_is_not_read() {
        use std::os::unix::fs::symlink;
        let (project, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(outside.path().join("a.txt"), "the secret").unwrap();
        let folder = project.path().join("dir");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("a.txt"), "fine").unwrap();
        let roots = [project.path().to_path_buf()];
        let checked = resolve(&roots, "dir/a.txt").unwrap();
        assert_eq!(read(&checked).unwrap(), "fine");

        std::fs::remove_file(folder.join("a.txt")).unwrap();
        symlink(outside.path().join("a.txt"), folder.join("a.txt")).unwrap();
        assert!(read(&checked).unwrap_err().contains("changed"));

        std::fs::remove_dir_all(&folder).unwrap();
        symlink(outside.path(), &folder).unwrap();
        assert!(read(&checked).unwrap_err().contains("changed"));
    }

    #[test]
    fn the_path_of_a_node_is_inside_the_project() {
        let rig = rig();
        let roots = [rig.project.path().to_path_buf()];
        std::fs::create_dir_all(rig.project.path().join("src")).unwrap();
        let check = |path: &str| {
            let mut meta = NodeMeta {
                path: Some(path.to_string()),
                ..Default::default()
            };
            check_node(&roots, "n", &mut meta).map(|said| (said, meta.path))
        };
        let absolute = rig.project.path().join("src");
        assert_eq!(check("src").unwrap(), (None, Some("src".to_string())));
        assert_eq!(
            check(absolute.to_str().unwrap()).unwrap(),
            (None, Some("src".to_string()))
        );
        let (said, path) = check("src/new/later.rs").unwrap();
        assert!(said.unwrap().contains("does not exist"));
        assert_eq!(path.as_deref(), Some("src/new/later.rs"));
        assert!(check("../elsewhere").is_err());
        assert!(check("/etc").is_err());
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(outside.path(), rig.project.path().join("out")).unwrap();
            assert!(check("out").is_err());
            assert!(check("out/missing.rs").is_err());
        }
    }

    fn serve(rig: &Rig) -> (Serving, String, String) {
        let registry = Registry::new();
        let token = registry.token(&rig.facts.key);
        registry.register(rig.facts.clone());
        let serving = start(
            registry,
            rig.host.voice(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            vec![rig.reach.clone()],
        )
        .unwrap();
        let url = format!(
            "{}/mcps/{}/{KUBIQ_FIGURE}",
            serving.base_url(),
            rig.facts.key
        );
        (serving, url, format!("Bearer {token}"))
    }

    fn post(url: &str, bearer: &str, method: &str, params: Value) -> Value {
        ureq::post(url)
            .timeout(Duration::from_secs(10))
            .set("Authorization", bearer)
            .send_json(json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
            .unwrap()
            .into_json()
            .unwrap()
    }

    /// The whole path of a preview, over real HTTP: the call, the window's answer, and MCP image
    /// content with the line beside it.
    #[test]
    fn a_preview_is_answered_as_an_image_over_http() {
        let rig = rig();
        let (_serving, url, bearer) = serve(&rig);
        let listed = post(&url, &bearer, "tools/list", json!({}));
        assert_eq!(listed["result"]["tools"][0]["name"], DRAW_FIGURE);

        let source: Value = serde_json::from_str(GRAPH).unwrap();
        let params = json!({"name": DRAW_FIGURE, "arguments":
            {"title": "T", "format": "graph", "source": source, "preview": true}});
        let answer = std::thread::scope(|scope| {
            let calling = scope.spawn(|| post(&url, &bearer, "tools/call", params));
            let Ok(FromClient::Said {
                message: Message::FigureRender { req_id, ask, .. },
                ..
            }) = rig.host.recv_timeout(Duration::from_secs(5))
            else {
                panic!("a preview asks a window");
            };
            assert!(ask.picture && ask.drawn.scene.is_some());
            rig.commands.finish(
                req_id,
                window_said(FigureRendered {
                    png_base64: Some(PNG.to_string()),
                    ..Default::default()
                }),
            );
            calling.join().unwrap()
        });
        let content = &answer["result"]["content"];
        assert_eq!(content[0]["type"], "image");
        assert_eq!(content[0]["data"], PNG);
        let text = content[1]["text"].as_str().unwrap();
        assert_eq!(FigureId::find_all(text).len(), 1, "{text}");
        assert!(text.starts_with("figure fig_"), "{text}");
    }

    #[test]
    fn the_schema_offers_the_formats_this_build_draws() {
        let spec = super::super::catalogue::server(KUBIQ_FIGURE).unwrap();
        let schema: Value = serde_json::from_str(spec.tools[0].schema).unwrap();
        let mut offered: Vec<&str> = schema["properties"]["format"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(offered.pop(), Some("help"));
        let drawn: Vec<&str> = FORMATS.iter().map(|it| it.id()).collect();
        assert_eq!(offered, drawn);
        // Unlike the documents and the sketches, it is every agent's.
        assert!(super::super::catalogue::ALWAYS_MCPS.contains(&KUBIQ_FIGURE));
    }

    #[test]
    fn the_figures_of_a_call_reach_the_store_of_its_own_agent_only() {
        let rig = rig();
        let source: Value = serde_json::from_str(GRAPH).unwrap();
        let text = rig.text(json!({"title": "T", "format": "graph", "source": source}));
        let id = FigureId::find_all(&text).remove(0);
        assert!(rig.figures.admits(&rig.facts.key, Some(&id)).is_ok());
        assert!(rig.figures.admits("another", Some(&id)).is_err());
    }
}
