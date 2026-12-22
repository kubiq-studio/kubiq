//! Agent figures, as the window holds them: the picture of a revision, the dialog and its
//! playback, Copy, *Save to project*, the questions a figure puts into the composer, and the four
//! messages of the figure family that are not a conversation's own stream.
//!
//! The card is `ui/conversation/figure.rs`. The state is `state/figures.rs`.

use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use base64::Engine as _;
use gpui::{App, AppContext as _, ClipboardItem, Context, Focusable as _, Rgba, Window};
use kubiq_draw::bounded;
use kubiq_proto::figure::{
    Drawn, FigureId, FigureRecord, FigureRenderAsk, FigureRendered, Format, PREVIEW_MAX_DIMENSION,
    SOURCE_MAX, Step,
};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::work::AgentId;

use super::hosts::HostRef;
use super::{AppState, DiagramEntry, DiagramPicture, clipboard};
use crate::state::diagrams::{self, DiagramColours};
use crate::state::explorer::is_listed_dir;
use crate::state::figures::{
    self, Ask, Dialog, Export, Home, Menu, MenuAct, Picture, STEP_REST, Shared,
};
use crate::state::nav::{Destination, View};
use crate::state::settings::Status;
use crate::state::workbench::FileDialog;
use crate::state::zoom::{ImageZoom, ZoomPicture};
use crate::state::{MenuId, a2ui, html_engine};
use crate::theme;

/// How much larger than its own size a picture is rasterised for the clipboard and for a file.
const PNG_SCALE: f32 = 2.0;
/// The longest side of that picture, in pixels. Each pixel takes four bytes.
const PNG_SIDE_MAX: f32 = 6000.0;

/// A picture on its way to SVG. The part that must read the theme is done, and the rest can run on
/// another thread.
enum Ink {
    Svg(String),
    Mermaid(String, DiagramColours),
    Html(String, DiagramColours),
}

impl Ink {
    fn svg(self) -> Result<String, String> {
        let image = match self {
            Ink::Svg(svg) => return Ok(svg),
            Ink::Mermaid(source, colours) => diagrams::render(&source, &colours)?,
            Ink::Html(source, colours) => html_engine::render(&source, &colours)?,
        };
        String::from_utf8(image.bytes).map_err(|error| error.to_string())
    }
}

impl AppState {
    // ── The picture ─────────────────────────────────────────────

    /// The picture of the revision at `at`, or where it has got to. Asked while a frame is built. A
    /// source that nothing has read or drawn yet is asked for, and another thread does the work.
    pub fn figure_picture(&self, figure: &Shared, at: usize) -> Picture {
        self.picture_of(figure, at, true)
    }

    /// [`Self::figure_picture`], but it asks for nothing: a plan reads every row of a transcript.
    pub fn figure_picture_peek(&self, figure: &Shared, at: usize) -> Picture {
        self.picture_of(figure, at, false)
    }

    /// This `match` is the one place that says which formats this build draws.
    fn picture_of(&self, figure: &Shared, at: usize, ask: bool) -> Picture {
        let drawn = &figure.revisions[at];
        match drawn.format {
            _ if drawn.scene.is_some() => self.read_figure(figure, at, ask),
            Format::Html if !html_engine::available() => Picture::Unsupported(drawn.format),
            Format::Mermaid | Format::Html => {
                let source = figure.diagram(at);
                let entry = match ask {
                    true => self.diagram_of(source),
                    false => self
                        .diagram_peek_of(source)
                        .unwrap_or(DiagramEntry::Pending),
                };
                match entry {
                    DiagramEntry::Pending => Picture::Pending,
                    DiagramEntry::Ready(picture) => Picture::Image(picture),
                    DiagramEntry::Failed(reason) => Picture::Refused(reason),
                }
            }
            Format::Svg | Format::Blocks | Format::Excalidraw | Format::Drawio => {
                self.read_figure(figure, at, ask)
            }
            other => Picture::Unsupported(other),
        }
    }

