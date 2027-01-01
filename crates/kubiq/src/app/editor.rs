use super::*;
use crate::state::run_picker;
use crate::state::{ViewerMenu, ViewerMenuRow};
use crate::ui::mdview::MdViewConfig;
use crate::ui::mdview::events::MdViewEvent;
use crate::ui::mdview::view::MdView;

impl AppState {
    /// One open tab of the project on screen, by its key. What a file panel draws and what its tab
    /// reports are both this.
    pub fn file(&self, key: &str, cx: &App) -> Option<&OpenFile> {
        self.editor(cx)?.open.iter().find(|file| file.key() == key)
    }

    /// Put one file's viewer into one of its layouts.
    ///
    /// **This is a per-document override and it is never written down** (T-202): it lives on the
    /// `OpenFile` and dies with the tab. What persists is the *default* a document opens in, which
    /// is the `markdown_open` setting and is changed in settings, not here.
    ///
    /// The panel repeats the fact rather than owning it — `settle_visibility` pushes it every
    /// frame — but it is pushed here too, so the click redraws in the new layout on this frame
    /// rather than the next.
    pub fn set_view_layout(&mut self, key: &str, layout: ViewLayout, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        // A knowledge-base document is the same `OpenFile` under a key of its own, held in the
        // other half of the project — so the lookup falls through to it and the panel it pushes
        // the settled layout onto is its own kind.
        let (file, kind) = match open.editor.find_key_mut(key) {
            Some(file) => (file, PanelKind::item(key)),
            None => match open.kb.doc_mut(key) {
                Some(doc) => (doc, PanelKind::item(key)),
                None => return,
            },
        };
        file.set_layout(layout);
        // What the file *took*, not what was asked: a viewer refuses a layout it does not offer,
        // and a panel told the asked-for one would write it into the arrangement anyway.
        let settled = file.layout;
        // The markdown view scroll-links itself to the buffer while the two are side by side.
        if let Some(md) = file.md.clone() {
            md.update(cx, |md, _| md.set_linked(settled == ViewLayout::Split));
        }

        let panel = self.panels.get(&kind).cloned();
        if let Some(panel) = panel {
            panel.update(cx, |panel, _| panel.set_layout(settled));
        }
        // No `remember_view` here: since T-202 nothing about this is in the saved arrangement, so
        // there is nothing for a toggle to write down.
        cx.notify();
    }

    /// The annotated document open for this tab, if the one document the window holds is this
    /// file's and is the tab's rather than the dialog's.
    ///
    /// The handle is rebuilt from the open document's own project id rather than from the window's
    /// current one, so a tab left over from a project switch cannot match by path alone.
    pub fn annotation_document(
        &self,
        file: &OpenFile,
    ) -> Option<&crate::state::document::DocumentEditor> {
        let doc = self.workbench.plan.as_ref()?;
        if !file.annotatable() {
            return None;
        }
        (doc.doc == file.document(doc.project_id())).then_some(doc)
    }

    /// Whether a markdown tab's file is annotated — what the header's annotation badge and the
    /// source-mode warning both read.
    ///
    /// **Three answers, most exact first.** A document actually open in the annotation surface
    /// answers from its own loaded threads. One that is not — which a tab showing raw source
    /// always is, since that is exactly what closes it (`close_file_document`, T-124) — answers
    /// from `AppState::annotation_hints` instead: the real count the host last stated for this
    /// path, in *this* window, kept after the surface closed rather than only while it was open.
    /// **Sidecar presence is not this answer, and cannot be** (T-183): the sidecar's block index
    /// has to be written whether or not anything is annotated — a second call re-matching a
    /// `BlockId` against nothing on disk would re-mint every id and refuse the very first
    /// annotation ever made — so a file's sidecar existing has never told the truth about whether
    /// it carries a thread. A path this window has not asked the host about at all — no tab has
    /// opened it in the annotation surface this session — falls through to the explorer's own
    /// presence check, which is a hint nobody can confirm and is better a guess than nothing: it
    /// costs no round trip and is the one case an over-read cannot yet have been recorded to
    /// correct.
    ///
    /// A folder nobody has listed yet answers `false`: the badge is a hint, and a hint nobody can
    /// confirm is better absent than guessed.
    pub fn has_annotations(&self, file: &OpenFile, cx: &App) -> bool {
        if !file.annotatable() {
            return false;
        }
        if let Some(doc) = self.annotation_document(file)
            && matches!(
                doc.annotations,
                crate::state::document::AnnotationsBody::Loaded { .. }
            )
        {
            return !doc.annotations.annotations().is_empty();
        }
        if let Some(known) = self
            .open_project(cx)
            .and_then(|open| open.annotation_hints.get(&file.path))
        {
            return *known;
        }
        self.explorer(cx)
            .map(|explorer| explorer.presence(&file.annotation_sidecar()))
            .is_some_and(|presence| presence == crate::state::explorer::Presence::Live)
    }

    /// Which layout a markdown file opens in: the `markdown_open` setting, **unless the file is
    /// already annotated**, in which case it opens in `Preview` (T-124).
    ///
    /// A source buffer is where an edit can orphan a thread, so a document carrying threads is not
    /// the one to drop somebody into the raw text of by default. Read from the explorer's tree —
    /// see [`Self::has_annotations`] — so it costs nothing and needs no round trip; a file whose
    /// folder has not been listed simply takes the setting, which is the honest answer when
    /// nothing is known.
    pub fn markdown_open(&self, path: &str, cx: &App) -> ViewLayout {
        let setting = self.workbench.settings.ui.markdown_open.layout();
        if setting == ViewLayout::Preview
            || crate::state::editor::ViewerKind::of(path) != ViewerKind::Markdown
        {
            return setting;
        }
        let annotated = self
            .explorer(cx)
            .map(|explorer| explorer.presence(&format!("{path}.annotation.json")))
            .is_some_and(|presence| presence == crate::state::explorer::Presence::Live);
        if annotated {
            ViewLayout::Preview
        } else {
            setting
        }
    }

    /// Draw one open tab with a different viewer than its extension asked for.
    ///
    /// The new kind may offer none of the layouts the old one did, so the layout is re-settled
    /// here rather than left to fail silently: a layout the new kind does not offer is replaced by
    /// the first one it does, and a kind with no toggle at all keeps whatever is there, which is
    /// what `has_preview` already makes harmless. The settled value goes to the panel by the same
    /// path [`Self::set_view_layout`] uses, and for the same reason.
    ///
    /// The forced kind also settles `language` — [`ViewerKind::forced_language`] — and pushes it
    /// onto the buffer's own highlighter. `language` alone would leave the source unhighlighted:
    /// the buffer's `EditorState` is built once, at `attach_file`, with the language baked in as a
    /// tree-sitter grammar, so a fact changed only on `OpenFile` is a fact the already-open buffer
    /// never sees. `set_highlighter` is `gpui-component`'s own hook for exactly this — a language
    /// picked after the buffer exists.
    ///
    /// **Nothing here is written down** — not into `ViewPrefs`, not into the dock's payload. A
    /// viewer the user forced on for one sitting is a way of looking at the file now, not a fact
    /// about the file, so a tab closed and reopened starts from `ViewerKind::of` again. For the
    /// same reason `OpenFile::retarget` re-derives the viewer on a rename or a save-as: the tab
    /// is then pointed at a different path, and the new path's own extension is the better answer.
    pub fn set_viewer_kind(&mut self, key: &str, viewer: ViewerKind, cx: &mut Context<Self>) {
        let config = self.md_view_config();
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let Some(file) = open.editor.find_key_mut(key) else {
            return;
        };
        // A tab coming off a viewer with nothing to toggle — the editor — holds a layout nobody
        // chose, so it takes the new viewer's own rather than keeping that one.
        let chosen = file.viewer.has_preview();
        file.viewer = viewer;
        file.viewer_override = true;
        if let Some(language) = viewer.forced_language() {
            file.language = language;
        }
        // A built-in viewer settles on its first layout; a contributed one on the one its spec
        // opens in (`D204`).
        if (!chosen || !viewer.offers(file.layout))
            && let Some(preferred) = viewer.preferred_layout()
        {
            file.layout = preferred;
        }
        let settled = file.layout;
        let language = file.language;
        let buffer = file.buffer().cloned();
        attach_md_view(file, config, cx);

        if let Some(buffer) = buffer {
            buffer.update(cx, |state, cx| {
                state.set_highlighter(ui::editor::highlighter_language(language), cx);
            });
        }

        let panel = self.panels.get(&PanelKind::item(key.to_string())).cloned();
        if let Some(panel) = panel {
            panel.update(cx, |panel, _| panel.set_layout(settled));
        }
        cx.notify();
    }