    /// A scene, or a source that the window reads itself with the limits that the host has.
    fn read_figure(&self, figure: &Shared, at: usize, ask: bool) -> Picture {
        let drawn = &figure.revisions[at];
        let mut key = figure.picture_key(at).to_string();
        let mut ink = String::new();
        if drawn.scene.is_none() && drawn.format == Format::Svg {
            ink = css(theme::text());
            key = format!("{key}-{ink}");
        }
        let mut pictures = self.figures.pictures.borrow_mut();
        if !ask {
            return pictures.peek(&key).cloned().unwrap_or(Picture::Pending);
        }
        if let Some(held) = pictures.get(&key) {
            return held.clone();
        }
        if let Some(scene) = &drawn.scene {
            let picture = Picture::Scene(Arc::new(scene.clone()));
            let bytes = picture.bytes(drawn.source.len());
            pictures.insert(key, picture.clone(), bytes);
            return picture;
        }
        pictures.insert(key.clone(), Picture::Pending, 0);
        self.figures.asks.borrow_mut().push(Ask {
            key,
            format: drawn.format,
            source: drawn.source.clone(),
            ink,
        });
        Picture::Pending
    }

    /// Read what the frame turned out to need, off the frame thread. Run from `render`, with
    /// [`Self::drain_diagram_asks`].
    pub(super) fn read_figures(&mut self, cx: &mut Context<Self>) {
        for ask in std::mem::take(self.figures.asks.get_mut()) {
            let work = cx.background_spawn(async move {
                let picture = guarded(|| read(ask.format, &ask.source, &ask.ink));
                let picture = picture.unwrap_or_else(Picture::Refused);
                let bytes = picture.bytes(ask.source.len());
                (ask.key, picture, bytes)
            });
            cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
                let (key, picture, bytes) = work.await;
                let _ = this.update(cx, |this, cx| {
                    this.figures.pictures.get_mut().insert(key, picture, bytes);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Whether a frame found a picture that nothing has read or drawn yet. A transcript row is built after
    /// `render` has started the frame's diagrams, so it asks for one more frame.
    pub fn diagrams_wanted(&self) -> bool {
        !self.diagram_asks.borrow().is_empty() || !self.figures.asks.borrow().is_empty()
    }

    // ── The dialog ──────────────────────────────────────────────

    /// The figure in the zoom dialog, while the dialog shows it.
    pub fn figure_dialog(&self) -> Option<&Dialog> {
        let dialog = self.figures.dialog.as_ref()?;
        let zoom = self.workbench.image_zoom.as_ref()?;
        (zoom.key == dialog.record.camera(dialog.revision)).then_some(dialog)
    }

    /// Open a figure in the dialog, on `revision`, with `node` selected.
    pub fn open_figure(
        &mut self,
        home: Home,
        record: impl Into<Shared>,
        revision: usize,
        node: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.figures.dialog = Some(Dialog {
            home,
            record: record.into(),
            revision,
            step: None,
            playing: None,
        });
        self.raise_figure(node, cx);
    }

    /// Show the dialog's revision. A revision with no picture leaves the dialog as it is.
    fn raise_figure(&mut self, node: Option<String>, cx: &mut Context<Self>) {
        let Some(dialog) = &self.figures.dialog else {
            return;
        };
        if dialog.drawn().is_none() {
            return;
        }
        let key = dialog.record.camera(dialog.revision);
        let title = dialog.record.title.clone();
        let target = match self.figure_picture(&dialog.record, dialog.revision) {
            Picture::Scene(scene) => ImageZoom::scene(key, title, scene),
            Picture::Image(image) => {
                ImageZoom::image(key, title, image.image, image.width, image.height)
            }
            Picture::Drawing(drawing) => ImageZoom::new(key, title, ZoomPicture::Drawing(drawing)),
            Picture::Blocks(blocks) => ImageZoom::new(key, title, ZoomPicture::Blocks(blocks)),
            Picture::Pending => {
                self.figures.raising = Some(node);
                cx.notify();
                return;
            }
            Picture::Refused(_) | Picture::Unsupported(_) => return,
        };
        crate::state::archify::ui(cx)
            .view(&target.camera_key())
            .focus = node;
        self.open_image_zoom(
            target.with_controls(std::rc::Rc::new(
                crate::ui::conversation::figure::dialog_controls,
            )),
            cx,
        );
    }

    /// Show the figure that was asked for while its picture was still being read. Run from `render`,
    /// before the tree.
    pub(super) fn raise_waiting_figure(&mut self, cx: &mut Context<Self>) {
        let Some(node) = self.figures.raising.take() else {
            return;
        };
        let Some(dialog) = &self.figures.dialog else {
            return;
        };
        let at = dialog.revision;
        let waits = dialog.record.revisions.get(at).is_some()
            && matches!(self.figure_picture(&dialog.record, at), Picture::Pending);
        match waits {
            true => self.figures.raising = Some(node),
            false => self.raise_figure(node, cx),
        }
    }

    /// The nearest revision this window can draw, `by` steps from the one in the dialog. `None`
    /// while that is not known, because a source is still being read.
    pub fn figure_neighbour(&self, by: isize) -> Option<usize> {
        let dialog = self.figure_dialog()?;
        let mut at = dialog.revision;
        loop {
            at = at.checked_add_signed(by)?;
            dialog.record.revisions.get(at)?;
            match self.figure_picture(&dialog.record, at) {
                Picture::Pending => return None,
                picture if picture.is_drawn() => return Some(at),
                _ => {}
            }
        }
    }

    /// *Previous* and *Next*.
    pub fn show_figure_revision(&mut self, revision: usize, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.figures.dialog {
            dialog.revision = revision;
            dialog.step = None;
            dialog.playing = None;
        }
        self.raise_figure(None, cx);
        cx.notify();
    }

    /// Go one step on or back by hand, which also ends the playback.
    pub fn step_figure(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.figures.dialog {
            dialog.playing = None;
            match forward {
                true => dialog.advance(),
                false => dialog.back(),
            }
        }
        cx.notify();
    }

    /// Play the steps from the one on screen, or stand still.
    pub fn play_figure(&mut self, cx: &mut Context<Self>) {
        self.figures.runs += 1;
        let run = self.figures.runs;
        let Some(dialog) = &mut self.figures.dialog else {
            return;
        };
        if dialog.playing.take().is_some() {
            cx.notify();
            return;
        }
        dialog.playing = Some(run);
        dialog.advance();
        cx.notify();
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
            loop {
                cx.background_executor().timer(STEP_REST).await;
                let goes_on = this.update(cx, |this, cx| {
                    if this.figure_dialog().and_then(|dialog| dialog.playing) != Some(run) {
                        return false;
                    }
                    if let Some(dialog) = &mut this.figures.dialog {
                        dialog.advance();
                    }
                    cx.notify();
                    true
                });
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    /// The step that the dialog lights in the scene under `camera`.
    pub fn figure_step(&self, camera: &str) -> Option<&Step> {
        let dialog = self.figure_dialog()?;
        let zoom = self.workbench.image_zoom.as_ref()?;
        (zoom.camera_key() == camera).then(|| dialog.steps().get(dialog.step?))?
    }

    // ── A node ──────────────────────────────────────────────────

    /// The figure drawn under a camera, and where it is shown: the dialog's, or a figure tab's.
    pub fn figure_under(&self, camera: &str) -> Option<(Home, &FigureRecord, usize)> {
        if let Some(dialog) = self.figure_dialog()
            && self
                .workbench
                .image_zoom
                .as_ref()
                .is_some_and(|zoom| zoom.camera_key() == camera)
        {
            return Some((dialog.home, &dialog.record, dialog.revision));
        }
        let id = camera.strip_prefix(TAB_CAMERA)?;
        let (project, record) = self.figures.shown.get(&FigureId::parse(id)?)?;
        let last = record.revisions.len().checked_sub(1)?;
        Some((Home::Project(*project), record, last))
    }

    /// A click on a node of a figure under a camera. `true` where it opened the node's path.
    pub fn figure_node_clicked(
        &mut self,
        camera: &str,
        node: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((home, record, revision)) = self.figure_under(camera) else {
            return false;
        };
        let path = record
            .revisions
            .get(revision)
            .and_then(|drawn| drawn.nodes.get(node))
            .and_then(|meta| meta.path.clone());
        match path {
            Some(path) => {
                self.open_figure_path(home, &path, cx);
                true
            }
            None => false,
        }
    }

    fn figure_project(&self, home: Home, cx: &App) -> Option<ProjectId> {
        match home {
            Home::Agent(agent) => self.project_of_agent(agent, cx),
            Home::Project(project) => Some(project),
        }
    }

    /// Open the file, or reveal the folder, that a node names. The dialog goes away for it.
    pub fn open_figure_path(&mut self, home: Home, path: &str, cx: &mut Context<Self>) {
        let Some(project) = self.figure_project(home, cx) else {
            return;
        };
        if self.figure_dialog().is_some() {
            self.close_image_zoom(cx);
        }
        let path = path.trim_end_matches('/').to_string();
        // A folder the explorer has not listed yet reads as a file there, so a name with no
        // extension goes to the explorer, which can show either.
        let folder = self
            .projects
            .get(&project)
            .is_some_and(|open| is_listed_dir(&open.explorer.root, &path))
            || std::path::Path::new(&path).extension().is_none();
        let view = match folder {
            true => View::Explorer { path },
            false => View::Ide { key: path },
        };
        self.navigate(Destination::new(project, view), cx);
    }

    // ── The composer ────────────────────────────────────────────

    /// Add `text` to an agent's unsent message, in every composer that shows it. Nothing is sent.
    pub fn add_to_composer(
        &mut self,
        agent: AgentId,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let slots: Vec<usize> = (0..self.composer_bound.len())
            .filter(|slot| self.composer_bound[*slot] == Some(agent))
            .collect();
        let held = self
            .teams_conversation(agent, cx)
            .map(|conversation| conversation.draft.trim_end().to_string())
            .unwrap_or_default();
        let draft = match held.is_empty() {
            true => text.to_string(),
            false => format!("{held}\n\n{text}"),
        };
        self.remember_conversation_draft(agent, draft.clone(), cx);
        let line = draft.matches('\n').count() as u32;
        let character = draft
            .rsplit('\n')
            .next()
            .map_or(0, |tail| tail.encode_utf16().count()) as u32;
        for (nth, slot) in slots.into_iter().enumerate() {
            let Some(input) = self.column_inputs.get(slot).cloned() else {
                continue;
            };
            input.update(cx, |state, cx| {
                state.set_value(&draft, window, cx);
                state.set_cursor_position(
                    gpui_component::input::Position { line, character },
                    window,
                    cx,
                );
            });
            if let Some(agents) = self.agents_mut(cx) {
                agents.set_draft(slot, draft.clone());
            }
            if nth == 0 {
                let handle = input.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
            }
        }
        cx.notify();
    }

    /// *Ask about this*: the figure, and the node selected in the dialog, go into the composer.
    pub fn ask_about_figure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((home, text)) = self.figure_dialog().map(|dialog| {
            let node = self.dialog_node(cx);
            (
                dialog.home,
                figures::question(&dialog.record, node.as_deref()),
            )
        }) else {
            return;
        };
        let Home::Agent(agent) = home else {
            return;
        };
        self.close_image_zoom(cx);
        self.add_to_composer(agent, &text, window, cx);
    }

    /// The node selected in the dialog.
    pub fn dialog_node(&self, cx: &App) -> Option<String> {
        let camera = self.workbench.image_zoom.as_ref()?.camera_key();
        crate::state::archify::peek(cx)?.peek_view(&camera).focus
    }

    /// *Retry* on a failed figure.
    pub fn retry_figure(&mut self, agent: AgentId, figure: FigureId) {
        self.bus.send(Message::RetryFigure {
            agent_id: agent,
            figure_id: figure,
        });
    }

    // ── Copy and Save ───────────────────────────────────────────

    /// Open the Copy or the Save menu of a revision.
    pub fn open_figure_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        self.open_menu(MenuId::Figure, cx);
        self.figures.menu = Some(menu);
    }

    /// A row of that menu.
    pub fn pick_figure_menu(
        &mut self,
        export: Export,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.figures.menu.take() else {
            return;
        };
        self.close_menu(cx);
        match menu.act {
            MenuAct::Copy => self.copy_figure(&menu.drawn, export, cx),
            MenuAct::Save => {
                let Some(project) = self.figure_project(menu.home, cx) else {
                    return;
                };
                let seed = figures::save_path(&menu.title, &menu.drawn, export);
                self.figures.saving = Some((project, menu.drawn));
                self.open_file_dialog(FileDialog::SaveFigure { export }, &seed, window, cx);
            }
        }
    }

    fn copy_figure(&mut self, drawn: &Drawn, export: Export, cx: &mut Context<Self>) {
        self.export_figure(drawn, export, cx, |this, export, result, cx| {
            let bytes = match result {
                Ok(bytes) => bytes,
                Err(reason) => {
                    this.toast(Status::Error, &format!("Copy failed: {reason}"), cx);
                    return;
                }
            };
            cx.write_to_clipboard(match export {
                Export::Png => clipboard::clipboard_image_item(bytes),
                Export::Svg | Export::Source => {
                    ClipboardItem::new_string(String::from_utf8_lossy(&bytes).into_owned())
                }
            });
            this.toast(Status::Ok, &format!("Copied as {}.", export.label()), cx);
        });
    }

    /// The path that the *Save to project* dialog was given.
    pub(super) fn save_figure_as(&mut self, path: String, export: Export, cx: &mut Context<Self>) {
        let Some((project, drawn)) = self.figures.saving.take() else {
            return;
        };
        self.export_figure(
            &drawn,
            export,
            cx,
            move |this, _, result, cx| match result {
                Ok(bytes) => {
                    this.figures.writes.push((project, path.clone()));
                    this.bus.send(Message::WriteProjectFile {
                        project_id: project,
                        rel_path: path,
                        bytes,
                        expected: None,
                        overwrite: false,
                    });
                }
                Err(reason) => {
                    this.toast(Status::Error, &format!("Save failed: {reason}"), cx);
                }
            },
        );
    }

    /// A write that *Save to project* sent was answered. Any other write is not this one's.
    pub(super) fn figure_write_settled(
        &mut self,
        project: ProjectId,
        path: &str,
        failure: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self
            .figures
            .writes
            .iter()
            .position(|(id, held)| *id == project && held == path)
        else {
            return;
        };
        self.figures.writes.remove(at);
        match failure {
            None => self.toast(Status::Ok, &format!("Saved {path}."), cx),
            Some(reason) => self.toast(
                Status::Error,
                &format!("{path} was not saved: {reason}"),
                cx,
            ),
        }
    }

    /// Make the bytes of an export off the frame thread, and hand them to `then`.
    fn export_figure(
        &mut self,
        drawn: &Drawn,
        export: Export,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Export, Result<Vec<u8>, String>, &mut Context<Self>) + 'static,
    ) {
        if export == Export::Source {
            return then(self, export, Ok(drawn.source.clone().into_bytes()), cx);
        }
        let ink = match ink(drawn) {
            Ok(ink) => ink,
            Err(reason) => return then(self, export, Err(reason), cx),
        };
        let ground = theme::pane_bg();
        let work = cx.background_spawn(async move {
            guarded(|| {
                let svg = ink.svg()?;
                match export {
                    Export::Png => {
                        let (width, height) = diagrams::view_box(&svg)
                            .ok_or_else(|| "the picture has no usable size".to_string())?;
                        let scale = (PNG_SIDE_MAX / width.max(height)).min(PNG_SCALE);
                        raster(&svg, scale, ground)
                    }
                    _ => Ok(svg.into_bytes()),
                }
            })
        });
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
            let bytes = work.await;
            let _ = this.update(cx, |this, cx| then(this, export, bytes, cx));
        })
        .detach();
    }

    // ── The wire ────────────────────────────────────────────────

    /// The figure family. Answers with the message when it belongs to another family.
    pub(super) fn receive_figure(
        &mut self,
        host: HostRef,
        message: Message,
        cx: &mut Context<Self>,
    ) -> Option<Message> {
        match message {
            Message::FigureChanged { agent_id, figure } => {
                let held = self
                    .projects
                    .values_mut()
                    .find_map(|open| open.conversations.get_mut(&agent_id))
                    .is_some_and(|held| held.update_figure((*figure).clone()));
                if held {
                    self.refresh_figure_dialog(Home::Agent(agent_id), &figure);
                    cx.notify();
                }
            }
            Message::FigureShow { project_id, figure } => {
                self.show_figure(project_id, *figure, cx);
            }
            Message::FigureRender {
                project_id,
                req_id,
                ask,
            } => {
                let work = self.render_figure(*ask, cx);
                cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
                    let result = work.await.map(Box::new);
                    // A window that closed has no connection left to answer on.
                    let _ = this.update(cx, |this, _| {
                        this.bus.send_to(
                            host,
                            Message::FigureRendered {
                                project_id,
                                req_id,
                                result,
                            },
                        );
                    });
                })
                .detach();
            }
            other => return Some(other),
        }
        None
    }

    /// A figure changed while the dialog shows it: the dialog takes the new record, and stays on
    /// the revision the reader looks at. A fork of an agent has figures with the same ids, so the
    /// figure is the dialog's only where `home` is too.
    pub(super) fn refresh_figure_dialog(&mut self, home: Home, record: &FigureRecord) {
        if let Some(dialog) = &mut self.figures.dialog
            && dialog.home == home
            && dialog.record.id == record.id
        {
            dialog.refresh(record);
        }
    }

    /// A figure of an agent in a terminal pane: its tab opens, or takes the new picture.
    fn show_figure(&mut self, project: ProjectId, figure: FigureRecord, cx: &mut Context<Self>) {
        if !self.projects.contains_key(&project) {
            return;
        }
        let id = figure.id.clone();
        if let Some((_, held)) = self.figures.shown.get(&id)
            && figure.is_older(held)
        {
            return;
        }
        self.refresh_figure_dialog(Home::Project(project), &figure);
        self.figures
            .shown
            .insert(id.clone(), (project, figure.into()));
        self.figures.waiting.retain(|(_, held)| *held != id);
        self.figures.waiting.push((project, id));
        self.settle_figures(cx);
        cx.notify();
    }

    /// Open the tabs that wait for the project on screen.
    pub(super) fn settle_figures(&mut self, cx: &mut Context<Self>) {
        if self.figures.waiting.is_empty() {
            return;
        }
        let Some(project) = self.project(cx) else {
            return;
        };
        let (here, later) = std::mem::take(&mut self.figures.waiting)
            .into_iter()
            .partition(|(held, _)| *held == project);
        self.figures.waiting = later;
        let here: Vec<(ProjectId, FigureId)> = here;
        for (_, id) in here {
            self.open_ext_panel(tab_key(&id), cx);
        }
    }

    /// Draw a figure off the frame thread and say what came out.
    fn render_figure(
        &self,
        ask: FigureRenderAsk,
        cx: &mut Context<Self>,
    ) -> gpui::Task<Result<FigureRendered, String>> {
        let ink = ink(&ask.drawn);
        let mermaid = ask.drawn.format == Format::Mermaid;
        let ground = theme::pane_bg();
        cx.background_spawn(async move {
            guarded(|| {
                let svg = ink?.svg()?;
                let (width, height) = diagrams::view_box(&svg)
                    .ok_or_else(|| "the picture has no usable size".to_string())?;
                let findings = match mermaid {
                    true => diagrams::findings(&svg),
                    false => Vec::new(),
                };
                let png_base64 = match ask.picture {
                    true => {
                        let scale =
                            (PREVIEW_MAX_DIMENSION as f32 / width.max(height)).min(PNG_SCALE);
                        let png = raster(&svg, scale, ground)?;
                        Some(base64::engine::general_purpose::STANDARD.encode(png))
                    }
                    false => None,
                };
                Ok(FigureRendered {
                    width: f64::from(width),
                    height: f64::from(height),
                    findings,
                    png_base64,
                })
            })
        })
    }
}

/// The camera of a figure's tab, before the figure's id.
pub const TAB_CAMERA: &str = "figure-tab-";

/// The extension panel that shows a figure.
pub fn tab_key(id: &FigureId) -> String {
    format!("{}/{id}", crate::ext::ids::FIGURE_PANEL.0)
}

/// What a revision is drawn from, read on the frame thread because the colours are the theme's.
fn ink(drawn: &Drawn) -> Result<Ink, String> {
    if let Some(scene) = &drawn.scene {
        return Ok(Ink::Svg(crate::ui::archify::viewer::scene_svg(scene)));
    }
    match drawn.format {
        Format::Mermaid => Ok(Ink::Mermaid(
            drawn.source.clone(),
            DiagramColours::current(),
        )),
        Format::Svg => {
            clean_svg(&drawn.source, &css(theme::text())).map(|(svg, _, _)| Ink::Svg(svg))
        }
        Format::Excalidraw | Format::Drawio => {
            let faint = css(theme::text_faint());
            drawing(drawn.format, &drawn.source)
                .map(|it| Ink::Svg(kubiq_draw::svg::drawing_svg(&it, &faint)))
        }
        Format::Blocks => Err("blocks have no picture outside the window".into()),
        Format::Html => Ok(Ink::Html(drawn.source.clone(), DiagramColours::current())),
        other => Err(format!("This build cannot draw {}", other.id())),
    }
}