    /// Open the status bar's viewer picker, with its filter empty.
    ///
    /// Every searchable picker shares one buffer, so it is cleared on the way in — otherwise this
    /// menu opens holding whatever was typed into the last one.
    pub fn open_viewer_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picker_search = self.picker_search.clone();
        picker_search.update(cx, |state, cx| {
            state.set_value("", window, cx);
            state.focus(window, cx);
        });
        self.open_menu(MenuId::ViewerKind, cx);
    }

    /// Open a project file in the IDE drawn by `viewer` rather than the one its path names — the
    /// explorer's "Open with". The tab opens (or comes forward) the way any open does, and the
    /// viewer is then forced on it exactly as the `⋯` menu's "Open with" forces it: for this tab,
    /// for this sitting (`D204`).
    pub fn open_file_with(&mut self, path: String, viewer: ViewerKind, cx: &mut Context<Self>) {
        let key = tab_key(&path, Subject::File);
        self.select_file(path, cx);
        self.set_viewer_kind(&key, viewer, cx);
    }

    /// Create or replace the host file at `path`, a place the user picked in the native save
    /// dialog. Answered with `HostFileExported` or `HostFileError`.
    pub fn save_host_file_as(&mut self, path: String, bytes: Vec<u8>) {
        self.bus.send(Message::SaveHostFileAs { path, bytes });
    }

    /// Re-read one open file from disk when nothing in its tab is unsaved, answering whether a
    /// read went out (`D204`).
    ///
    /// The watcher already re-reads a clean *background* tab and leaves the one on screen alone;
    /// this is the call that asks for the one on screen too — what a contribution that knows its
    /// file was just written (by its own host, by an agent it drove) uses to show the new text. A
    /// dirty tab is never touched: what has been typed into it is not on disk anywhere. Nor is a
    /// tab still loading, an untitled buffer, a guest file or a diff.
    pub fn reload_file_if_clean(&mut self, path: &str, cx: &mut Context<Self>) -> bool {
        let key = tab_key(path, Subject::File);
        let Some(project) = self.project(cx) else {
            return false;
        };
        let clean = self.file(&key, cx).is_some_and(|file| {
            !self.file_unsaved(project, file, cx)
                && !file.is_loading()
                && !file.untitled
                && !file.guest
        });
        if clean {
            self.reload_editor_tab(&key, cx);
        }
        clean
    }

    /// The rows the editor top row's `⋯` offers for one tab, on the stage it is on — the one list
    /// the draw and the pick both read (`D204`).
    ///
    /// The first stage is "Open with ▸" when there is a choice (an editor tab with more than one
    /// viewer for its path), then the viewer's own rows. The second stage is the choice.
    pub fn viewer_menu_rows(&self, key: &str, open_with: bool, cx: &App) -> Vec<ViewerMenuRow> {
        let Some(file) = self.file(key, cx).or_else(|| self.kb_doc(key, cx)) else {
            return Vec::new();
        };
        let mut kinds = match (file.kb_source, file.subject) {
            // "Open with" is an IDE tab's: a knowledge-base document has no `set_viewer_kind`.
            (None, Subject::File) => {
                // Read only while the menu is down, never in the header's own draw.
                let head = file
                    .buffer()
                    .map(|buffer| crate::ext::viewer::head(&buffer.read(cx).value()).to_string());
                ViewerKind::open_with(&file.path, head.as_deref())
            }
            _ => Vec::new(),
        };
        // A viewer picked from the status bar is still the one drawing the tab, offered or not.
        if !kinds.is_empty() && !kinds.contains(&file.viewer) {
            kinds.push(file.viewer);
        }
        if open_with {
            return kinds
                .into_iter()
                .map(|kind| ViewerMenuRow::Viewer {
                    kind,
                    current: kind == file.viewer,
                })
                .collect();
        }
        let mut rows = Vec::new();
        if kinds.len() > 1 {
            rows.push(ViewerMenuRow::OpenWith);
        }
        let actions = crate::ext::viewer::actions(self, file, cx);
        if !rows.is_empty() && !actions.is_empty() {
            rows.push(ViewerMenuRow::Separator);
        }
        rows.extend(
            actions
                .into_iter()
                .enumerate()
                .map(|(index, action)| ViewerMenuRow::Action {
                    index,
                    label: action.label,
                    enabled: action.enabled,
                }),
        );
        rows
    }

    /// Put the editor top row's `⋯` down on one tab, where it was clicked.
    pub fn open_viewer_more(&mut self, key: &str, at: (f32, f32), cx: &mut Context<Self>) {
        self.workbench.viewer_menu = Some(ViewerMenu {
            key: key.to_string(),
            at,
            open_with: false,
        });
        self.open_menu(MenuId::ViewerMore, cx);
    }

    pub fn dismiss_viewer_more(&mut self, cx: &mut Context<Self>) {
        self.workbench.viewer_menu = None;
        if self.workbench.open_menu == Some(MenuId::ViewerMore) {
            self.workbench.open_menu = None;
        }
        cx.notify();
    }

    /// One row of the `⋯`, by position in [`Self::viewer_menu_rows`].
    pub fn pick_viewer_more(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.workbench.viewer_menu.clone() else {
            return;
        };
        let Some(row) = self
            .viewer_menu_rows(&menu.key, menu.open_with, cx)
            .get(index)
            .cloned()
        else {
            return;
        };
        match row {
            ViewerMenuRow::OpenWith => {
                if let Some(menu) = self.workbench.viewer_menu.as_mut() {
                    menu.open_with = true;
                }
                cx.notify();
            }
            ViewerMenuRow::Viewer { kind, .. } => {
                self.dismiss_viewer_more(cx);
                self.set_viewer_kind(&menu.key, kind, cx);
            }
            ViewerMenuRow::Separator => {}
            ViewerMenuRow::Action { index, enabled, .. } => {
                if !enabled {
                    return;
                }
                // Asked again rather than kept from the draw: an action's `run` is an `fn` the
                // spec hands back each time, and the menu is a question about this moment.
                let run = self
                    .file(&menu.key, cx)
                    .or_else(|| self.kb_doc(&menu.key, cx))
                    .and_then(|file| {
                        crate::ext::viewer::actions(self, file, cx)
                            .into_iter()
                            .nth(index)
                            .map(|action| action.run)
                    });
                self.dismiss_viewer_more(cx);
                if let Some(run) = run {
                    run(self, &menu.key, window, cx);
                }
            }
        }
    }

    /// Set the Markdown preview's text-column width preset. Global to the window, not per file
    /// type (proposal §4.1's per-file-type memory is a later card) — and persisted through
    /// `UiSettings.md_width` (T-118), the gap this card closed.
    pub fn set_md_width(&mut self, width: crate::theme::MdWidth, cx: &mut Context<Self>) {
        self.workbench.settings.ui.md_width = width;
        self.remember_settings();
        self.push_md_config(cx);
        cx.notify();
    }

    /// Set the Markdown preview's density mode. Same scope and persistence note as
    /// [`AppState::set_md_width`].
    pub fn set_md_density(&mut self, density: crate::theme::MdDensity, cx: &mut Context<Self>) {
        self.workbench.settings.ui.md_density = density;
        self.remember_settings();
        self.push_md_config(cx);
        cx.notify();
    }

    /// Raise the zoom modal on one picture (T-185) — a corner button on a scaled-down image or
    /// diagram, wherever a markdown preview draws one.
    pub fn open_image_zoom(
        &mut self,
        target: crate::state::zoom::ImageZoom,
        cx: &mut Context<Self>,
    ) {
        self.drop_sharp_zoom(cx);
        self.figures.raising = None;
        self.workbench.image_zoom = Some(target);
        cx.notify();
    }

    /// Put the zoom modal away. The camera it was showing is left in the viewport cache under its
    /// own key exactly as any other panel's is — reopening the same picture resumes where the
    /// reader left it, on the same terms a diagram panel does.
    pub fn close_image_zoom(&mut self, cx: &mut Context<Self>) {
        self.drop_sharp_zoom(cx);
        self.figures.raising = None;
        self.workbench.image_zoom = None;
        cx.notify();
    }

    /// The open modal shows the picture of the theme on screen: a diagram and an agent's SVG hold
    /// colours of the theme, so a theme change makes another picture of them. The camera stays.
    ///
    /// Run from `render`, before the tree. The old picture stays until the new one is drawn.
    pub(super) fn refresh_image_zoom(&mut self, cx: &mut Context<Self>) {
        use crate::app::DiagramEntry;
        use crate::state::figures::Picture;

        let Some(zoom) = &self.workbench.image_zoom else {
            return;
        };
        let Some(shown) = zoom.as_image().map(|image| image.id()) else {
            return;
        };
        let picture = match (&zoom.mermaid, self.figure_dialog()) {
            (Some(source), _) => match self.diagram(source) {
                DiagramEntry::Ready(picture) => picture,
                _ => return,
            },
            (None, Some(dialog)) => match self.figure_picture(&dialog.record, dialog.revision) {
                Picture::Image(picture) => picture,
                _ => return,
            },
            (None, None) => return,
        };
        if picture.image.id() == shown {
            return;
        }
        self.drop_sharp_zoom(cx);
        if let Some(zoom) = &mut self.workbench.image_zoom {
            zoom.picture = crate::state::ZoomPicture::Image {
                image: picture.image,
                width: picture.width,
                height: picture.height,
            };
        }
    }

    /// Give back the texture of the sharp copy the modal drew. GPUI keeps one until it is told.
    fn drop_sharp_zoom(&mut self, cx: &mut Context<Self>) {
        let drawn = self.workbench.image_zoom.as_mut().and_then(|zoom| {
            zoom.sharp.wanted = 0;
            zoom.sharp.drawn.take()
        });
        if let Some(drawn) = drawn {
            // The window drawing now is on GPUI's update stack, so the drop waits for it.
            cx.defer(move |cx| cx.drop_image(drawn, None));
        }
    }

    /// Draw the SVG in the zoom modal again when its scale on screen has changed and then stood
    /// still ([`crate::state::zoom`]).
    ///
    /// Run from `render`, which is where a wheel, a pinch, a resize and a move to a screen of
    /// another density all arrive. Each new size starts a timer, and only the timer of the newest
    /// size goes on to rasterise, on the background executor. The copy on screen stays until the
    /// next one lands.
    pub(super) fn settle_image_zoom(&mut self, window: &gpui::Window, cx: &mut Context<Self>) {
        let Some(zoom) = &self.workbench.image_zoom else {
            return;
        };
        let camera_key = zoom.camera_key();
        let viewport = self.viewport(&camera_key);
        if !viewport.measured() {
            return;
        }
        let (width, height) = zoom.size();
        let content = Content::from_size(width, height);
        let camera = viewport.camera(content, viewport.panel_w, viewport.panel_h);
        let Some(side) = zoom.sharp_side(camera.scale * window.scale_factor()) else {
            return;
        };
        if zoom.sharp.wanted == side {
            return;
        }
        let Some(image) = zoom.as_image().cloned() else {
            return;
        };
        let scale = side as f32 / width.max(height);
        let size = gpui::size(
            gpui::DevicePixels(((width * scale).round() as i32).max(1)),
            gpui::DevicePixels(((height * scale).round() as i32).max(1)),
        );
        if let Some(zoom) = &mut self.workbench.image_zoom {
            zoom.sharp.wanted = side;
        }

        let renderer = cx.svg_renderer();
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
            cx.background_executor()
                .timer(crate::state::zoom::SETTLE)
                .await;
            // The modal can show another image now, under the same key and at the same size.
            let asked = image.id();
            let current = |this: &Self| {
                this.workbench.image_zoom.as_ref().is_some_and(|zoom| {
                    zoom.sharp.wanted == side
                        && zoom.camera_key() == camera_key
                        && zoom.as_image().is_some_and(|image| image.id() == asked)
                })
            };
            if !this.read_with(cx, |this, _| current(this)).unwrap_or(false) {
                return;
            }
            let drawing = cx.background_executor().spawn(async move {
                let parsed = renderer.parse_svg(&image.bytes)?;
                renderer.render_parsed(&parsed, gpui::SvgSize::ExactSize(size))
            });
            // An SVG that does not parse has no sharp copy, and GPUI's own first one says so.
            let Ok(drawn) = drawing.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if !current(this) {
                    return;
                }
                let Some(zoom) = &mut this.workbench.image_zoom else {
                    return;
                };
                if let Some(old) = zoom.sharp.drawn.replace(drawn) {
                    cx.defer(move |cx| cx.drop_image(old, None));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The zoom modal's own Copy button: the picture to the platform clipboard, an SVG diagram or
    /// a scene rasterised to PNG first (`clipboard::copy_image`).
    pub fn copy_zoomed_image(&mut self, cx: &mut Context<Self>) {
        use crate::state::ZoomPicture;

        match self.workbench.image_zoom.as_ref().map(|z| &z.picture) {
            Some(ZoomPicture::Image { image, .. }) => super::clipboard::copy_image(image, cx),
            Some(ZoomPicture::Scene(scene)) => {
                let svg = crate::ui::archify::viewer::scene_svg(scene);
                let image = gpui::Image::from_bytes(gpui::ImageFormat::Svg, svg.into_bytes());
                super::clipboard::copy_image(&image, cx);
            }
            // A figure has a Copy of its own, with the formats.
            Some(ZoomPicture::Drawing(_) | ZoomPicture::Blocks(_)) | None => {}
        }
    }

    /// The document a reading-options popover is about, by its key: an editor tab, or a
    /// knowledge-base document — both draw the same header and the same popover, and a lookup
    /// over the tabs alone left the popover inert in the KB.
    pub fn reading_file(&self, key: &str, cx: &App) -> Option<&OpenFile> {
        self.file(key, cx)
            .or_else(|| self.kb(cx)?.docs.iter().find(|doc| doc.key() == key))
    }

    fn reading_file_mut(&mut self, key: &str, cx: &App) -> Option<&mut OpenFile> {
        let open = self.projects.get_mut(&self.project(cx)?)?;
        if open.editor.find_key_mut(key).is_some() {
            return open.editor.find_key_mut(key);
        }
        open.kb.docs.iter_mut().find(|doc| doc.key() == key)
    }

    /// The reading-options popover's character-size slider (T-188), one tab's own in-memory
    /// setting — see [`crate::state::editor::MdReading`].
    pub fn set_md_char_scale(&mut self, key: &str, scale: f32, cx: &mut Context<Self>) {
        let Some(file) = self.reading_file_mut(key, cx) else {
            return;
        };
        file.md_reading.char_scale = scale.clamp(
            crate::state::editor::MD_CHAR_SCALE_MIN,
            crate::state::editor::MD_CHAR_SCALE_MAX,
        );
        self.push_md_config(cx);
        cx.notify();
    }

    /// The row-spacing slider: a multiplier on the line height, same per-tab terms.
    pub fn set_md_line_spacing(&mut self, key: &str, value: f32, cx: &mut Context<Self>) {
        let Some(file) = self.reading_file_mut(key, cx) else {
            return;
        };
        file.md_reading.line_spacing = value.clamp(
            crate::state::editor::MD_LINE_SPACING_MIN,
            crate::state::editor::MD_LINE_SPACING_MAX,
        );
        self.push_md_config(cx);
        cx.notify();
    }

    /// The paragraph-spacing slider: a multiplier on the gaps between blocks.
    pub fn set_md_paragraph_spacing(&mut self, key: &str, value: f32, cx: &mut Context<Self>) {
        let Some(file) = self.reading_file_mut(key, cx) else {
            return;
        };
        file.md_reading.paragraph_spacing = value.clamp(
            crate::state::editor::MD_PARA_SPACING_MIN,
            crate::state::editor::MD_PARA_SPACING_MAX,
        );
        self.push_md_config(cx);
        cx.notify();
    }

    /// The reading-options popover's text-colour picker (T-188), on the same per-tab terms as
    /// [`Self::set_md_char_scale`].
    pub fn set_md_text_shade(
        &mut self,
        key: &str,
        shade: crate::state::editor::TextShade,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.reading_file_mut(key, cx) else {
            return;
        };
        file.md_reading.text_shade = shade;
        self.push_md_config(cx);
        cx.notify();
    }

    /// The reading-options popover's "make default, system-wide" button (T-188): this tab's own
    /// character size and text-colour shade, written into `UiSettings` as what a newly opened
    /// document starts from — through the same `SetSettings { layer: Ui }` every other UI
    /// preference already persists by, since that layer is exactly the interface-owned, opaque-to
    /// the-host blob this is. `MdReading` itself stays in memory, per tab; only these two numbers
    /// cross to the host.
    ///
    /// **Per-project is not this method.** A per-project default needs a settings record scoped
    /// to a project, and no message in `kubiq-proto` carries one today — seeing this through would
    /// mean inventing one, which this card stops short of. See the doc comment on
    /// `ui::viewer::md_options` for what such a message would have to carry.
    pub fn make_md_reading_default(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(reading) = self.reading_file(key, cx).map(|file| file.md_reading) else {
            return;
        };
        self.workbench.settings.ui.md_char_scale_default = reading.char_scale;
        self.workbench.settings.ui.md_text_shade_default = reading.text_shade;
        self.workbench.settings.ui.md_line_spacing_default = reading.line_spacing;
        self.workbench.settings.ui.md_paragraph_spacing_default = reading.paragraph_spacing;
        self.remember_settings();
        cx.notify();
    }

    /// The config a markdown view draws with: the window's width, density and minimap settings.
    /// The per-tab reading options are the tab's own, laid over this by [`attach_md_view`] and
    /// [`Self::push_md_config`].
    pub(crate) fn md_view_config(&self) -> MdViewConfig {
        let ui = &self.workbench.settings.ui;
        MdViewConfig {
            md_width: ui.md_width,
            md_density: ui.md_density,
            reading: crate::state::editor::MdReading::default(),
            minimap: ui.md_minimap,
            minimap_side: ui.md_minimap_side,
        }
    }

    /// Push the current markdown config into every open markdown view, in every project — a
    /// setting changed, and each view re-measures only if what it draws with did.
    pub(crate) fn push_md_config(&mut self, cx: &mut Context<Self>) {
        let config = self.md_view_config();
        let files = self
            .projects
            .values()
            .flat_map(|open| open.editor.open.iter().chain(open.kb.docs.iter()));
        let views: Vec<_> = files
            .filter_map(|file| {
                let reading = file.md_reading;
                file.md.clone().map(|md| (md, reading))
            })
            .collect();
        for (md, reading) in views {
            md.update(cx, |md, cx| {
                md.set_config(MdViewConfig { reading, ..config }, cx)
            });
        }
    }

    /// What a clicked link in a document does, `base` being the path it is resolved against:
    /// a destination that names a place is navigated to, the web and mail are handed to the
    /// operating system, and anything else is nothing at all.
    pub fn follow_link(&mut self, base: &str, target: &str, cx: &mut Context<Self>) {
        self.follow_link_from(self.project(cx), base, target, cx);
    }

    /// Follow transcript links from the agent's project, including in a cross-project Teams view.
    /// An expired conversation supplies no project for relative links.
    pub fn follow_agent_link(&mut self, agent: AgentId, target: &str, cx: &mut Context<Self>) {
        let project = self.project_of_agent(agent, cx).filter(|project| {
            self.projects
                .get(project)
                .is_some_and(|open| open.conversations.contains_key(&agent))
        });
        self.follow_link_from(project, "", target, cx);
    }

    fn follow_link_from(
        &mut self,
        project: Option<ProjectId>,
        base: &str,
        target: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some((path, locus)) = crate::state::nav::file_link(target) {
            self.open_path_at(std::path::Path::new(&path), locus, cx);
            return;
        }
        let dest = project
            .and_then(|project| crate::state::nav::resolve_relative(project, base, target))
            .or_else(|| crate::state::nav::parse_link(target, None).ok());
        if let Some(dest) = dest {
            self.navigate(dest, cx);
            return;
        }
        let lower = target.trim().to_ascii_lowercase();
        if lower.starts_with("mailto:") {
            cx.open_url(target.trim());
        } else if lower.starts_with("http:") || lower.starts_with("https:") {
            self.open_web_link(target.trim().to_string(), cx);
        }
    }

    /// An absolute path, followed: into the editor of the project this window holds it under,
    /// or as a guest tab when no project does. `locus` is where the caret lands.
    pub(super) fn open_path_at(
        &mut self,
        abs: &std::path::Path,
        locus: Option<crate::state::nav::Locus>,
        cx: &mut Context<Self>,
    ) {
        if let Some((project, rel)) = self.project_relative(abs, cx) {
            self.navigate(
                crate::state::nav::Destination {
                    project,
                    view: crate::state::nav::View::Ide { key: rel },
                    lens: None,
                    workspace: None,
                    locus,
                },
                cx,
            );
            return;
        }
        self.open_guest_file(abs, cx);
        if let Some(locus) = locus {
            // The guest tab's key is the absolute path itself (`open_guest_file`).
            self.reveal_ide(&abs.to_string_lossy(), Some(&locus), cx);
        }
    }

    /// A followed web link: opened where a remembered answer says, or asked about.
    pub(crate) fn open_web_link(&mut self, url: String, cx: &mut Context<Self>) {
        // The browser that shows this page is the one browser there is.
        if crate::IN_PAGE {
            cx.open_url(&url);
            return;
        }
        let remembered = self
            .workbench
            .url_choice
            .filter(|(_, until)| *until > web_time::Instant::now())
            .map(|(target, _)| target);
        match remembered {
            Some(target) => self.open_url_in(&url, target, cx),
            None => {
                self.workbench.file_dialog = Some(FileDialog::OpenUrl {
                    url,
                    remember: false,
                    space: None,
                });
                cx.notify();
            }
        }
    }

    /// The same for a link of a space. The dialog shows each site one time in the hour that an answer
    /// holds, so an address with data in it does not leave without a look of the user (`D346`).
    pub(crate) fn open_space_link(&mut self, instance: u64, url: String, cx: &mut Context<Self>) {
        // The scheme, the host and the port: what stands before the third `/`, or `?` and `#`.
        let host = url.find("://").map_or(0, |at| at + 3);
        let end = url[host..].find(['/', '?', '#']);
        let site = url[..end.map_or(url.len(), |end| host + end)].to_ascii_lowercase();
        let key = (instance, site);
        let now = web_time::Instant::now();
        let choices = &mut self.workbench.space_url_choices;
        choices.retain(|_, (_, until)| *until > now);
        if let Some((target, _)) = choices.get(&key).copied() {
            self.open_url_in(&url, target, cx);
            return;
        }
        self.workbench.file_dialog = Some(FileDialog::OpenUrl {
            url,
            remember: false,
            space: Some(key),
        });
        cx.notify();
    }

    /// The browser question's answer: `FileDialog::OpenUrl`'s two buttons. A ticked box keeps the
    /// answer for [`BROWSER_REMEMBER`].
    pub fn answer_open_url(&mut self, target: UrlTarget, cx: &mut Context<Self>) {
        let Some(FileDialog::OpenUrl {
            url,
            remember,
            space,
        }) = self.workbench.file_dialog.clone()
        else {
            return;
        };
        self.close_file_dialog(cx);
        if remember {
            let kept = (target, web_time::Instant::now() + BROWSER_REMEMBER);
            match space {
                Some(key) => {
                    self.workbench.space_url_choices.insert(key, kept);
                }
                None => self.workbench.url_choice = Some(kept),
            }
        }
        self.open_url_in(&url, target, cx);
    }

    /// The browser question's tick box.
    pub fn toggle_url_remember(&mut self, cx: &mut Context<Self>) {
        if let Some(FileDialog::OpenUrl { remember, .. }) = &mut self.workbench.file_dialog {
            *remember = !*remember;
            cx.notify();
        }
    }

    /// Kubiq's own browser needs a project to hold its tab; with none on screen the system's
    /// opens the link instead.
    fn open_url_in(&mut self, url: &str, target: UrlTarget, cx: &mut Context<Self>) {
        let opened = target == UrlTarget::Kubiq && self.open_browser(url, false, cx).is_some();
        if !opened {
            cx.open_url(url);
        }
    }

    /// Ask for every file a project's blob said was open, and open the folders it said were.
    ///
    /// The tree is restored a level at a time: a folder cannot be opened before its parent has
    /// been listed, so what is out of reach waits in `wanted` for the next listing.
    pub(super) fn restore_files(
        &mut self,
        project: ProjectId,
        view: &prefs::ViewPrefs,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        if open.restored {
            return;
        }
        open.restored = true;

        // Tab keys, so a remembered diff reopens as a diff rather than as the file it was taken
        // from. A key that is already open is not opened twice.
        for key in &view.open_files {
            if index_of_key(&open.editor, key).is_some() {
                continue;
            }
            let (path, subject) = from_tab_key(key);
            let mut file = OpenFile::pending_on(&path, subject);
            file.pinned = view.pinned_files.iter().any(|pinned| pinned == key);
            open.editor.open.push(file);
        }

        // Untitled buffers have no path to reread, so they are replayed through the same
        // machinery ⌘N uses: a name and bytes handed straight to the arrival queue, no host round
        // trip. A name already open is not opened twice.
        let scratch: Vec<prefs::Scratch> = view
            .scratch
            .iter()
            .filter(|s| open.editor.index_of(&s.name).is_none())
            .cloned()
            .collect();
        for scratch in scratch {
            let len = scratch.text.len() as u64;
            self.push_untitled(
                project,
                scratch.name,
                FileContents {
                    bytes: scratch.text.into_bytes(),
                    len,
                    truncated: false,
                    is_binary: false,
                    version: None,
                },
                cx,
            );
        }

        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        // `push_untitled` above moved `active` to whichever scratch tab it opened last; the saved
        // active file — real or scratch — is what belongs in front.
        if let Some(active) = &view.active_file
            && let Some(at) = index_of_key(&open.editor, active)
        {
            open.editor.active = at;
        }
        open.explorer.selected = view.selected.clone();
        open.wanted = view.expanded.clone();
        open.board.shut = view.board_shut.clone();
        open.board.popup = view.board_popup;
        // The board's whole filter set, back as it was left (`T-169`). The two id-shaped ones are
        // parsed here and simply dropped if this build cannot read them; one that parses but names
        // something the project no longer has is dropped by `BoardState::prune` when the work
        // arrives, which is the only moment there is anything to check it against.
        open.board.filter = view.board_filter.clone();
        open.board.session = view.board_session.as_deref().and_then(|id| id.parse().ok());
        open.board.labels = view.board_labels.clone();
        open.board.ready_only = view.board_ready_only;
        open.board.mission = view.board_mission.as_deref().and_then(|id| id.parse().ok());
        open.board.prune(&open.work);
        open.teams.hide_done = view.teams_hide_done;

        // Each tab is a panel. A saved arrangement usually carries them and the queued edits are
        // then no-ops, but one that was discarded — a stale version, an unreadable blob — must
        // still leave the files somewhere to be drawn. Untitled tabs are excluded: `push_untitled`
        // above already queued their panel and their bytes, and a `ReadProjectFile` here would ask
        // the host for a path that names nothing on disk.
        let tabs: Vec<(String, String, Subject)> = open
            .editor
            .open
            .iter()
            .filter(|file| !file.untitled)
            .map(|file| (file.key(), file.path.clone(), file.subject))
            .collect();
        // The board's filter field is the window's, so the text just restored into the project's
        // state reaches it the way a project switch does: `fill_task_form` drains this in
        // `render`, where there is a window to call `set_value` with.
        self.refill_fields = true;
        for (key, rel_path, subject) in tabs {
            self.pending_panels
                .push(PanelEdit::Open(PanelKind::item(key)));
            match subject {
                Subject::File => self.bus.send(Message::ReadProjectFile {
                    project_id: project,
                    rel_path,
                    max_bytes: Some(MAX_FILE_BYTES),
                }),
                Subject::Diff(base) => self.bus.send(Message::DiffProjectFile {
                    project_id: project,
                    rel_path,
                    base,
                    old: None,
                    new: None,
                    ignore_eol: true,
                }),
                // The two buffers fill it: `AppState::settle_compares` reads them.
                Subject::Compare(_) => {}
            }
        }
        self.reach_wanted(project, cx);
        cx.notify();
    }

    /// Open whichever remembered folders have become reachable, and ask for what they hold.
    pub(super) fn reach_wanted(&mut self, project: ProjectId, cx: &mut Context<Self>) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let mut wanted = std::mem::take(&mut open.wanted);
        let ask = open.explorer.reopen(&mut wanted);
        open.wanted = wanted;
        for rel_path in &ask {
            open.explorer.set_loading(rel_path, true);
        }

        for rel_path in ask {
            self.bus.send(Message::ProjectTree {
                project_id: project,
                rel_path,
                depth: EXPAND_DEPTH,
                prefetch: false,
            });
        }
        cx.notify();
    }

    // ── Editor ──────────────────────────────────────────────────────

    /// Bring a tab forward. Each file owns its buffer, so nothing is copied and nothing is lost.
    pub fn activate_editor_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        if index >= open.editor.open.len() {
            return;
        }
        open.editor.active = index;
        if let Some(path) = open.editor.active_path() {
            open.explorer.selected = Some(path);
        }
        let key = open.editor.active_file().map(|file| file.key());
        self.drop_code_nav_if(|_, of| Some(of) != key.as_deref());
        self.follow_active_file(cx);
        self.remember(project, cx);
        cx.notify();
    }

    /// Close a tab. One holding unsaved changes asks first, in the window's one file dialog —
    /// which is where Enter and Escape already answer.
    pub fn close_editor_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        let Some(file) = open.editor.open.get(index) else {
            return;
        };
        let key = file.key();
        if self.file_unsaved(project, file, cx) {
            self.workbench.file_dialog = Some(FileDialog::DiscardChanges { key });
            cx.notify();
            return;
        }
        self.force_close_tab(&key, cx);
    }

    /// Drop a tab and its panel, unsaved edit and all. The one path that discards a buffer: every
    /// close that could lose work asks first and lands here on a yes.
    pub(super) fn force_close_tab(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let Some(at) = index_of_key(&open.editor, key) else {
            return;
        };
        let notebook = (project, open.editor.open[at].path.clone());
        open.editor.close(at);
        // A notebook's edits are in the host's document, and the yes drops them there too.
        if self.notebook_unsaved(&notebook, cx) {
            self.notebook_discard(&notebook, cx);
        }
        self.notebook_closed(&notebook, cx);
        self.drop_code_nav_if(|_, of| of == key);
        // A web panel is a session over this buffer, so it goes with the buffer. The browser
        // window may still be on screen; nothing it posts is read from here on.
        self.close_web_session(key);
        crate::state::db::analyzer::plan_docs(cx).forget(project, key);
        ui::spaces::manifest::forget(project, key, cx);
        // The tab and its panel go together, and the panel leaves through a `Window` this does not
        // have — so it queues, like every other edit to the dock.
        self.pending_panels
            .push(PanelEdit::Close(PanelKind::item(key.to_string())));
        self.remember(project, cx);
        cx.notify();
    }

    /// A file panel became the displayed tab of its group, so its file is the active one.
    ///
    /// The dock is where that is decided and the editor learns it from here, which is the same
    /// direction focus already travels.
    pub fn activate_file(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let Some(at) = index_of_key(&open.editor, key) else {
            return;
        };
        open.editor.active = at;
        if let Some(path) = open
            .editor
            .active_file()
            .filter(|file| file.doc.is_none())
            .map(|file| file.path.clone())
        {
            open.explorer.selected = Some(path);
        }
        self.drop_code_nav_if(|_, of| of != key);
        self.follow_active_file(cx);
        // A file panel becoming the displayed tab asks for the keyboard, which the frame grants
        // once it has a window and the file has a buffer — see [`Self::take_editor_focus`].
        self.pending_editor_focus = Some(key.to_string());
        self.remember(project, cx);
        cx.notify();
    }

    /// A file panel left the dock for good, so its tab closes with it.
    ///
    /// A tab holding unsaved changes asks first, which through the dock means **coming back**: the
    /// panel is put in its home group again with its label turned into the question, and a second
    /// close takes it. Bringing it forward is still how the question is answered no.
    pub fn closed_file_panel(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        let Some(at) = index_of_key(&open.editor, key) else {
            // The tab went first — `close_editor_tab` — and this is the panel following it out.
            self.panels.remove(&PanelKind::item(key.to_string()));
            return;
        };

        if self.file_unsaved(project, &open.editor.open[at], cx) {
            self.workbench.file_dialog = Some(FileDialog::DiscardChanges {
                key: key.to_string(),
            });
            self.pending_panels
                .push(PanelEdit::Open(PanelKind::item(key.to_string())));
            cx.notify();
            return;
        }

        if let Some(open) = self.projects.get_mut(&project) {
            let path = open.editor.open[at].path.clone();
            open.editor.close(at);
            self.notebook_closed(&(project, path), cx);
        }
        self.drop_code_nav_if(|_, of| of == key);
        self.close_web_session(key);
        crate::state::db::analyzer::plan_docs(cx).forget(project, key);
        ui::spaces::manifest::forget(project, key, cx);
        self.panels.remove(&PanelKind::item(key.to_string()));
        self.remember(project, cx);
        cx.notify();
    }

    /// Close every open file tab except `key`, in `EditorPaneState::open` order. A dirty tab is
    /// asked for rather than closed — see [`Self::close_editor_tab`] for the ask — so a burst of
    /// "close others" never eats unsaved work.
    pub fn close_editor_tabs_except(&mut self, key: &str, cx: &mut Context<Self>) {
        self.close_editor_tabs_filtered(|_, open_key| open_key != key, cx);
    }

    /// Close the file tabs to the left of `key` in `EditorPaneState::open` order.
    pub fn close_editor_tabs_left(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(at) = self.editor_index_of_key(key, cx) else {
            return;
        };
        self.close_editor_tabs_in_range(0..at, cx);
    }

    /// Close the file tabs to the right of `key` in `EditorPaneState::open` order.
    pub fn close_editor_tabs_right(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(at) = self.editor_index_of_key(key, cx) else {
            return;
        };
        self.close_editor_tabs_in_range(at + 1..usize::MAX, cx);
    }

    /// Close every open file tab.
    pub fn close_all_editor_tabs(&mut self, cx: &mut Context<Self>) {
        self.close_editor_tabs_in_range(0..usize::MAX, cx);
    }

    /// The index of a file tab in the active project's `EditorPaneState::open`, or `None`.
    fn editor_index_of_key(&self, key: &str, cx: &App) -> Option<usize> {
        let project = self.project(cx)?;
        let open = self.projects.get(&project)?;
        index_of_key(&open.editor, key)
    }

    /// Close the tabs the filter names, from the highest index down (so removal never shifts an
    /// index still to come). Dirty ones are only asked for, by [`Self::close_editor_tab`]. A
    /// pinned tab is never in the set at all — every bulk close routes through here, so this is
    /// the one place that has to know a pin blocks a close.
    pub(super) fn close_editor_tabs_filtered(
        &mut self,
        keep: impl Fn(usize, &str) -> bool + Copy,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let indices = {
            let Some(open) = self.projects.get(&project) else {
                return;
            };
            (0..open.editor.open.len())
                .filter(|&ix| {
                    let file = &open.editor.open[ix];
                    !file.pinned && keep(ix, &file.key())
                })
                .collect::<Vec<_>>()
        };
        for ix in indices.into_iter().rev() {
            self.close_editor_tab(ix, cx);
        }
    }

    /// Close the tabs whose indices fall in `range`, high-to-low, each asked if dirty.
    fn close_editor_tabs_in_range(
        &mut self,
        range: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) {
        self.close_editor_tabs_filtered(|ix, _| range.contains(&ix), cx);
    }

    /// Send one text tab's write, `WriteHostFile` for a guest tab (an absolute path, no project
    /// to name) and `WriteProjectFile` otherwise — the branch `OpenFile::guest`'s own doc points
    /// at. `savable()` already required a version before either save path called this, so `guest`
    /// with no `expected` is unreached; skipping rather than sending a message the host would
    /// refuse anyway costs nothing and needs no `unwrap`.
    pub(super) fn send_file_write(
        &self,
        project: ProjectId,
        guest: bool,
        path: String,
        bytes: Vec<u8>,
        expected: Option<FileVersion>,
    ) {
        if guest {
            let Some(expected) = expected else {
                return;
            };
            self.bus.send(Message::WriteHostFile {
                path,
                bytes,
                expected,
            });
        } else {
            self.bus.send(Message::WriteProjectFile {
                project_id: project,
                rel_path: path,
                bytes,
                expected,
                overwrite: false,
            });
        }
    }

    /// Write the file behind one tab — not just the active one — back, so a context menu can save
    /// the tab it was opened on. The save is `save_active_file`'s, with the file named by its tab
    /// key instead of by whatever tab happens to be on screen.
    pub fn save_file(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        let Some(at) = index_of_key(&open.editor, key) else {
            return;
        };
        let Some(file) = open.editor.open.get(at) else {
            return;
        };
        // A notebook is the host's document, not this tab's buffer (the buffer may be a capped,
        // stale read): the host writes it.
        if file.viewer
            == crate::state::editor::ViewerKind::Contributed(crate::ext::ids::NOTEBOOK_VIEWER)
        {
            let key = (project, file.path.clone());
            self.save_notebook(&key, window, cx);
            return;
        }
        // A plan or a mission document is the host's, saved through the open surface.
        if file.doc.is_some() {
            let key = file.key();
            self.save_hosted_tab(&key, window, cx);
            return;
        }
        // An untitled buffer names nothing on disk, so the save is a question first.
        if file.untitled {
            let key = file.key();
            self.ask_save_as(key, window, cx);
            return;
        }
        // A buffer that cannot be written says why, rather than swallowing the keystroke.
        if let Some(refusal) = file.save_refusal() {
            let (key, refusal) = (file.key(), refusal.to_string());
            self.refuse_save(key, refusal, cx);
            return;
        }
        // A capture writes its flatten, not text.
        if file.image_edit().is_some() {
            self.save_image_file(project, key, cx);
            return;
        }
        let Some(buffer) = file.buffer() else {
            return;
        };
        let text = buffer.read(cx).value().to_string();
        let (path, expected, guest) = (file.path.clone(), file.version(), file.guest);
        let bytes = file.file_bytes(text.clone());
        if let Some(open) = self.projects.get_mut(&project)
            && let Some(file) = open.editor.find_mut(&path)
        {
            file.mark_saving(text);
        }
        self.send_file_write(project, guest, path, bytes, expected);
        cx.notify();
    }

    /// Open the right-click menu on a tab, anchored where the button went down.
    ///
    /// The dock's tab bar draws the tab whose kind this is and hands the click across the
    /// renderer seam; the menu itself is painted here, over the window, so it is a fact about
    /// `AppState` rather than about the dock.
    pub fn open_tab_menu(&mut self, kind: PanelKind, at: (f32, f32), cx: &mut Context<Self>) {
        if self.workbench.open_menu != Some(MenuId::Explorer) && self.workbench.open_menu.is_some()
        {
            self.close_menu(cx);
        }
        self.workbench.open_menu = Some(MenuId::Tab);
        self.workbench.tab_menu = Some((kind, at));
        cx.notify();
    }

    /// Act on one row of the open tab menu, by the row's index.
    ///
    /// The row at that index is read off `ui::tab_menu::rows(&kind, pinned)` — the same call the
    /// frame drew from — rather than a hardcoded position, because Pin/Unpin and the suppressed
    /// Close row mean two tabs of the same kind can offer different-length menus; a literal index
    /// table would have to know that shape twice.
    pub fn pick_tab_menu(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((kind, _)) = self.workbench.tab_menu.clone() else {
            return;
        };
        self.workbench.open_menu = None;
        self.workbench.tab_menu = None;
        let pinned = self.tab_pinned(&kind, cx);
        let restartable = self.tab_restartable(&kind, cx);
        let formattable = self.tab_formattable(&kind, cx);
        let held = self.tab_held_document(&kind, cx);
        let rows = ui::tab_menu::rows_for(&kind, pinned, restartable, formattable, held);
        // The workspace rows sit after the menu's own rows and one separator.
        if index > rows.len() {
            let workspace = self.tab_workspace_rows(&kind, cx);
            if let Some((_, row)) = workspace.get(index - rows.len() - 1) {
                self.pick_tab_workspace_row(&kind, *row, cx);
            }
            cx.notify();
            return;
        }
        let Some(&row) = rows.get(index) else {
            return;
        };
        match &kind {
            PanelKind::Item(item) if item.is_store_query() => match row {
                "Hide" => self.hide_query_item(item, cx),
                "Close" => self.close_query_item(item, cx),
                _ => {}
            },
            PanelKind::Item(item) if item.is_foreign() => match row {
                "Hide" => self.hide_foreign_item(item, cx),
                "Close" => self.close_foreign_item(item, cx),
                "Save" => self.save_foreign_item(item, cx),
                _ => {}
            },
            PanelKind::Item(item) if !item.is_doc() => {
                let key = item.tab.clone();
                if let Some(action) = ExplorerAction::SHARED_FILE
                    .into_iter()
                    .find(|action| action.label() == row)
                {
                    self.run_tab_file_action(action, &key, window, cx);
                    cx.notify();
                    return;
                }
                match row {
                    "Close" => self.close_editor_tab_at_key(&key, cx),
                    "Close Others" => self.close_editor_tabs_except(&key, cx),
                    "Close Left" => self.close_editor_tabs_left(&key, cx),
                    "Close Right" => self.close_editor_tabs_right(&key, cx),
                    "Close All" => self.close_all_editor_tabs(cx),
                    "Reveal in Explorer" => self.reveal_tab_in_explorer(&key, cx),
                    "Refresh" => self.refresh_editor_tab(&key, cx),
                    "Save" => self.save_file(&key, window, cx),
                    ui::tab_menu::EXPORT_PLAN => self.open_export_plan_dialog(&key, window, cx),
                    "Format" => self.format_editor_tab(&key, window, cx),
                    "Word Wrap" => self.toggle_editor_wrap(window, cx),
                    "Pin" | "Unpin" => self.toggle_tab_pin(kind, cx),
                    _ => {}
                }
            }
            PanelKind::Item(item) => {
                let key = item.tab.clone();
                match row {
                    "Close" => self.close_kb_doc(&key, cx),
                    "Save" => self.save_kb_doc(&key, cx),
                    "Reveal in Explorer" => self.reveal_kb_doc(&key, cx),
                    "Pin" | "Unpin" => self.toggle_tab_pin(kind, cx),
                    _ => {}
                }
            }
            // Terminal and chat tabs share the whole menu: name it, put it away, end it, or pin
            // it against the putting away. See `ui::tab_menu` for why Hide and Close are two rows
            // rather than one, and why pinning suppresses only the first.
            //
            // **Neither close goes through `ui::dock::close_panel`.** This runs inside an
            // `AppState` update, and that function takes a second lease on the same entity to
            // reach the dock — a circular lease, which panics rather than closing anything. The
            // state path queues a `PanelEdit` instead, which is what every other close in the
            // window already does.
            PanelKind::Terminal(pane_id) => match row {
                "Rename…" => self.open_rename_tab(kind, window, cx),
                "Restart" => self.restart_pane_tool(*pane_id, cx),
                "Hide" => self.detach_pane(*pane_id, cx),
                "Close" => self.ask_close_pane(*pane_id, cx),
                "Pin" | "Unpin" => self.toggle_tab_pin(kind, cx),
                _ => {}
            },
            PanelKind::Chat(id) => match row {
                "Rename…" => self.open_rename_tab(kind, window, cx),
                "Hide" => self.close_chat_tab(*id, cx),
                // The conversation's own Delete, raised from the tab that is looking at it. The
                // tab stays up: the confirm is painted *inside* the conversation panel, so hiding
                // first would ask a question nothing draws. A tab attached to nothing has no
                // conversation to end, and its Close is the hide.
                "Close" => match self.chat_tab_agent(*id, cx) {
                    Some(agent_id) => {
                        self.workbench.confirm_end_conversation = Some(agent_id);
                    }
                    None => self.close_chat_tab(*id, cx),
                },
                "Pin" | "Unpin" => self.toggle_tab_pin(kind, cx),
                _ => {}
            },
            _ => {}
        }
        cx.notify();
    }

    /// Raise the rename dialog on a terminal or a chat tab, seeded with its current label.
    fn open_rename_tab(&mut self, kind: PanelKind, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.tab_current_name(&kind, cx);
        self.open_file_dialog(
            FileDialog::RenameTab {
                kind,
                current: current.clone(),
            },
            &current,
            window,
            cx,
        );
    }

    /// What a terminal or a chat tab is called right now — the same title
    /// `ui::dock::WorkbenchPanel::tab` computes before it is truncated for the strip, which is
    /// what a rename starts from.
    fn tab_current_name(&self, kind: &PanelKind, cx: &App) -> String {
        match kind {
            PanelKind::Terminal(pane_id) => self
                .pane_label(*pane_id)
                .map(|label| label.title.to_string())
                .unwrap_or_else(|| "pane".to_string()),
            PanelKind::Chat(id) => {
                let attached = self
                    .open_project(cx)
                    .and_then(|open| open.chats.iter().find(|tab| tab.id == *id))
                    .and_then(|tab| tab.attached);
                match attached.and_then(|agent| self.work(cx)?.agent(agent)) {
                    Some(agent) => self.agent_label(agent).title.to_string(),
                    None => self
                        .tab_name(kind)
                        .map(|name| name.to_string())
                        .unwrap_or_else(|| "New chat".to_string()),
                }
            }
            _ => self
                .tab_name(kind)
                .map(|name| name.to_string())
                .unwrap_or_default(),
        }
    }

    /// Run one of the shared file-path rows ([`ExplorerAction::SHARED_FILE`]) on the file a tab
    /// names. A guest tab (outside every project) offers only the copies and the file manager:
    /// the web export and a rename act on a project path.
    fn run_tab_file_action(
        &mut self,
        action: ExplorerAction,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (rel, _) = from_tab_key(key);
        let guest = self.file(key, cx).is_some_and(|file| file.guest);
        if guest && matches!(action, ExplorerAction::OpenInWeb | ExplorerAction::Rename) {
            return;
        }
        let link = View::Ide {
            key: key.to_string(),
        };
        self.run_file_action(action, rel, link, window, cx);
    }

    /// Put the explorer on a tab's file: the rail switches to it, the folders above open and the
    /// row scrolls into view — the navigation a `kubiq://` explorer link does.
    fn reveal_tab_in_explorer(&mut self, key: &str, cx: &mut Context<Self>) {
        let (rel, _) = from_tab_key(key);
        let guest = self.file(key, cx).is_some_and(|file| file.guest);
        if guest {
            return;
        }
        if let Some(project) = self.project(cx) {
            self.navigate(Destination::new(project, View::Explorer { path: rel }), cx);
        }
    }

    /// Whether a file tab's menu offers Format: a text buffer in JSON, YAML or XML.
    /// Whether a file tab holds a plan or a mission document, and if so whether it can be exported
    /// — a plan can. `None` for every other tab.
    pub fn tab_held_document(&self, kind: &PanelKind, cx: &App) -> Option<bool> {
        let key = kind.tab_key()?;
        let doc = self.file(key, cx)?.doc.as_ref()?;
        Some(matches!(
            doc,
            crate::state::document::DocumentHandle::Plan { .. }
        ))
    }

    pub fn tab_formattable(&self, kind: &PanelKind, cx: &App) -> bool {
        let Some(key) = kind.tab_key() else {
            return false;
        };
        self.file(key, cx).is_some_and(|file| {
            file.buffer().is_some() && crate::state::format::can_format(file.language)
        })
    }

    /// Format a tab's buffer in place: one `replace_all` (so one undo step, and the change event
    /// dirties it), never a save. A parse error leaves the buffer alone and raises a notification.
    fn format_editor_tab(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.file(key, cx) else {
            return;
        };
        let (Some(buffer), language) = (file.buffer().cloned(), file.language) else {
            return;
        };
        let name = file.path.to_string();
        let text = buffer.read(cx).value().to_string();
        match crate::state::format::format_text(language, &text) {
            None => {}
            Some(Ok(formatted)) => {
                if formatted != text {
                    buffer.update(cx, |state, cx| state.replace_all(formatted, window, cx));
                }
            }
            Some(Err(reason)) => {
                self.raise_notification(
                    kubiq_proto::notifications::NotificationRequest::error(
                        kubiq_proto::notifications::Family::Files,
                        format!("Cannot format {name}: {reason}"),
                    )
                    .with_category("format"),
                );
            }
        }
        cx.notify();
    }

    /// Refresh a tab: re-read its file from disk. A buffer holding unsaved edits asks first, in
    /// the same dialog a close does.
    fn refresh_editor_tab(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(file) = self.file(key, cx) else {
            return;
        };
        if file.untitled || file.guest || file.subject != Subject::File {
            return;
        }
        let unsaved = self
            .project(cx)
            .is_some_and(|project| self.file_unsaved(project, file, cx));
        if unsaved {
            self.workbench.file_dialog = Some(FileDialog::ReloadChanges {
                key: key.to_string(),
            });
            cx.notify();
            return;
        }
        self.reload_editor_tab(key, cx);
    }

    /// Drop a tab's buffer and ask for the file again, keeping the caret and scroll as the
    /// watcher's own re-read does. Edits are discarded: callers have already asked.
    pub(super) fn reload_editor_tab(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        let Some(file) = open
            .editor
            .open
            .get(index_of_key(&open.editor, key).unwrap_or(usize::MAX))
        else {
            return;
        };
        let path = file.path.clone();
        let restore = file.buffer().map(|buffer| {
            let state = buffer.read(cx);
            (state.selected_range(), state.scroll_offset())
        });
        // A notebook's edits are in the host's document: it reads the file again too.
        let notebook = (project, path.clone());
        if self.notebook_unsaved(&notebook, cx) {
            self.notebook_discard(&notebook, cx);
        }
        if let Some(open) = self.projects.get_mut(&project)
            && let Some(file) = open.editor.find_mut(&path)
        {
            if let Some((selection, scroll)) = restore {
                file.set_restore(selection, scroll);
            }
            file.reload();
        }
        self.bus.send(Message::ReadProjectFile {
            project_id: project,
            rel_path: path,
            max_bytes: Some(MAX_FILE_BYTES),
        });
        cx.notify();
    }

    /// Close the one tab named by a key, the way the close button does: a dirty tab is asked for
    /// rather than silently closed.
    fn close_editor_tab_at_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(at) = self.editor_index_of_key(key, cx) else {
            return;
        };
        self.close_editor_tab(at, cx);
    }

    /// Open the new-pane control's chevron menu, anchored where the button went down.
    ///
    /// The list is asked for again here rather than trusted from attach: a shell installed since
    /// the window opened is offered, and the probe is a handful of `stat` calls on the host's own
    /// thread. Whatever is already known is what this frame draws; the answer replaces it.
    pub fn open_new_pane_menu(&mut self, at: (f32, f32), cx: &mut Context<Self>) {
        if self.workbench.open_menu.is_some() {
            self.close_menu(cx);
        }
        self.workbench.open_menu = Some(MenuId::NewPane);
        self.workbench.new_pane_menu = Some(at);
        self.ask_shells(cx);
        self.bus.send(Message::ListAgentTypes);
        cx.notify();
    }

    /// Ask for the shells of the host a new terminal would start on: the current project's —
    /// a drone's, for a project one serves — else the active host. `ListShells` names no project,
    /// so `send` alone would ask `active`, which need not be where `SpawnWorkspace` lands. A list
    /// from a different host than the last ask is cleared first, never shown as this one's.
    pub(crate) fn ask_shells(&mut self, cx: &App) {
        let host = self.shells_host(cx);
        if self.workbench.shells_from != Some(host) {
            self.workbench.shells.clear();
            self.workbench.shells_from = Some(host);
        }
        self.bus.send_to(host, Message::ListShells);
    }

    /// The host a new terminal starts on: the current project's, else the active host.
    pub(crate) fn shells_host(&self, cx: &App) -> crate::app::HostRef {
        match self.project(cx) {
            Some(project_id) => self.bus.host_of_project(project_id),
            None => self.bus.active(),
        }
    }

    /// Open the titlebar's run picker, anchored where the chevron was clicked: a filter field with
    /// the caret in it, over every tool this project offers.
    ///
    /// The list is asked for again here for [`Self::open_new_pane_menu`]'s reason: a tool added
    /// in the settings since the window opened is offered without a restart, and the project's
    /// runner files are read again. Whatever is already known is what this frame draws; the
    /// answer replaces it.
    pub fn open_run_tool_menu(
        &mut self,
        at: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workbench.open_menu.is_some() {
            self.close_menu(cx);
        }
        self.workbench.open_menu = Some(MenuId::RunTool);
        self.workbench.run_tool_menu = Some(at);
        self.workbench.run_tool_filter.clear();
        self.workbench.run_tool_cursor = 0;
        self.run_tool_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.bus.send(Message::ListTools {
            project_id: self.project(cx),
        });
        cx.notify();
    }

    /// Dismiss the run picker — an outside click, Escape, or a row that has done its work.
    pub fn dismiss_run_tool_menu(&mut self, cx: &mut Context<Self>) {
        self.workbench.open_menu = None;
        self.workbench.run_tool_menu = None;
        self.workbench.run_tool_filter.clear();
        cx.notify();
    }

    /// The field changed under an open picker: new rows, and the cursor back to the top.
    pub(super) fn retype_run_picker(&mut self, typed: String, cx: &mut Context<Self>) {
        if self.workbench.run_tool_menu.is_none() {
            return;
        }
        self.workbench.run_tool_filter = typed;
        self.workbench.run_tool_cursor = 0;
        cx.notify();
    }

    /// What the run picker offers right now, as the window's own listing and the open project's
    /// favourites and recents read.
    pub fn run_picker_rows(&self, cx: &App) -> Vec<run_picker::PickerRow> {
        let prefs = self.open_project(cx).map(|open| &open.prefs);
        run_picker::rows(
            &self.workbench.tools,
            prefs.map_or(&[][..], |prefs| prefs.tool_favorites.as_slice()),
            prefs.map_or(&[][..], |prefs| prefs.tool_recents.as_slice()),
            &self.workbench.run_tool_filter,
        )
    }

    /// Move the picker's keyboard cursor one row, stopping at the ends.
    pub fn move_run_picker(&mut self, down: bool, cx: &mut Context<Self>) {
        let last = self.run_picker_rows(cx).len().saturating_sub(1);
        let at = &mut self.workbench.run_tool_cursor;
        *at = match down {
            true => (*at + 1).min(last),
            false => at.saturating_sub(1),
        };
        cx.notify();
    }

    /// Enter in the picker: the row under the cursor does what clicking its name does.
    pub fn press_run_picker(&mut self, cx: &mut Context<Self>) {
        let rows = self.run_picker_rows(cx);
        let at = self
            .workbench
            .run_tool_cursor
            .min(rows.len().saturating_sub(1));
        if let Some(row) = rows.get(at) {
            self.activate_tool(row.index, cx);
        }
    }

    /// The pane a listed tool is held by in the open project: the running one if there is one,
    /// else a stopped one that is still kept (`wait_on_exit`). Returns the pane and whether it is
    /// running.
    pub fn tool_pane(&self, index: usize, cx: &App) -> Option<(PaneId, bool)> {
        let listed = self.workbench.tools.get(index)?;
        let panes = self.panes(cx);
        let held = |running: bool| {
            panes.iter().find(|pane| {
                pane.running == running
                    && pane
                        .tool
                        .as_ref()
                        .is_some_and(|run| run.scope == listed.scope && run.id == listed.tool.id)
            })
        };
        held(true)
            .or_else(|| held(false))
            .map(|pane| (pane.id, pane.running))
    }

    /// Clicking a row's name, or Enter on it: a tool with a pane is brought forward and given the
    /// keyboard; one without is run. Either way the picker closes.
    pub fn activate_tool(&mut self, index: usize, cx: &mut Context<Self>) {
        match self.tool_pane(index, cx) {
            Some((pane_id, _)) => {
                self.reveal_pane_region(cx);
                // A no-op for a pane already on screen, which only needs the keyboard.
                self.reattach_pane(pane_id, cx);
                self.pending_focus = Some(pane_id);
                self.focus_pane(pane_id, cx);
            }
            None => self.run_tool_at(index, cx),
        }
        self.dismiss_run_tool_menu(cx);
    }

    /// The Play on a row. A tool with no pane is run; one whose pane is held but stopped is run
    /// again in a fresh pane, the spent one taken away. A running tool has no Play — its row
    /// offers Stop and Restart — so nothing here ever starts a second copy.
    pub fn play_tool(&mut self, index: usize, cx: &mut Context<Self>) {
        match self.tool_pane(index, cx) {
            Some((_, true)) => {}
            Some((pane_id, false)) => self.restart_pane_tool(pane_id, cx),
            None => self.run_tool_at(index, cx),
        }
        self.dismiss_run_tool_menu(cx);
    }

    /// The Stop on a running row: kill the process, keep the pane. The picker stays up — the row
    /// turns to Play when the host says the process is gone.
    pub fn stop_tool(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some((pane_id, true)) = self.tool_pane(index, cx) {
            self.bus.send(Message::StopPane { pane_id });
        }
    }

    /// The Restart on a running row: replace the pane with a fresh run.
    pub fn restart_tool(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some((pane_id, _)) = self.tool_pane(index, cx) {
            self.restart_pane_tool(pane_id, cx);
        }
        self.dismiss_run_tool_menu(cx);
    }

    /// Whether the project has starred the tool at one index of the listing.
    pub fn tool_is_favorite(&self, index: usize, cx: &App) -> bool {
        let Some(listed) = self.workbench.tools.get(index) else {
            return false;
        };
        let key = listed.tool.id.to_string();
        self.open_project(cx)
            .is_some_and(|open| open.prefs.tool_favorites.contains(&key))
    }

    /// The star on a row. The picker stays up: starring is not choosing.
    pub fn toggle_tool_favorite(&mut self, index: usize, cx: &mut Context<Self>) {
        let (Some(listed), Some(project)) = (self.workbench.tools.get(index), self.project(cx))
        else {
            return;
        };
        let key = listed.tool.id.to_string();
        if let Some(open) = self.projects.get_mut(&project) {
            run_picker::toggle_favorite(&mut open.prefs.tool_favorites, &key);
        }
        self.store_prefs(project);
        cx.notify();
    }

    /// Run the tool at one index of `WorkbenchState::tools`, if it is one this host can run.
    ///
    /// The one place a listed row becomes a `RunTool`: the play button and the picker both come
    /// through here, so neither can start a tool the other would refuse.
    pub fn run_tool_at(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(listed) = self.workbench.tools.get(index) else {
            return;
        };
        if !listed.applicable {
            return;
        }
        let (scope, id) = (listed.scope.clone(), listed.tool.id);
        self.run_tool(scope, id, cx);
    }

    /// The titlebar's play triangle: run the first tool this project offers. Nothing happens when
    /// it offers none — the chevron beside it is what says so.
    pub fn run_first_tool(&mut self, cx: &mut Context<Self>) {
        if let Some(&first) = self.workbench.run_tool_rows().first() {
            self.run_tool_at(first, cx);
        }
    }

    /// Act on one row of the open new-pane menu, by the row's index.
    ///
    /// A detached row brings a still-running pane's panel back; a shell row starts a pane running
    /// that shell — the same call the "+" makes, with a program on it; the console is revealed
    /// rather than started. All three are `ui::menus::new_pane`'s own entries: the row and the
    /// action behind it are one thing now, so this resolves an index and runs what it finds.
    pub fn pick_new_pane_menu(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workbench.open_menu = None;
        self.workbench.new_pane_menu = None;
        self.pick_menu_row(ids::MENU_NEW_PANE, index, window, cx);
    }

    /// Dismiss the new-pane menu — an outside click, or a pick already taken it.
    pub fn dismiss_new_pane_menu(&mut self, cx: &mut Context<Self>) {
        self.workbench.open_menu = None;
        self.workbench.new_pane_menu = None;
        cx.notify();
    }

    /// Open the titlebar's overflow chevron menu, anchored where the button went down.
    ///
    /// What it offers — remote connect, web export, window capture, settings — used to be four
    /// separate controls on the strip; folding them behind a chevron is the same trade
    /// [`Self::open_new_pane_menu`] makes for the dock's own.
    pub fn open_overflow_menu(&mut self, at: (f32, f32), cx: &mut Context<Self>) {
        if self.workbench.open_menu.is_some() {
            self.close_menu(cx);
        }
        self.workbench.open_menu = Some(MenuId::Overflow);
        self.workbench.overflow_menu = Some(at);
        cx.notify();
    }

    /// Act on one row of the open overflow menu, by the row's index.
    pub fn pick_overflow_menu(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workbench.open_menu = None;
        self.workbench.overflow_menu = None;
        self.pick_menu_row(ids::MENU_OVERFLOW, index, window, cx);
    }

    /// Dismiss the overflow menu — an outside click, or a pick already taken it.
    pub fn dismiss_overflow_menu(&mut self, cx: &mut Context<Self>) {
        self.workbench.open_menu = None;
        self.workbench.overflow_menu = None;
        cx.notify();
    }

    /// Open the titlebar's remote-host chevron menu, anchored where it was clicked.
    pub fn open_remote_menu(&mut self, at: (f32, f32), cx: &mut Context<Self>) {
        if self.workbench.open_menu.is_some() {
            self.close_menu(cx);
        }
        self.workbench.open_menu = Some(MenuId::Remote);
        self.workbench.remote_menu = Some(at);
        cx.notify();
    }

    /// Dismiss the remote menu — an outside click, or a pick already taken it.
    pub fn dismiss_remote_menu(&mut self, cx: &mut Context<Self>) {
        self.workbench.open_menu = None;
        self.workbench.remote_menu = None;
        cx.notify();
    }

    /// Open the titlebar's new-project chevron menu, anchored where it was clicked.
    ///
    /// The same three rows the project picker's foot offers — add, clone, remote — reached
    /// without opening the picker first. The `+` beside it runs the first of the three directly.
    pub fn open_new_project_menu(&mut self, at: (f32, f32), cx: &mut Context<Self>) {
        if self.workbench.open_menu.is_some() {
            self.close_menu(cx);
        }
        self.workbench.open_menu = Some(MenuId::NewProject);
        self.workbench.new_project_menu = Some(at);
        cx.notify();
    }

    /// Act on one row of the open new-project menu, by the row's index — the same action its
    /// namesake row runs in the project picker (`ui::project_menu`'s `add_row`, `clone_row` and
    /// `remote_row`).
    pub fn pick_new_project_menu(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workbench.open_menu = None;
        self.workbench.new_project_menu = None;
        self.pick_menu_row(ids::MENU_NEW_PROJECT, index, window, cx);
    }

    /// Dismiss the new-project menu — an outside click, or a pick already taken it.
    pub fn dismiss_new_project_menu(&mut self, cx: &mut Context<Self>) {
        self.workbench.open_menu = None;
        self.workbench.new_project_menu = None;
        cx.notify();
    }

    /// Open the hidden-agents chevron beside New agent, anchored where it was clicked (`T-266`).
    ///
    /// What it lists is computed when it opens — the agent panes with no panel over them — so
    /// nothing is asked of the host and nothing is cached.
    pub fn open_hidden_agents_menu(&mut self, at: (f32, f32), cx: &mut Context<Self>) {
        if self.workbench.open_menu.is_some() {
            self.close_menu(cx);
        }
        self.workbench.open_menu = Some(MenuId::HiddenAgents);
        self.workbench.hidden_agents_menu = Some(at);
        cx.notify();
    }

    /// Act on one row of the open hidden-agents menu: reattach that agent's pane.
    pub fn pick_hidden_agents_menu(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workbench.open_menu = None;
        self.workbench.hidden_agents_menu = None;
        self.pick_menu_row(ids::MENU_HIDDEN_AGENTS, index, window, cx);
    }

    /// Dismiss the hidden-agents menu — an outside click, or a pick already taken it.
    pub fn dismiss_hidden_agents_menu(&mut self, cx: &mut Context<Self>) {
        self.workbench.open_menu = None;
        self.workbench.hidden_agents_menu = None;
        cx.notify();
    }

    /// Run whatever sits at one index of one bar menu (`T-267`).
    ///
    /// The one place a bar-menu index becomes an action, for every one of them. The list is
    /// `ui::menus::entries` — the very list the overlay drew, contributed blocks included — so a
    /// row and the action behind it cannot drift apart, and a row with nothing behind it (a
    /// heading, a hairline, an index past the end) does nothing.
    fn pick_menu_row(
        &mut self,
        menu: crate::ext::SlotId,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let action = crate::ui::menus::entries(menu, self, cx)
            .into_iter()
            .nth(index)
            .and_then(|entry| entry.enabled.then_some(entry.action).flatten());
        if let Some(action) = action {
            action(self, window, cx);
        }
        cx.notify();
    }

    /// Open the search panel and bring it into focus.
    pub fn open_search(&mut self, _: &OpenSearch, window: &mut Window, cx: &mut Context<Self>) {
        self.reveal_search(window, cx);
    }

    /// ⇧⌘O: bring the outline panel out if it is put away.
    pub fn open_outline(&mut self, _: &OpenOutline, window: &mut Window, cx: &mut Context<Self>) {
        self.reveal_outline(window, cx);
    }

    /// Rebuild the outline once the typing stops.
    ///
    /// The parse is a second one over the same bytes — see `kubiq_code::outline` — so it is worth
    /// neither doing per keystroke nor doing at all while the panel is put away. The generation
    /// token is `md_reflow_gen`'s device: a debounce that lost the race installs nothing.
    pub(super) fn schedule_outline(&mut self, cx: &mut Context<Self>) {
        if !self.outline_panel_open(cx) {
            return;
        }
        self.outline_gen = self.outline_gen.wrapping_add(1);
        let token = self.outline_gen;
        let Some((key, text, ext)) = self.active_buffer_text(cx) else {
            self.outline = Vec::new();
            self.outline_key = String::new();
            return;
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(OUTLINE_DEBOUNCE).await;
            let defs = cx
                .background_spawn(async move { kubiq_code::outline(&text, &ext) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if token == this.outline_gen {
                    if key != this.outline_key {
                        this.outline_folded.clear();
                        this.outline_hidden.clear();
                    }
                    this.outline = defs;
                    this.outline_key = key;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The outline the panel draws, when the tab it was parsed from is no longer the tab on screen.
    ///
    /// A tab switch is not a keystroke, so it is parsed on the spot rather than debounced: waiting
    /// would draw the outgoing file's definitions over the incoming file's text.
    pub(super) fn settle_outline(&mut self, cx: &mut Context<Self>) {
        if !self.outline_panel_open(cx) {
            return;
        }
        match self.active_buffer_text(cx) {
            Some((key, _, _)) if key == self.outline_key => {}
            // The folds name a definition by name and line, which means nothing in another file.
            Some((key, text, ext)) => {
                self.outline = kubiq_code::outline(&text, &ext);
                self.outline_key = key;
                self.outline_folded.clear();
                self.outline_hidden.clear();
                cx.notify();
            }
            None => {
                if !self.outline.is_empty() {
                    self.outline = Vec::new();
                    self.outline_key = String::new();
                    self.outline_folded.clear();
                    self.outline_hidden.clear();
                    cx.notify();
                }
            }
        }
    }

    /// Whether the outline panel is in the dock at all. Nothing is parsed for a panel nobody has
    /// asked for.
    fn outline_panel_open(&mut self, cx: &mut Context<Self>) -> bool {
        // Read rather than `panel()`: that one builds the entity if it is missing, and a window
        // whose user never opens the outline should not carry one.
        let Some(panel) = self.panels.get(&PanelKind::Outline).cloned() else {
            return false;
        };
        dock::holds(&self.dock.clone(), &panel, cx)
    }

    /// The active tab's key, its text and its extension — everything an outline is made of.
    fn active_buffer_text(&self, cx: &App) -> Option<(String, String, String)> {
        let file = self.editor(cx)?.active_file()?;
        let text = file.buffer()?.read(cx).value().to_string();
        Some((
            tab_key(&file.path, Subject::File),
            text,
            kubiq_code::extension(&file.path),
        ))
    }

    /// Dismiss the tab's menu — an outside click, or a pick already taken it.
    pub fn dismiss_tab_menu(&mut self, cx: &mut Context<Self>) {
        self.workbench.open_menu = None;
        self.workbench.tab_menu = None;
        cx.notify();
    }

    /// The caret's one-based position, as the status bar reports it. Absent when nothing is open,
    /// so the status bar omits the segment rather than reporting a caret in a buffer nobody is
    /// looking at.
    pub fn cursor_line_column(&self, cx: &App) -> Option<(u32, u32)> {
        let buffer = self.editor(cx)?.active_file()?.buffer()?;
        let position = buffer.read(cx).cursor_position();
        Some((position.line + 1, position.character + 1))
    }

    /// Close the active file's tab — the keyboard equivalent of clicking its ×.
    pub fn close_active_editor(
        &mut self,
        _: &CloseEditor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(key) = self.api_tab_in_front(window, cx) {
            self.close_api_tab(&key, cx);
            return;
        }
        // A displayed SQL or table tab is the one ⌘W means, ahead of a file tab behind it.
        if self.close_active_db_tab(cx) || self.close_active_browser_tab(cx) {
            return;
        }
        // A query store file holds nothing a close can lose: its text is written as it closes.
        if let Some(item) = self
            .workbench
            .active_panel
            .as_ref()
            .and_then(PanelKind::item_key)
            .filter(|item| item.is_store_query())
            .cloned()
        {
            self.close_query_item(&item, cx);
            return;
        }
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        if open.editor.active_file().is_none() {
            return;
        }
        self.close_editor_tab(open.editor.active, cx);
    }

    /// Close the active file's tab, taking an unsaved edit with it — vim's `:qa`.
    ///
    /// `close_editor_tab` asks before it drops a dirty buffer; `:q!` is the answer given in
    /// advance, so it goes straight to the one path that discards a buffer.
    pub fn discard_active_editor(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        let Some(key) = open.editor.active_file().map(|file| file.key()) else {
            return;
        };
        self.force_close_tab(&key, cx);
    }

    /// Write the active file back.
    ///
    /// Nothing happens with no project and no active file. Every other way this can decline —
    /// bytes that never arrived, a read the host cut short, a guest file — says so in a modal
    /// instead, because a ⌘S that quietly does nothing is indistinguishable from a save.
    pub fn save_active_file(&mut self, _: &SaveFile, window: &mut Window, cx: &mut Context<Self>) {
        // A tab that reads from another workspace writes to that workspace (§11).
        if let Some(PanelKind::Item(item)) = self.workbench.active_panel.clone()
            && item.is_foreign()
        {
            self.save_foreign_item(&item, cx);
            return;
        }
        // A request tab writes through its source, with the revision it read.
        if let Some(key) = self.api_tab_in_front(window, cx) {
            self.save_api_tab(&key, cx);
            return;
        }
        // A tab holding a plan or a mission document saves through the document's own path
        // (`SavePlan`, with its revision guard), not as a file.
        if let Some(key) = self
            .project(cx)
            .and_then(|project| self.projects.get(&project))
            .and_then(|open| open.editor.active_file())
            .filter(|file| file.doc.is_some())
            .map(|file| file.key())
        {
            self.save_hosted_tab(&key, window, cx);
            return;
        }
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        // In the knowledge base the documents are the screen: ⌘S writes every one with unsaved
        // edits (`save_kb_doc` itself declines a clean, saving or read-only one). Another lens
        // does the same when a document's tab is the one in front.
        let doc_in_front = matches!(
            &self.workbench.active_panel,
            Some(PanelKind::Item(item)) if item.is_doc()
        );
        if doc_in_front || self.workbench.rail_mode == crate::state::RailMode::KB {
            let dirty: Vec<String> = open
                .kb
                .docs
                .iter()
                .filter(|doc| doc.dirty())
                .map(|doc| doc.key())
                .collect();
            for key in dirty {
                self.save_kb_doc(&key, cx);
            }
            return;
        }
        let Some(file) = open.editor.active_file() else {
            return;
        };
        // A notebook is the host's document: `save_file`'s own branch says why.
        if file.viewer
            == crate::state::editor::ViewerKind::Contributed(crate::ext::ids::NOTEBOOK_VIEWER)
        {
            let key = file.key();
            self.save_file(&key, window, cx);
            return;
        }
        // An untitled buffer names nothing on disk, so the save is a question first.
        if file.untitled {
            let key = file.key();
            self.ask_save_as(key, window, cx);
            return;
        }
        // A buffer that cannot be written says why, rather than swallowing the keystroke.
        if let Some(refusal) = file.save_refusal() {
            let (key, refusal) = (file.key(), refusal.to_string());
            self.refuse_save(key, refusal, cx);
            return;
        }
        // A capture writes its flatten, not text.
        if file.image_edit().is_some() {
            let key = file.key();
            self.save_image_file(project, &key, cx);
            return;
        }
        let Some(buffer) = file.buffer() else {
            return;
        };
        let text = buffer.read(cx).value().to_string();
        let (path, expected, guest) = (file.path.clone(), file.version(), file.guest);
        let bytes = file.file_bytes(text.clone());

        if let Some(open) = self.projects.get_mut(&project)
            && let Some(file) = open.editor.find_mut(&path)
        {
            file.mark_saving(text);
        }
        self.send_file_write(project, guest, path, bytes, expected);
        cx.notify();
    }

    /// Open an empty buffer with no path yet.
    ///
    /// The tab and its panel open together, the same two steps `select_file` takes; the buffer
    /// itself is built by the arrival machinery, because a buffer needs a window and this does
    /// not have one to hand.
    pub fn new_untitled_file(&mut self, _: &NewFile, _window: &mut Window, cx: &mut Context<Self>) {
        // An image on the clipboard turns the keystroke into a question: paste it as an
        // untitled picture, or open the text buffer the key has always meant. Anything else —
        // text, nothing, a format this build does not draw — is the text path unchanged.
        if clipboard::clipboard_image(cx).is_some() {
            self.workbench.file_dialog = Some(FileDialog::PasteImage);
            cx.notify();
            return;
        }
        self.open_untitled_text(cx);
    }

    /// Paste the clipboard's image as an untitled picture. With text or nothing there the key
    /// is handed back: something deeper may still want it.
    pub fn paste_clipboard_image(
        &mut self,
        _: &PasteClipboardImage,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The feedback modal, while up, takes the paste as its picture (this chord only reaches
        // here outside a text field, so text paste in the modal's inputs is untouched).
        if self.paste_feedback_image(cx) {
            return;
        }
        let Some(bytes) = clipboard::clipboard_image(cx) else {
            cx.propagate();
            return;
        };
        self.open_untitled_image(bytes, cx);
    }

    /// The ⌘N clipboard question answered "text": the keystroke's own meaning, from the modal's
    /// row, its dismissal, and its Escape alike.
    pub fn decline_paste_image(&mut self, cx: &mut Context<Self>) {
        self.close_file_dialog(cx);
        self.open_untitled_text(cx);
    }

    /// The buffer ⌘N has always opened, and the answer the clipboard question falls back to.
    pub(super) fn open_untitled_text(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let path = {
            let Some(open) = self.projects.get_mut(&project) else {
                return;
            };
            // Numbered past whatever is already open, so two of them are told apart.
            (1..)
                .map(|n| format!("untitled-{n}"))
                .find(|path| open.editor.index_of(path).is_none())
                .expect("the numbering grows without bound")
        };
        self.push_untitled(
            project,
            path,
            FileContents {
                bytes: Vec::new(),
                len: 0,
                truncated: false,
                is_binary: false,
                version: None,
            },
            cx,
        );
    }

    /// An untitled text buffer named `name` and holding `text` — numbered past a name already
    /// open (`a.dbml`, `a-2.dbml`), so two exports of the same node are two tabs. A compound
    /// suffix a viewer claims stays whole (`x.pgplan.md`, `x-2.pgplan.md`). Answers the path it
    /// opened.
    pub(super) fn open_untitled_named(
        &mut self,
        name: &str,
        text: String,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let project = self.project(cx)?;
        let open = self.projects.get(&project)?;
        let path = std::iter::once(name.to_string())
            .chain((2..).map(|n| numbered(name, n)))
            .find(|path| open.editor.index_of(path).is_none())
            .expect("the numbering grows without bound");
        let bytes = text.into_bytes();
        let len = bytes.len() as u64;
        self.push_untitled(
            project,
            path.clone(),
            FileContents {
                bytes,
                len,
                truncated: false,
                is_binary: false,
                version: None,
            },
            cx,
        );
        Some(path)
    }

    /// An untitled picture from the clipboard — and, when it lands, from capture: named with
    /// its extension, because `image::format` and `ViewerKind::of` read nothing else.
    pub(super) fn open_untitled_image(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let path = {
            let Some(open) = self.projects.get_mut(&project) else {
                return;
            };
            clipboard::next_capture_name(&open.editor)
        };
        let len = bytes.len() as u64;
        self.push_untitled(
            project,
            path,
            FileContents {
                bytes,
                len,
                truncated: false,
                is_binary: false,
                version: None,
            },
            cx,
        );
    }

    /// Open a buffer with no path yet.
    ///
    /// The tab and its panel open together, the same two steps `select_file` takes; the buffer
    /// itself is built by the arrival machinery, because a buffer needs a window and this does
    /// not have one to hand.
    fn push_untitled(
        &mut self,
        project: ProjectId,
        path: String,
        contents: FileContents,
        cx: &mut Context<Self>,
    ) {
        let markdown_open = self.workbench.settings.ui.markdown_open.layout();
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        open.editor
            .open
            .push(OpenFile::untitled(&path, markdown_open));
        open.editor.active = open.editor.open.len() - 1;
        self.pending_editor_focus = Some(tab_key(&path, Subject::File));
        self.pending_panels
            .push(PanelEdit::Open(PanelKind::item(tab_key(
                &path,
                Subject::File,
            ))));
        // No read is coming, so the bytes are handed over as if one had arrived — an image tab
        // draws them, a text tab builds its buffer from them.
        self.pending_files.push(FileArrival {
            project,
            path,
            contents,
        });
        cx.notify();
    }

    fn ask_save_as(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        // Seeded with the tab's own name: a capture suggests `capture-1.png` rather than
        // asking to be typed from nothing, and a text buffer suggests its `untitled-n`.
        let seed = self
            .project(cx)
            .and_then(|project| self.projects.get(&project))
            .and_then(|open| {
                open.editor
                    .index_of_key(&key)
                    .map(|at| open.editor.open[at].name.clone())
            })
            .unwrap_or_default();
        self.open_file_dialog(FileDialog::SaveAs { key }, &seed, window, cx);
    }

    /// Write the capture behind one tab back: its flatten over `WriteProjectFile`, with the
    /// version discipline any other write carries. Nothing new crosses the bus.
    fn save_image_file(&mut self, project: ProjectId, key: &str, cx: &mut Context<Self>) {
        // Every image now carries a scene, so a save on one nobody annotated would re-encode the
        // file over itself for nothing. An unannotated picture writes nothing.
        if self
            .projects
            .get(&project)
            .and_then(|open| open.editor.open.iter().find(|file| file.key() == key))
            .is_some_and(|file| !file.dirty())
        {
            return;
        }
        let flat = self
            .projects
            .get(&project)
            .and_then(|open| open.editor.open.iter().find(|file| file.key() == key))
            .and_then(|file| {
                file.image_edit().and_then(|edit| {
                    edit.flatten()
                        .map(|png| (file.path.clone(), edit.version, file.guest, png))
                })
            });
        let Some((path, expected, guest, png)) = flat else {
            if let Some(open) = self.projects.get_mut(&project)
                && let Some(file) = open.editor.find_key_mut(key)
            {
                file.save_failed("the picture did not flatten".to_string());
            }
            cx.notify();
            return;
        };
        if let Some(open) = self.projects.get_mut(&project)
            && let Some(file) = open.editor.find_mut(&path)
        {
            file.mark_saving(String::new());
        }
        self.send_file_write(project, guest, path, png, expected);
        cx.notify();
    }

    /// Give an untitled buffer a path and write it there.
    ///
    /// The tab is retitled on the click rather than on the answer — the same bet `select_file`
    /// makes — so a refusal lands on `ProjectFileError` for the path the user chose and the
    /// message on the tab reads correctly. `expected: None` is what already means *create, and
    /// refuse if anything is there*, so there is no new host code behind this at all.
    pub(super) fn save_untitled_as(&mut self, key: &str, path: String, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        let Some(at) = index_of_key(&open.editor, key) else {
            return;
        };
        let (bytes, saving) = save_payload(&open.editor.open[at], cx);
        let Some(bytes) = bytes else {
            if let Some(open) = self.projects.get_mut(&project)
                && let Some(file) = open.editor.find_key_mut(key)
            {
                file.save_failed("the picture did not flatten".to_string());
            }
            cx.notify();
            return;
        };
        self.retarget_editor_tab(project, key, &path, cx);
        if let Some(open) = self.projects.get_mut(&project)
            && let Some(file) = open.editor.find_mut(&path)
        {
            file.mark_saving(saving);
        }
        self.bus.send(Message::WriteProjectFile {
            project_id: project,
            rel_path: path,
            bytes,
            expected: None,
            overwrite: false,
        });
        cx.notify();
    }

    /// Write over the file a save landed on, now that the user has been asked and said yes.
    ///
    /// The same bytes the refused write carried, sent again with `overwrite` — which is the host's
    /// name for *the interface asked*. The tab already points at the path, so nothing is
    /// retargeted here; only the flag is different.
    pub(super) fn overwrite_file(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        let Some(at) = index_of_key(&open.editor, key) else {
            return;
        };
        let path = open.editor.open[at].path.clone();
        let (bytes, saving) = save_payload(&open.editor.open[at], cx);
        let Some(bytes) = bytes else {
            let name = open.editor.open[at].name.clone();
            self.refuse_save(key.to_string(), format!("{name} has no bytes to write"), cx);
            return;
        };
        if let Some(open) = self.projects.get_mut(&project)
            && let Some(file) = open.editor.find_key_mut(key)
        {
            file.mark_saving(saving);
        }
        self.bus.send(Message::WriteProjectFile {
            project_id: project,
            rel_path: path,
            bytes,
            expected: None,
            overwrite: true,
        });
        cx.notify();
    }

    /// Say a save did not happen, and why.
    ///
    /// The buffer is untouched and stays dirty — losing the edits is the one outcome that is never
    /// acceptable — and the modal is what the user gets instead of a keystroke that did nothing
    /// and said nothing.
    pub(super) fn refuse_save(&mut self, key: String, reason: String, cx: &mut Context<Self>) {
        if let Some(project) = self.project(cx)
            && let Some(open) = self.projects.get_mut(&project)
            && let Some(file) = open.editor.find_key_mut(&key)
        {
            file.save_failed(reason.clone());
        }
        self.workbench.file_dialog = Some(FileDialog::SaveFailed { key, reason });
        cx.notify();
    }

    /// Point one open tab at another path, keeping its buffer.
    ///
    /// The panel is keyed by the tab key, and the key is the path — so the panel that drew the old
    /// key is taken out and one for the new key put in. The buffer lives on the tab rather than in
    /// the panel, so nothing typed is lost on the way.
    pub(super) fn retarget_editor_tab(
        &mut self,
        project: ProjectId,
        key: &str,
        path: &str,
        cx: &mut Context<Self>,
    ) {
        let config = self.md_view_config();
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let Some(file) = open.editor.find_key_mut(key) else {
            return;
        };
        file.retarget(path);
        // A rename can make a markdown file of what was not one.
        attach_md_view(file, config, cx);
        let fresh = file.key();
        // A plan document's tab and the form of a space manifest are keyed by the old file key: the
        // viewer builds them again.
        crate::state::db::analyzer::plan_docs(cx).forget(project, key);
        ui::spaces::manifest::forget(project, key, cx);
        self.pending_panels
            .push(PanelEdit::Close(PanelKind::item(key.to_string())));
        self.pending_panels
            .push(PanelEdit::Open(PanelKind::item(fresh.clone())));
        self.pending_editor_focus = Some(fresh);
        self.remember(project, cx);
    }

    /// Turn everything that arrived since the last frame into a buffer.
    ///
    /// In `render`, because a buffer needs a window and a message does not come with one.
    pub(super) fn attach_arrived_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for arrival in std::mem::take(&mut self.pending_files) {
            self.attach_file(arrival, window, cx);
        }
    }

    fn attach_file(&mut self, arrival: FileArrival, window: &mut Window, cx: &mut Context<Self>) {
        let FileArrival {
            project,
            path,
            contents,
        } = arrival;

        // A markdown tab following its file merges the fresh bytes into the buffer it has (`D208`).
        if self
            .projects
            .get(&project)
            .and_then(|open| open.editor.open.iter().find(|file| file.path == path))
            .is_some_and(|file| file.follow && !file.is_loading())
        {
            self.merge_arrival(project, &path, contents, window, cx);
            return;
        }

        // A tab that already holds bytes is never overwritten: there is no reload action, and
        // whatever has been typed into it would go with them.
        let draws_bytes = self
            .projects
            .get(&project)
            .and_then(|open| open.editor.open.iter().find(|file| file.path == path))
            .is_some_and(|file| file.is_loading() && file.draws_bytes());
        if !self
            .projects
            .get(&project)
            .and_then(|open| open.editor.open.iter().find(|file| file.path == path))
            .is_some_and(|file| file.is_loading())
        {
            return;
        }

        // A file whose viewer is a decoder — an image — is handed its own bytes, not a buffer:
        // it is not text and is not nothing, and the decoder wants what the host read. An
        // untitled picture was never on disk, so it opens dirty and closing it asks — as an
        // editable capture when the bytes carry a picture, as read-only bytes when they do not.
        if draws_bytes {
            if let Some(open) = self.projects.get_mut(&project)
                && let Some(file) = open.editor.find_mut(&path)
            {
                if file.untitled {
                    file.set_image_untitled(contents.bytes);
                } else {
                    file.set_image(contents.bytes, contents.version);
                }
            }
            cx.notify();
            return;
        }

        // Bytes that are valid UTF-8 apart from C0 control characters are text: each control
        // character is drawn as its picture, and a save maps the pictures back to the bytes. A
        // file that already holds picture characters cannot be mapped back without doubt, so its
        // buffer is read-only. The scan is skipped for the common file with no control byte.
        let mut read_only = None;
        let mut pictured = false;
        let has_controls = contents
            .bytes
            .iter()
            .any(|b| *b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r'));
        let shown = has_controls
            .then(|| crate::state::editor::control_pictures(&contents.bytes, contents.truncated))
            .flatten()
            .filter(|shown| shown.controls);
        let text = match shown {
            Some(shown) => {
                match shown.ambiguous {
                    true => {
                        read_only = Some(
                            "read-only: the file holds control characters and symbol characters (U+2400 to U+241F), so the symbols could not be saved back to bytes",
                        )
                    }
                    false => pictured = true,
                }
                shown.text
            }
            // A NUL and no UTF-8: the bytes are binary, and the tab says so.
            None if contents.is_binary => {
                if let Some(open) = self.projects.get_mut(&project)
                    && let Some(file) = open.editor.find_mut(&path)
                {
                    file.set_binary();
                }
                cx.notify();
                return;
            }
            // Bytes are the host's, and decoding is the interface's: a file that is not valid
            // UTF-8 is still text somebody wants to read.
            None => String::from_utf8_lossy(&contents.bytes).into_owned(),
        };
        // The head of the text is a contributed viewer's second chance at a path its extension
        // did not settle (`D204`), and it is asked before the buffer is built so the buffer is
        // built in the language that viewer forces. The tab's own language, not the extension's:
        // a viewer forced on before a re-read keeps its highlighting through it.
        let language = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.editor.find_mut(&path))
            .map(|file| {
                file.claim_by_head(crate::ext::viewer::head(&text));
                file.language
            })
            .unwrap_or_else(|| FileLanguage::of(&path));
        // The project's wrap is a preference of the project rather than of a file, so a buffer
        // opens the way the project was left rather than the editor's own default.
        let wrap = self
            .projects
            .get(&project)
            .and_then(|open| open.prefs.editor_wrap)
            .unwrap_or(true);
        // A plan or mission document's buffer is written in with `/` commands, which are a
        // completion trigger here and nowhere else in the tree.
        let held = self
            .projects
            .get(&project)
            .and_then(|open| open.editor.open.iter().find(|file| file.path == path))
            .is_some_and(|file| file.doc.is_some());
        // A file in a language with a grammar gets in-file go to definition (`app/code_nav.rs`).
        let ext = kubiq_code::extension(&path);
        let navigable = ui::code_nav::navigable(&ext);
        let app = self.this.clone();
        let buffer = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .language(ui::editor::highlighter_language(language))
                .line_number(true)
                .folding(true)
                .show_whitespaces(false)
                .soft_wrap(wrap)
                .tab_size(TabSize {
                    tab_size: 2,
                    ..Default::default()
                })
                .default_value(text.clone());
            if read_only.is_some() {
                state.set_readonly(true, cx);
            }
            if held {
                state.lsp_mut().completion_provider =
                    Some(std::rc::Rc::new(ui::editor::SlashCommands));
            }
            if navigable {
                let hook = AppState::code_nav_show_document(app, cx.weak_entity());
                ui::editor::SymbolMarks::install(&mut state, ext, cx);
                state.lsp_mut().show_document = Some(hook);
            }
            state
        });

        // Dirty is kept current by the buffer's own change event, because comparing every frame
        // costs the file's length times the tabs open times the frame rate.
        let watched = path.clone();
        let change = cx.subscribe_in(
            &buffer,
            window,
            move |this, buffer, event: &InputEvent, _window, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                // An edit moves the text the navigation popover lists, and the name a pending go
                // to definition was asked at.
                this.drop_code_nav_if(|of, _| of == project);
                let typed = buffer.read(cx).value().to_string();
                if let Some(open) = this.projects.get_mut(&project) {
                    let key = tab_key(&watched, Subject::File);
                    let promoted = open
                        .editor
                        .find_mut(&watched)
                        .is_some_and(|file| file.refresh_dirty(&typed));
                    // The first edit promotes the preview; as it does, the pane must forget it was
                    // the replaceable preview, or opening another file would close the promoted tab.
                    if promoted {
                        open.editor.promote_key(&key);
                    }
                }
                // The outline is one debounce behind the buffer, and is not rebuilt at all while
                // its panel is put away.
                this.schedule_outline(cx);
                // A tab in annotation mode saves itself once the typing stops (`D208`).
                this.schedule_autosave(project, &watched, cx);
                cx.notify();
            },
        );

        // The status bar reports the caret, so a caret move redraws it.
        cx.observe(&buffer, |_, _, cx| cx.notify()).detach();

        // A destination that named a spot in this file arrived before its bytes did. It outranks
        // a reload's saved caret: the reload is where the tab was, the goto is where the user
        // asked to be.
        let goto = self
            .pending_goto
            .take_if(|(key, _)| *key == tab_key(&path, Subject::File))
            .and_then(|(_, locus)| range_for(&text, &locus));

        let config = self.md_view_config();
        if let Some(open) = self.projects.get_mut(&project)
            && let Some(file) = open.editor.find_mut(&path)
        {
            // A reload's cursor and scroll were saved off the buffer this one replaces; put them
            // back now so a background tab's refresh lands where the user left it rather than at
            // the top. Nothing to restore for a tab that was never reloaded.
            let restore = file.take_restore();
            // A reload carries a restore, so only the first arrival may choose the layout.
            if restore.is_none() {
                file.open_blank_in_source(&text);
            }
            file.attach(
                buffer.clone(),
                text,
                contents.truncated,
                contents.version,
                change,
            );
            file.read_only = read_only;
            file.pictured = pictured;
            attach_md_view(file, config, cx);
            if let Some((selection, scroll)) = restore {
                buffer.update(cx, |state, cx| {
                    state.set_selected_range(selection, cx);
                    state.set_scroll_offset(scroll, cx);
                });
            }
            // The goto lands last: a restore's `set_scroll_offset` would otherwise put the view
            // back where the tab was, leaving the caret on the asked-for line off screen — the
            // reason a search hit used to need a second click to be seen.
            if let Some(range) = goto {
                buffer.update(cx, |state, cx| state.set_selected_range(range, cx));
            }
        }
        // The bytes are here, so what this file's bookmarks now point at can be answered.
        self.mark_bookmarks(&tab_key(&path, Subject::File), cx);
        cx.notify();
    }

    /// A followed markdown file's fresh bytes, merged into the buffer the tab already has
    /// (`D208`) — no prompt, no rebuilt buffer. The caret keeps its line and column where the line
    /// survived, the scroll stays where it was, and the rows the other writer changed flash. What
    /// both sides changed keeps the user's words; the other side's are posted as threads by the
    /// host. A save the host refused for the move goes again now, and so does the annotation-mode
    /// autosave a merged edit is owed.
    fn merge_arrival(
        &mut self,
        project: ProjectId,
        path: &str,
        contents: FileContents,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.editor.find_mut(path))
        else {
            return;
        };
        // A file that stopped being whole text is no longer one a buffer can follow; the next
        // ordinary change re-reads it the old way.
        if contents.is_binary || contents.truncated {
            file.follow = false;
            file.resave = false;
            return;
        }
        let Some(buffer) = file.buffer().cloned() else {
            file.follow = false;
            return;
        };
        // A write of ours is in flight: its acknowledgement rebases the baseline, and merging now
        // would rebase it twice. Left for later — the watcher echoes our own write, and a followed
        // tab re-reads that echo, so whatever else moved the file is merged then; a write refused
        // for the move re-reads on its own (`AppState::file_failed`).
        if file.is_saving() {
            return;
        }
        let theirs = String::from_utf8_lossy(&contents.bytes).into_owned();
        let (ours, selection, scroll) = {
            let state = buffer.read(cx);
            (
                state.value().to_string(),
                state.selected_range(),
                state.scroll_offset(),
            )
        };
        let merge = file.merge_disk(theirs, contents.version, &ours);
        let resave = std::mem::take(&mut file.resave);
        let autosave = file.layout.is_annotation() && file.dirty();
        let md = file.md.clone();
        let key = file.key();
        if let Some(text) = &merge.text {
            let start = kubiq_proto::merge::map_offset(&ours, text, selection.start);
            let end = kubiq_proto::merge::map_offset(&ours, text, selection.end).max(start);
            buffer.update(cx, |state, cx| {
                state.set_value(text, window, cx);
                state.set_selected_range(start..end, cx);
                state.set_scroll_offset(scroll, cx);
            });
            // `set_value` raises no change event: the view is told to follow at once, and is
            // handed the other writer's spans to flash.
            if let Some(md) = md {
                let spans = merge.flash.clone();
                md.update(cx, |view, cx| {
                    view.resync(cx);
                    view.flash(&spans, cx);
                });
            }
        }
        if !merge.conflicts.is_empty() {
            self.report_disk_conflicts(project, path, merge.conflicts);
        }
        // A refused save goes again now; otherwise a tab in annotation mode still holding an
        // unsaved edit after the merge is owed its autosave, re-armed rather than fired, so a merge
        // landing mid-typing does not write half a word.
        if resave {
            self.save_quietly(project, &key, cx);
        } else if autosave {
            self.schedule_autosave(project, path, cx);
        }
        self.schedule_outline(cx);
        cx.notify();
    }

    /// Hand the host the passages a disk merge kept as the user's, with the other side's version
    /// of each, so they become threads (`D208`). Only for a file the annotation family can name.
    fn report_disk_conflicts(
        &mut self,
        project: ProjectId,
        path: &str,
        conflicts: Vec<kubiq_proto::merge::Conflict>,
    ) {
        self.bus.send(Message::DocMergeConflicts {
            doc: crate::state::plan::file_document(project, path),
            conflicts,
        });
    }

    /// Arm the annotation-mode autosave for one tab: a quiet [`AUTOSAVE_DEBOUNCE`] after the last
    /// keystroke, the buffer is written — so an agent reading the document reads what the user
    /// sees (`D208`). Only a tab in [`ViewLayout::Annotation`] that follows its file.
    pub(super) fn schedule_autosave(
        &mut self,
        project: ProjectId,
        path: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.editor.find_mut(path))
            .filter(|file| file.layout.is_annotation() && file.follows_disk())
        else {
            return;
        };
        let token = file.bump_autosave();
        let path = path.to_string();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTOSAVE_DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| {
                let current = this
                    .projects
                    .get(&project)
                    .and_then(|open| open.editor.open.iter().find(|file| file.path == path))
                    .is_some_and(|file| file.autosave_gen == token);
                if current {
                    this.save_quietly(project, &tab_key(&path, Subject::File), cx);
                }
            });
        })
        .detach();
    }

    /// Write a followed markdown tab without asking anything — the autosave, and the retry after a
    /// merge. Nothing is sent for a tab that is clean, already saving, or cannot be saved honestly;
    /// a write the host refuses for a move comes back through the merge (`AppState::file_failed`).
    fn save_quietly(&mut self, project: ProjectId, key: &str, cx: &mut Context<Self>) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let Some(at) = index_of_key(&open.editor, key) else {
            return;
        };
        let file = &mut open.editor.open[at];
        if !file.follows_disk()
            || !file.savable()
            || !file.dirty()
            || file.is_saving()
            || file.follow
        {
            return;
        }
        let Some(text) = file
            .buffer()
            .map(|buffer| buffer.read(cx).value().to_string())
        else {
            return;
        };
        let (path, expected) = (file.path.clone(), file.version());
        let bytes = file.file_bytes(text.clone());
        file.mark_saving(text);
        self.send_file_write(project, false, path, bytes, expected);
        cx.notify();
    }

    // ── The agents screen ───────────────────────────────────────────
    //
    // The arrangement is the interface's own: not one of these sends a message. What crosses the
    // bus from this screen is the one thing that is not about arrangement — what the user typed at
    // an agent, which `steer_column` sends. Every handler is guarded on the window holding a
    // project, because the screen is a view of one project's work.
}

/// Hang a markdown view over `file`'s buffer when it is a markdown file holding one and has none
/// yet. The view shares the buffer — never a copy — so a block commit is an edit to the tab, and
/// its link clicks come back to the window through [`AppState::follow_link`], resolved against
/// the file's own path.
pub(super) fn attach_md_view(
    file: &mut OpenFile,
    config: MdViewConfig,
    cx: &mut Context<AppState>,
) {
    if file.viewer != ViewerKind::Markdown || file.md.is_some() {
        return;
    }
    let Some(buffer) = file.buffer().cloned() else {
        return;
    };
    let config = MdViewConfig {
        reading: file.md_reading,
        ..config
    };
    let linked = file.layout == ViewLayout::Split;
    let view = cx.new(|cx| {
        let mut view = MdView::new(buffer, config, cx);
        view.set_linked(linked);
        view
    });
    let base = file.path.clone();
    // Links are the tab's; everything else is the annotation surface's while this view is the
    // open document's (`ViewLayout::Annotation`), and ignored otherwise.
    let events = cx.subscribe(
        &view,
        move |this, view, event: &MdViewEvent, cx| match event {
            MdViewEvent::LinkClicked(target) => this.follow_link(&base, target, cx),
            _ => this.document_md_event(&view, event, cx),
        },
    );
    file.set_md(view, events);
}