/// What the window draws of a source in a format that it reads itself.
fn read(format: Format, source: &str, ink: &str) -> Result<Picture, String> {
    match format {
        Format::Svg => {
            let (svg, width, height) = clean_svg(source, ink)?;
            Ok(Picture::Image(DiagramPicture {
                width,
                height,
                image: Arc::new(gpui::Image::from_bytes(
                    gpui::ImageFormat::Svg,
                    svg.into_bytes(),
                )),
            }))
        }
        Format::Blocks => surface(source).map(|it| Picture::Blocks(Arc::new(it))),
        _ => drawing(format, source).map(|it| Picture::Drawing(Arc::new(it))),
    }
}

/// The drawing of an Excalidraw or a draw.io source, within the limits of a figure.
fn drawing(format: Format, source: &str) -> Result<kubiq_draw::Drawing, String> {
    source_fits(source)?;
    match format {
        Format::Excalidraw => bounded::excalidraw(source),
        _ => bounded::drawio(source),
    }
    .map(|read| read.drawing)
}

/// The surface of a `blocks` source. The check refuses everything that acts or loads.
fn surface(source: &str) -> Result<a2ui::Parsed, String> {
    source_fits(source)?;
    let blocks = kubiq_figure::blocks::check_text(source)?;
    a2ui::parse(&blocks.envelope.to_string())
}