/// The bytes one tab writes, and the in-flight text its acknowledgement rebases against.
///
/// A body is not always a string: text sends its buffer, an unedited capture its raw bytes, an
/// annotated one its flatten. PNG only, in every image case. The in-flight text travels with a
/// text save so the acknowledgement rebases against what was actually written; an image save
/// carries none, and its `saved` just clears dirty.
fn save_payload(file: &OpenFile, cx: &App) -> (Option<Vec<u8>>, String) {
    match &file.body {
        FileBody::Bytes(raw) => (Some(raw.clone()), String::new()),
        FileBody::ImageEdit(edit) => (edit.flatten(), String::new()),
        FileBody::Text { .. } => match file
            .buffer()
            .map(|buffer| buffer.read(cx).value().to_string())
        {
            Some(text) => (Some(file.file_bytes(text.clone())), text),
            None => (None, String::new()),
        },
        _ => (None, String::new()),
    }
}

/// The suffixes a viewer claims as a whole: a number goes before them, not inside them.
const COMPOUND_SUFFIXES: [&str; 2] = [kubiq_db::pg::plan::doc::SUFFIX, kubiq_runbook::SUFFIX];

/// `name` numbered `n`: `a.dbml` → `a-2.dbml`, `x.pgplan.md` → `x-2.pgplan.md`, `a` → `a-2`.
fn numbered(name: &str, n: usize) -> String {
    let lower = name.to_ascii_lowercase();
    let cut = COMPOUND_SUFFIXES
        .iter()
        .find(|s| lower.len() > s.len() && lower.ends_with(*s))
        .map(|s| name.len() - s.len())
        .or_else(|| name.rfind('.'));
    match cut {
        Some(at) => format!("{}-{n}{}", &name[..at], &name[at..]),
        None => format!("{name}-{n}"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn untitled_names_keep_compound_suffixes() {
        assert_eq!(super::numbered("a.dbml", 2), "a-2.dbml");
        assert_eq!(super::numbered("x.pgplan.md", 2), "x-2.pgplan.md");
        assert_eq!(super::numbered("ops.runbook.md", 3), "ops-3.runbook.md");
        assert_eq!(super::numbered("a", 2), "a-2");
    }
}