/// The host has the same limit, but a figure can come from another host.
fn source_fits(source: &str) -> Result<(), String> {
    match source.len() > SOURCE_MAX {
        true => Err(format!("the source is larger than {SOURCE_MAX} bytes")),
        false => Ok(()),
    }
}

/// An agent's SVG after the strict reader, with its size. Text that names no font gets the
/// interface's own: the rasteriser's default is a serif.
fn clean_svg(source: &str, ink: &str) -> Result<(String, f32, f32), String> {
    let clean = a2ui::svg::sanitize(source)?;
    let (width, height) = (clean.width, clean.height);
    let mut svg = String::from_utf8(clean.bytes(ink)).map_err(|error| error.to_string())?;
    if !svg.contains("font-family") {
        svg = svg.replacen(
            "<svg",
            "<svg font-family=\"Inter, Helvetica Neue, Segoe UI, Arial, DejaVu Sans, sans-serif\"",
            1,
        );
    }
    Ok((svg, width, height))
}

/// Run a renderer over a source an agent wrote. A panic in it is an answer, not a lost one.
fn guarded<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(AssertUnwindSafe(work))
        .unwrap_or_else(|_| Err("the renderer stopped on this source".to_string()))
}

/// `svg` as a PNG on an opaque ground. The text of a picture has the theme's colour, and without
/// the ground it cannot be read on a page of the other brightness.
fn raster(svg: &str, scale: f32, ground: Rgba) -> Result<Vec<u8>, String> {
    let png = kubiq_archify::svg::svg_to_png(svg, scale).map_err(|error| error.to_string())?;
    let mut picture = image::load_from_memory(&png)
        .map_err(|error| error.to_string())?
        .into_rgba8();
    let under = [ground.r, ground.g, ground.b].map(|part| part * 255.0);
    for pixel in picture.pixels_mut() {
        let alpha = f32::from(pixel[3]) / 255.0;
        for (part, under) in pixel.0.iter_mut().zip(under) {
            *part = (f32::from(*part) * alpha + under * (1.0 - alpha)).round() as u8;
        }
        pixel[3] = u8::MAX;
    }
    let mut out = Vec::new();
    picture
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    Ok(out)
}

/// A token as an SVG writes a colour, without its alpha.
fn css(colour: Rgba) -> String {
    crate::ui::archify::theme::css(Rgba { a: 1.0, ..colour })
}
