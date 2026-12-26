//! The source of one open space: its files, a code editor, and what is wrong with it.
//!
//! The text on the disk is the one that counts. A clean file follows it. A file with changes keeps
//! them, and a save that would lose what somebody else wrote asks first.

use std::collections::{BTreeMap, HashSet};

use crate::state::FileLanguage;
use crate::theme::{self, Family, Role};
use crate::ui::kit::{self, Status, StripItem, ToolStrip, ghost_button, mono};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    WeakEntity, Window, div, px, relative,
};
use gpui_component::highlighter::DiagnosticSeverity;
use gpui_component::input::{Editor, EditorState, InputEvent, RopeExt as _, TabSize};
use gpui_component::{Icon, IconName, Sizable as _};
use kubiq_proto::ids::ProjectId;
use kubiq_spaces::proto::{InstanceId, Level};
use kubiq_spaces::work::{
    self, FileInfo, Files, Kind, Problem, Report, Severity, TestReport, Text, WorkOp, WorkReply,
};

use crate::ui::spaces::code::{Code, SaveSource, ask, odd};
use crate::ui::spaces::hub::Hub;
use crate::ui::spaces::manifest::{ManifestForm, manifest_editor};
use crate::ui::spaces::metrics::bytes;
use crate::ui::spaces::results::{self, State, Tests};
use crate::ui::spaces::tone;
use crate::ui::spaces::view::{Phase, SpaceView};

/// The file that says what a space is.
pub const MANIFEST: &str = kubiq_spaces::manifest::FILE;

const TREE: f32 = 188.;
/// The problems take this much at most. The rest scrolls.
const PROBLEMS: f32 = 148.;

/// What follows when every file is saved.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum After {
    Stay,
    Restart,
    Close,
    /// Run the tests of the space.
    Test,
    /// Write the hashes of the libraries into the manifest.
    Pin,
    /// Ask for the version to publish.
    Publish,
}

/// One open file.
struct Doc {
    file: String,
    /// `None` until the text came.
    state: Option<Entity<EditorState>>,
    /// The text on the disk, as far as this editor knows, and its hash.
    saved: String,
    hash: String,
    dirty: bool,
    saving: bool,
    /// Why a save was refused, or why the file does not open.
    trouble: Option<Trouble>,
    /// Close the tab when the save is done.
    leaving: bool,
    _typed: Option<Subscription>,
}

enum Trouble {
    /// The disk has another text than the one that was read.
    Conflict(String),
    Failed(String),
}

pub struct SourceEditor {
    pub(super) hub: Entity<Hub>,
    code: WeakEntity<Code>,
    space: Entity<SpaceView>,
    instance: InstanceId,
    path: String,
    /// The project that the space runs under.
    project: Option<ProjectId>,
    files: Option<Files>,
    /// Why there is no list of files.
    broken: Option<String>,
    folded: HashSet<String>,
    tree: bool,
    docs: Vec<Doc>,
    front: Option<String>,
    report: Option<Report>,
    checking: bool,
    /// The problems are listed under their count.
    listed: bool,
    after: After,
    /// Where to go when the file has come.
    jump: Option<(String, u32, u32)>,
    /// What the space itself said on its last load.
    fault: Option<Problem>,
    loads: u32,
    /// The last run of the tests.
    pub(super) tests: Tests,
    /// `space.toml` is in view as a form, and not as text.
    as_form: bool,
    /// The form over `space.toml`, from the first time that it is in view.
    pub(super) form: Option<Entity<ManifestForm>>,
}

/// The component library colours only the types of a `.tsx` file, because its query lacks what JavaScript has.
/// The one of `.ts` has it, and the two grammars differ in the tags alone.
pub fn colour_tsx() {
    const TAGS: &str = r#"
(jsx_opening_element name: (identifier) @tag)
(jsx_closing_element name: (identifier) @tag)
(jsx_self_closing_element name: (identifier) @tag)
(jsx_attribute (property_identifier) @attribute)
"#;
    let all = gpui_component::highlighter::LanguageRegistry::singleton();
    if let (Some(mut tsx), Some(ts)) = (all.language("tsx"), all.language("typescript"))
        && !tsx.highlights.ends_with(TAGS)
    {
        tsx.highlights = format!("{}{TAGS}", ts.highlights).into();
        all.register("tsx", &tsx);
    }
}

/// The first place such as `src/main.ts:12:5` in a text of the host.
pub fn place_in(text: &str) -> Option<(String, u32, u32)> {
    let edge = |c: char| c.is_whitespace() || "()`'\",".contains(c);
    text.split(edge).find_map(|word| {
        let word = word.trim_end_matches(':');
        let mut parts = word.rsplitn(3, ':');
        let (col, line) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
        let file = parts.next()?;
        let known = file.contains('.') && !file.contains("://") && !file.starts_with('/');
        (known && line > 0).then(|| (file.to_string(), line, col))
    })
}

/// The rows of the tree: what no folded folder holds, with its depth.
fn rows<'a>(files: &'a [FileInfo], folded: &HashSet<String>) -> Vec<(&'a FileInfo, usize)> {
    let hidden = |path: &str| {
        path.match_indices('/')
            .any(|(at, _)| folded.contains(&path[..at]))
    };
    files
        .iter()
        .filter(|f| !hidden(&f.path))
        .map(|f| (f, f.path.matches('/').count()))
        .collect()
}

fn leaf(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `n` things, in words.
fn count(n: usize, one: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {one}s"),
    }
}

impl SourceEditor {
    pub fn new(
        hub: Entity<Hub>,
        code: WeakEntity<Code>,
        space: Entity<SpaceView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (instance, path, project) = {
            let s = space.read(cx);
            (s.instance, s.path.clone(), s.project)
        };
        cx.observe(&space, |this, _, cx| this.heed(cx)).detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.refresh(cx);
            }
        })
        .detach();
        let loads = space.read(cx).loads;
        let mut this = SourceEditor {
            hub,
            code,
            space,
            instance,
            path,
            project,
            files: None,
            broken: None,
            folded: HashSet::new(),
            tree: true,
            docs: Vec::new(),
            front: None,
            report: None,
            checking: false,
            listed: true,
            after: After::Stay,
            jump: None,
            fault: None,
            loads,
            tests: Tests::default(),
            as_form: false,
            form: None,
        };
        this.list(cx);
        this.check(cx);
        this.heed(cx);
        this
    }

    fn ask(
        &mut self,
        op: WorkOp,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<WorkReply, String>, &mut Window, &mut Context<Self>)
        + 'static,
    ) {
        ask(&self.hub.clone(), self.project, op, cx, then);
    }

    /// Hear what the space says about its load.
    fn heed(&mut self, cx: &mut Context<Self>) {
        let s = self.space.read(cx);
        let why = match (&s.load_error, &s.phase) {
            (Some(why), _) | (None, Phase::Crashed(why)) => Some(why.clone()),
            _ => None,
        };
        let loads = s.loads;
        let fault = why.map(|text| {
            // A run says in its console where it stopped, and in the reason only why.
            let last = s.console.iter().rev().find(|l| l.level == Level::Error);
            let more = last.into_iter().flat_map(|l| [&l.origin, &l.stack]);
            let place = place_in(&text)
                .or_else(|| more.flatten().find_map(|t| place_in(t)))
                .unwrap_or_default();
            Problem {
                level: Severity::Error,
                file: place.0,
                line: place.1,
                col: place.2,
                text,
            }
        });
        if fault != self.fault {
            self.fault = fault;
            cx.notify();
        }
        if std::mem::replace(&mut self.loads, loads) != loads {
            self.refresh(cx);
            self.check(cx);
        }
    }

    fn list(&mut self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        self.ask(WorkOp::Files { path }, cx, |this, result, _, cx| {
            match result {
                Ok(WorkReply::Files(files)) => {
                    if this.docs.is_empty() && this.front.is_none() {
                        let first = files.entry.clone().or_else(|| {
                            files.files.iter().find(|f| f.text).map(|f| f.path.clone())
                        });
                        if let Some(first) = first {
                            this.open(first, cx);
                        }
                    }
                    (this.files, this.broken) = (Some(files), None);
                }
                Ok(_) => this.broken = Some(odd()),
                Err(why) => this.broken = Some(why),
            }
            cx.notify();
        });
    }

    fn editable(&self) -> bool {
        self.files.as_ref().is_some_and(|f| f.editable)
    }

    fn doc(&mut self, file: &str) -> Option<&mut Doc> {
        self.docs.iter_mut().find(|d| d.file == file)
    }

    /// Bring a file to the front.
    pub fn open(&mut self, file: String, cx: &mut Context<Self>) {
        self.front = Some(file.clone());
        if self.doc(&file).is_none() {
            self.docs.push(Doc {
                file: file.clone(),
                state: None,
                saved: String::new(),
                hash: String::new(),
                dirty: false,
                saving: false,
                trouble: None,
                leaving: false,
                _typed: None,
            });
        }
        self.read(file, cx);
        cx.notify();
    }

    /// Read a file again. A clean one takes what is on the disk.
    fn read(&mut self, file: String, cx: &mut Context<Self>) {
        let (path, name) = (self.path.clone(), file.clone());
        self.ask(
            WorkOp::Read { path, file },
            cx,
            move |this, result, window, cx| {
                let result = match result {
                    Ok(WorkReply::Text(text)) => Ok(text),
                    Ok(_) => Err(odd()),
                    Err(why) => Err(why),
                };
                this.came(&name, result, window, cx);
            },
        );
    }

    fn came(
        &mut self,
        file: &str,
        result: Result<Text, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editable = self.editable();
        let Some(doc) = self.doc(file) else { return };
        match (result, &doc.state) {
            (Err(why), None) => doc.trouble = Some(Trouble::Failed(why)),
            // The text stays, so that a file that somebody deleted can be written again.
            (Err(why), Some(_)) => doc.trouble = Some(Trouble::Conflict(why)),
            (Ok(_), Some(_)) if doc.dirty || doc.saving => {}
            (Ok(text), Some(state)) => {
                doc.trouble = None;
                if text.hash != doc.hash {
                    let state = state.clone();
                    (doc.saved, doc.hash) = (text.text.clone(), text.hash);
                    put(&state, text.text, window, cx);
                    self.check(cx);
                }
            }
            (Ok(text), None) => {
                let language = crate::ui::editor::highlighter_language(FileLanguage::of(file));
                let start = text.text.clone();
                let state = cx.new(|cx| {
                    let mut state = EditorState::new(window, cx)
                        .language(language)
                        .line_number(true)
                        .folding(true)
                        .show_whitespaces(false)
                        .soft_wrap(false)
                        .tab_size(TabSize {
                            tab_size: 2,
                            ..Default::default()
                        })
                        .default_value(start);
                    state.set_readonly(!editable, cx);
                    state
                });
                let name = file.to_string();
                let typed = cx.subscribe(&state, move |this, _, event, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.typed(&name, cx);
                    }
                });
                (doc.saved, doc.hash) = (text.text, text.hash);
                (doc.state, doc.trouble, doc._typed) = (Some(state), None, Some(typed));
            }
        }
        self.mark(cx);
        self.land(window, cx);
        cx.notify();
    }

    /// The text of an open file, with the changes that are not saved. `None` until it came.
    pub fn text(&self, file: &str, cx: &App) -> Option<String> {
        let doc = self.docs.iter().find(|d| d.file == file)?;
        Some(doc.state.as_ref()?.read(cx).value().to_string())
    }

    /// Put another text into an open file. The file is then not saved, as after typing. It does
    /// nothing for a file that is not open and for a package.
    pub fn set_text(
        &mut self,
        file: &str,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editable = self.editable();
        let state = self.doc(file).and_then(|d| d.state.clone());
        if let Some(state) = state.filter(|_| editable) {
            // The user can undo it, as after typing. `put` starts a new history.
            state.update(cx, |state, cx| {
                let (at, scroll) = (state.selected_range(), state.scroll_offset());
                state.replace_all(text, window, cx);
                let end = state.text().len();
                state.set_selected_range(at.start.min(end)..at.end.min(end), cx);
                state.set_scroll_offset(scroll, cx);
            });
            self.typed(file, cx);
            cx.notify();
        }
    }

    /// The text of `space.toml` in the editor.
    pub fn manifest_text(&self, cx: &App) -> Option<String> {
        self.text(MANIFEST, cx)
    }

    /// What the form writes: another text of `space.toml`, not saved yet.
    pub fn set_manifest_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.set_text(MANIFEST, text, window, cx);
    }

    /// Show `space.toml` as a form, or as text.
    pub fn show_form(&mut self, form: bool, cx: &mut Context<Self>) {
        self.as_form = form;
        cx.notify();
    }

    /// What the last run of the tests said.
    pub fn test_report(&self) -> Option<&TestReport> {
        match &self.tests.state {
            State::Done(report) => Some(report),
            _ => None,
        }
    }

    /// Is this space a folder that the editor may write into?
    pub fn is_editable(&self) -> bool {
        self.editable()
    }

    fn typed(&mut self, file: &str, cx: &mut Context<Self>) {
        if let Some(doc) = self.doc(file)
            && let Some(state) = &doc.state
        {
            let dirty = state.read(cx).value().as_ref() != doc.saved.as_str();
            if doc.dirty != dirty {
                doc.dirty = dirty;
                self.count_unsaved(cx);
                cx.notify();
            }
        }
    }

    fn count_unsaved(&mut self, cx: &mut Context<Self>) {
        let unsaved = self.docs.iter().filter(|d| d.dirty).count();
        let instance = self.instance;
        self.hub
            .update(cx, |hub, cx| hub.set_unsaved(instance, unsaved, cx));
    }

    /// Go to a place of a file, now or when it has come.
    pub(super) fn go(
        &mut self,
        file: String,
        line: u32,
        col: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.jump = Some((file.clone(), line, col));
        match self.doc(&file).is_some_and(|d| d.state.is_some()) {
            true => {
                self.front = Some(file);
                self.land(window, cx);
                cx.notify();
            }
            false => self.open(file, cx),
        }
    }

    fn land(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((file, line, col)) = self.jump.take() else {
            return;
        };
        match self
            .doc(&file)
            .map(|d| (d.state.clone(), d.trouble.is_some()))
        {
            Some((Some(state), _)) => state.update(cx, |state, cx| {
                let at = gpui_component::input::Position::new(
                    line.saturating_sub(1),
                    col.saturating_sub(1),
                );
                state.set_cursor_position(at, window, cx);
            }),
            // Another file came first.
            Some((None, false)) => self.jump = Some((file, line, col)),
            _ => {}
        }
    }

    /// The disk may have changed: read the list and the open files again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.list(cx);
        let files: Vec<String> = self.docs.iter().map(|d| d.file.clone()).collect();
        for file in files {
            self.read(file, cx);
        }
    }

    pub fn check(&mut self, cx: &mut Context<Self>) {
        self.checking = true;
        let path = self.path.clone();
        self.ask(WorkOp::Check { path }, cx, |this, result, _, cx| {
            this.checking = false;
            match result {
                Ok(WorkReply::Checked(report)) => this.report = Some(report),
                Ok(_) => this.broken = Some(odd()),
                Err(why) => this.broken = Some(why),
            }
            this.mark(cx);
            cx.notify();
        });
        cx.notify();
    }

    /// Put the problems into the text of the files that are open.
    fn mark(&mut self, cx: &mut Context<Self>) {
        let problems = self.report.as_ref().map_or(&[][..], |r| &r.problems);
        for doc in &self.docs {
            let Some(state) = &doc.state else { continue };
            state.update(cx, |state, cx| {
                let text = state.text().clone();
                let Some(set) = state.diagnostics_mut() else {
                    return;
                };
                set.reset(&text);
                for p in problems.iter().filter(|p| p.file == doc.file && p.line > 0) {
                    let from =
                        gpui_component::input::Position::new(p.line - 1, p.col.saturating_sub(1));
                    if p.line as usize > text.lines_len() {
                        continue;
                    }
                    let start = text.position_to_offset(&from);
                    let word = text
                        .slice(start..)
                        .chars()
                        .take_while(|c| c.is_alphanumeric());
                    let mut to = from;
                    to.character += word.count().max(1) as u32;
                    let severity = match p.level {
                        Severity::Error => DiagnosticSeverity::Error,
                        Severity::Warning => DiagnosticSeverity::Warning,
                    };
                    let mark =
                        gpui_component::highlighter::Diagnostic::new(from..to, p.text.clone());
                    set.push(mark.with_severity(severity));
                }
                cx.notify();
            });
        }
    }

    fn save(&mut self, file: &str, cx: &mut Context<Self>) {
        let path = self.path.clone();
        let Some(doc) = self.doc(file) else { return };
        let Some(state) = doc.state.clone().filter(|_| doc.dirty && !doc.saving) else {
            return;
        };
        let text = state.read(cx).value().to_string();
        let (name, sent) = (file.to_string(), text.clone());
        (doc.saving, doc.trouble) = (true, None);
        // No hash: the file is gone from the disk, and the user said to write it again.
        let hash = Some(doc.hash.clone()).filter(|h| !h.is_empty());
        let op = WorkOp::Write {
            path,
            file: file.to_string(),
            text,
            hash,
        };
        self.ask(op, cx, move |this, result, _, cx| {
            this.wrote(&name, sent, result, cx)
        });
        cx.notify();
    }

    fn wrote(
        &mut self,
        file: &str,
        sent: String,
        result: Result<WorkReply, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.doc(file) else { return };
        doc.saving = false;
        let now = doc.state.as_ref().map(|s| s.read(cx).value().to_string());
        let mut done = false;
        match result {
            Ok(WorkReply::Written { hash }) => {
                // The user may have typed on while the file was written.
                doc.dirty = now.as_deref() != Some(sent.as_str());
                (doc.saved, doc.hash) = (sent, hash);
                done = true;
            }
            Ok(_) => doc.trouble = Some(Trouble::Failed(odd())),
            Err(why) if work::is_conflict(&why) => doc.trouble = Some(Trouble::Conflict(why)),
            Err(why) => doc.trouble = Some(Trouble::Failed(why)),
        }
        let leaves = std::mem::take(&mut doc.leaving) && !doc.dirty;
        if leaves {
            self.leave(file, cx);
        }
        self.count_unsaved(cx);
        if done {
            self.list(cx);
            self.check(cx);
        }
        self.settle(cx);
        cx.notify();
    }

    /// Save everything, and then do what was asked.
    pub fn save_all(&mut self, after: After, _: &mut Window, cx: &mut Context<Self>) {
        self.after = after;
        let dirty = self.docs.iter().filter(|d| d.dirty);
        for file in dirty.map(|d| d.file.clone()).collect::<Vec<_>>() {
            self.save(&file, cx);
        }
        self.settle(cx);
    }

    fn settle(&mut self, cx: &mut Context<Self>) {
        if self.docs.iter().any(|d| d.saving) {
            return;
        }
        let after = std::mem::replace(&mut self.after, After::Stay);
        let (instance, dirty) = (self.instance, self.docs.iter().any(|d| d.dirty));
        match after {
            After::Stay => {}
            _ if dirty => {
                let _ = self.code.update(cx, |code, cx| {
                    code.fail(
                        "Not every file was saved, so the space stays as it is.".into(),
                        cx,
                    )
                });
            }
            After::Restart => self.hub.update(cx, |hub, cx| hub.restart(instance, cx)),
            After::Test => self.run_tests(cx),
            After::Pin => self.pin(cx),
            After::Publish => {
                let (path, project) = (self.path.clone(), self.project);
                let _ = self
                    .code
                    .update(cx, |code, cx| code.ask_publish(path, project, cx));
            }
            After::Close => self.hub.update(cx, |hub, cx| hub.close_now(instance, cx)),
        }
    }

    /// Save a file, and close its tab when that worked.
    pub fn save_and_leave(&mut self, file: &str, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(doc) = self.doc(file) {
            doc.leaving = true;
        }
        self.save(file, cx);
    }

    /// Close a tab, with the changes that it has.
    pub fn leave(&mut self, file: &str, cx: &mut Context<Self>) {
        let Some(at) = self.docs.iter().position(|d| d.file == file) else {
            return;
        };
        self.docs.remove(at);
        if self.front.as_deref() == Some(file) {
            let next = self.docs.get(at.min(self.docs.len().saturating_sub(1)));
            self.front = next.map(|d| d.file.clone());
        }
        self.count_unsaved(cx);
        cx.notify();
    }

    fn close_tab(&mut self, file: String, window: &mut Window, cx: &mut Context<Self>) {
        match self.doc(&file).is_some_and(|d| d.dirty) {
            true => {
                let instance = self.instance;
                let _ = self
                    .code
                    .update(cx, |code, cx| code.ask_leave(instance, file, window, cx));
            }
            false => self.leave(&file, cx),
        }
    }

    /// The two answers to a conflict. `mine` writes the text of the editor over the one on the disk.
    fn resolve(&mut self, file: String, mine: bool, cx: &mut Context<Self>) {
        let (path, name) = (self.path.clone(), file.clone());
        self.ask(
            WorkOp::Read { path, file },
            cx,
            move |this, result, window, cx| {
                let Some(doc) = this.doc(&name) else { return };
                let text = match result {
                    Ok(WorkReply::Text(text)) => Some(text),
                    _ => None,
                };
                match (mine, text) {
                    (true, text) => {
                        // What the disk has now is what the user saw and gave up.
                        doc.hash = text.map(|t| t.hash).unwrap_or_default();
                        doc.dirty = true;
                        this.count_unsaved(cx);
                        this.save(&name, cx);
                    }
                    (false, Some(text)) => {
                        let state = doc.state.clone();
                        (doc.saved, doc.hash) = (text.text.clone(), text.hash);
                        (doc.dirty, doc.trouble) = (false, None);
                        if let Some(state) = state {
                            put(&state, text.text, window, cx);
                        }
                        this.count_unsaved(cx);
                        this.check(cx);
                    }
                    (false, None) => this.leave(&name, cx),
                }
                cx.notify();
            },
        );
    }

    /// Make an empty file and open it.
    pub fn create(&mut self, file: String, _: &mut Window, cx: &mut Context<Self>) {
        let (path, name) = (self.path.clone(), file.trim_start_matches("./").to_string());
        let op = WorkOp::Write {
            path,
            file: name.clone(),
            text: String::new(),
            hash: None,
        };
        self.ask(op, cx, move |this, result, _, cx| {
            let made = result.map(|_| ());
            if made.is_ok() {
                this.list(cx);
                this.jump = Some((name.clone(), 1, 1));
                this.open(name, cx);
            }
            let _ = this.code.update(cx, |code, cx| code.made(made, cx));
        });
    }

    /// Give a file another path, and keep it in front.
    pub fn rename(&mut self, file: String, to: String, cx: &mut Context<Self>) {
        let to = to.trim_start_matches("./").to_string();
        let op = WorkOp::Rename {
            path: self.path.clone(),
            file: file.clone(),
            to: to.clone(),
        };
        self.ask(op, cx, move |this, result, _, cx| {
            let done = result.map(|_| ());
            if done.is_ok() {
                this.leave(&file, cx);
                this.open(to, cx);
                this.list(cx);
                this.check(cx);
            }
            let _ = this.code.update(cx, |code, cx| code.made(done, cx));
        });
    }

    /// Delete a file from the disk. The user said yes.
    pub fn delete(&mut self, file: String, cx: &mut Context<Self>) {
        let op = WorkOp::Delete {
            path: self.path.clone(),
            file: file.clone(),
        };
        self.ask(op, cx, move |this, result, _, cx| match result {
            Ok(_) => {
                this.leave(&file, cx);
                this.list(cx);
                this.check(cx);
            }
            Err(why) => this.say_failed(format!("`{file}` was not deleted: {why}"), cx),
        });
    }

    /// Run every test. An answer may take a minute for each, and the editor works meanwhile.
    pub fn run_tests(&mut self, cx: &mut Context<Self>) {
        if self.tests.runs() {
            return;
        }
        self.tests.set(State::Running);
        let op = WorkOp::Test {
            path: self.path.clone(),
            file: None,
        };
        self.ask(op, cx, |this, result, _, cx| {
            this.tests.set(match result {
                Ok(WorkReply::Tested(report)) => State::Done(report),
                Ok(_) => State::Failed(odd()),
                Err(why) => State::Failed(why),
            });
            cx.notify();
        });
        cx.notify();
    }

    fn pin(&mut self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        self.ask(
            WorkOp::PinLibs { path },
            cx,
            |this, result, _, cx| match result {
                Ok(_) => {
                    this.refresh(cx);
                    this.check(cx);
                    let done = "The manifest has the hash of each library.";
                    let _ = this.code.update(cx, |code, cx| code.say(done.into(), cx));
                }
                Err(why) => this.say_failed(format!("The libraries are not pinned: {why}"), cx),
            },
        );
    }

    fn say_failed(&self, why: String, cx: &mut Context<Self>) {
        let _ = self.code.update(cx, |code, cx| code.fail(why, cx));
    }

    /// Every problem: those of the check, then what the space said and the check did not.
    fn problems(&self) -> Vec<Problem> {
        let report = self.report.as_ref();
        let mut all = report.map(|r| r.problems.clone()).unwrap_or_default();
        if let Some(fault) = &self.fault
            && !all.iter().any(|p| {
                p.level == Severity::Error && (p.file == fault.file || fault.text.contains(&p.text))
            })
        {
            all.insert(0, fault.clone());
        }
        all
    }
}

/// Replace the text of an editor, and keep the place of the cursor and of the page.
fn put(
    state: &Entity<EditorState>,
    text: String,
    window: &mut Window,
    cx: &mut Context<SourceEditor>,
) {
    state.update(cx, |state, cx| {
        let (at, scroll) = (state.selected_range(), state.scroll_offset());
        state.set_value(text, window, cx);
        let end = state.text().len();
        state.set_selected_range(at.start.min(end)..at.end.min(end), cx);
        state.set_scroll_offset(scroll, cx);
    });
}

impl Render for SourceEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let manifest = self.front.as_deref() == Some(MANIFEST) && self.manifest_text(cx).is_some();
        let form = (manifest && self.as_form).then(|| manifest_editor(self, window, cx));
        let doc = self
            .docs
            .iter()
            .find(|d| Some(&d.file) == self.front.as_ref());
        let body = match doc {
            _ if form.is_some() => div().size_full().children(form).into_any_element(),
            Some(Doc {
                state: Some(state), ..
            }) => Editor::new(state)
                .h(relative(1.))
                .p_0()
                .border_0()
                .text_size(theme::font(Family::Content, Role::Body))
                .into_any_element(),
            Some(Doc {
                trouble: Some(Trouble::Failed(why) | Trouble::Conflict(why)),
                ..
            }) => quiet(why.clone()),
            Some(_) => kit::loading("source-loading", None).into_any_element(),
            None => quiet(match (&self.broken, &self.files) {
                (Some(why), _) => why.clone(),
                (None, Some(_)) => "Choose a file.".into(),
                (None, None) => String::new(),
            }),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::app_bg())
            .key_context("SpaceCode")
            .on_action(cx.listener(|this, _: &SaveSource, _, cx| {
                if let Some(file) = this.front.clone() {
                    this.save(&file, cx);
                }
            }))
            .child(toolbar(self, cx))
            .children(kind_note(self, cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .when(self.tree, |this| this.child(tree(self, cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .child(tabs(self, cx))
                            .children(manifest.then(|| views(self, cx)))
                            .children(doc.and_then(|d| trouble(d, cx)))
                            .child(div().flex_1().min_h(px(0.)).child(body)),
                    ),
            )
            .children(results::panel(self, cx))
            .child(strip(self, cx))
    }
}

fn quiet(text: String) -> AnyElement {
    div()
        .p_4()
        .text_size(theme::font(Family::Chrome, Role::Body))
        .text_color(theme::text_muted())
        .child(text)
        .into_any_element()
}

fn toolbar(this: &SourceEditor, cx: &mut Context<SourceEditor>) -> AnyElement {
    let editable = this.editable();
    let dirty = this.docs.iter().any(|d| d.dirty);
    let front = this
        .docs
        .iter()
        .find(|d| Some(&d.file) == this.front.as_ref());
    let unsaved = front.is_some_and(|d| d.dirty);
    // The manifest keeps its name, and a file with changes is saved first.
    let moves = front.filter(|d| d.file != MANIFEST);
    let movable = editable && !unsaved && moves.is_some();
    let still = match (editable, moves.is_some()) {
        (false, _) => "A package is read-only",
        (_, false) => "The manifest keeps its name and its place",
        _ => "Save the file first",
    };
    let act = |f: fn(&mut Code, &mut SourceEditor, &mut Window, &mut Context<Code>)| {
        cx.listener(
            move |this: &mut SourceEditor, _: &gpui::ClickEvent, window, cx| {
                if let Some(code) = this.code.upgrade() {
                    code.update(cx, |code, cx| f(code, this, window, cx));
                }
            },
        )
    };
    let icon = |name: &str| tone::icon(name).unwrap_or_else(|| Icon::new(IconName::File));
    let tip = |yes: bool, tip: &'static str, no: &'static str| if yes { tip } else { no };
    let runs = this.tests.runs();
    let read_only = "A package is read-only";
    let mut strip = ToolStrip::new("space-source")
        .gap(2.)
        .item(StripItem::button(
            "source-tree",
            IconName::PanelLeft,
            "Files",
            this.tree,
            cx.listener(|this, _, _, cx| {
                this.tree = !this.tree;
                cx.notify();
            }),
        ))
        .item(
            StripItem::button(
                "source-save",
                icon("save"),
                match (unsaved, editable) {
                    (true, _) => "Save",
                    (false, true) => "Nothing to save",
                    (false, false) => read_only,
                },
                false,
                cx.listener(|this, _, _, cx| {
                    if let Some(file) = this.front.clone() {
                        this.save(&file, cx);
                    }
                }),
            )
            .label("Save")
            .enabled(unsaved),
        )
        .item(StripItem::rule())
        .item(StripItem::button(
            "source-check",
            icon("list-checks"),
            "Check",
            false,
            cx.listener(|this, _, _, cx| this.check(cx)),
        ))
        .item(
            StripItem::button(
                "source-test",
                icon("flask-conical"),
                match (runs, dirty) {
                    (true, _) => "The tests run",
                    (false, true) => "Save and run tests",
                    (false, false) => "Run tests",
                },
                false,
                cx.listener(|this, _, window, cx| this.save_all(After::Test, window, cx)),
            )
            .enabled(!runs),
        )
        .item(StripItem::button(
            "source-restart",
            IconName::RotateCw,
            if dirty { "Save and restart" } else { "Restart" },
            false,
            cx.listener(|this, _, window, cx| this.save_all(After::Restart, window, cx)),
        ))
        .item(StripItem::rule());
    if editable {
        strip = strip
            .item(StripItem::button(
                "source-agent",
                IconName::Bot,
                "Ask an agent\u{2026}",
                false,
                act(|code, this, _, cx| {
                    code.ask_agent(this.space.read(cx).name(), this.path.clone(), cx)
                }),
            ))
            .item(StripItem::button(
                "source-new",
                icon("file-plus"),
                "New file\u{2026}",
                false,
                act(|code, this, window, cx| {
                    let front = this.front.as_deref().unwrap_or("src/main.ts");
                    let folder = front.rfind('/').map_or("", |at| &front[..=at]);
                    code.ask_file(this.instance, folder, window, cx)
                }),
            ))
            .item(
                StripItem::button(
                    "source-rename",
                    icon("pencil"),
                    tip(movable, "Rename the file\u{2026}", still),
                    false,
                    act(|code, this, window, cx| {
                        if let Some(file) = this.front.clone() {
                            code.ask_rename(this.instance, file, window, cx)
                        }
                    }),
                )
                .label("Rename the file\u{2026}")
                .enabled(movable),
            )
            .item(
                StripItem::button(
                    "source-delete",
                    IconName::Delete,
                    tip(movable, "Delete the file\u{2026}", still),
                    false,
                    act(|code, this, window, cx| {
                        if let Some(file) = this.front.clone() {
                            code.ask_delete(this.instance, file, window, cx)
                        }
                    }),
                )
                .label("Delete the file\u{2026}")
                .enabled(movable),
            )
            .item(StripItem::rule())
            .item(StripItem::button(
                "source-pin",
                icon("pin"),
                if dirty {
                    "Save and pin the libraries"
                } else {
                    "Pin libraries"
                },
                false,
                cx.listener(|this, _, window, cx| this.save_all(After::Pin, window, cx)),
            ));
    }
    strip = strip.item(StripItem::button(
        "source-clone",
        icon("copy-plus"),
        "Clone the space\u{2026}",
        false,
        act(|code, this, window, cx| {
            let name = this.space.read(cx).name();
            code.ask_clone(this.path.clone(), this.project, &name, window, cx)
        }),
    ));
    if editable {
        strip = strip.item(StripItem::button(
            "source-publish",
            icon("package"),
            if dirty {
                "Save and publish\u{2026}"
            } else {
                "Publish\u{2026}"
            },
            false,
            cx.listener(|this, _, window, cx| this.save_all(After::Publish, window, cx)),
        ));
    }
    div()
        .h(px(34.))
        .flex_none()
        .px_1()
        .flex()
        .items_center()
        .bg(theme::pane_bg())
        .border_b_1()
        .border_color(theme::border())
        .child(strip)
        .into_any_element()
}

/// The two views of `space.toml`, over the one that is in front.
fn views(this: &SourceEditor, cx: &mut Context<SourceEditor>) -> AnyElement {
    let editor = cx.weak_entity();
    div()
        .flex_none()
        .px_2()
        .py_1()
        .border_b_1()
        .border_color(theme::border())
        .child(kit::choice_group(
            "source-manifest-view",
            &[
                ("Form", Some("Edit the manifest as a form")),
                ("Text", Some("Edit the text of `space.toml`")),
            ],
            usize::from(!this.as_form),
            true,
            move |ix, _, cx| {
                let _ = editor.update(cx, |this, cx| {
                    this.show_form(ix == 0, cx);
                });
            },
        ))
        .into_any_element()
}

/// Where the source is, when a change of it needs a thought first.
fn kind_note(this: &SourceEditor, cx: &mut Context<SourceEditor>) -> Option<AnyElement> {
    let (text, button) = match this.files.as_ref()?.kind {
        Kind::Example => ("A built-in example is read-only.", "Clone to edit"),
        Kind::Package => ("A package is read-only.", "Clone to edit"),
        _ => return None,
    };
    Some(
        div()
            .flex_none()
            .pl_3()
            .pr_1()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(theme::font(Family::Chrome, Role::Meta))
                    .text_color(theme::text_muted())
                    .child(text),
            )
            .child(ghost_button(
                "source-kind-clone",
                None,
                button,
                cx.listener(|this, _, window, cx| {
                    let (path, name) = (this.path.clone(), this.space.read(cx).name());
                    let project = this.project;
                    let _ = this.code.update(cx, |code, cx| {
                        code.ask_clone(path, project, &name, window, cx)
                    });
                }),
            ))
            .into_any_element(),
    )
}

fn tree(this: &SourceEditor, cx: &mut Context<SourceEditor>) -> AnyElement {
    let size = f32::from(theme::font(Family::Content, Role::Dense));
    let files = this.files.as_ref().map_or(&[][..], |f| &f.files);
    let mut worst: BTreeMap<String, Severity> = BTreeMap::new();
    for p in this.problems() {
        if p.level == Severity::Error || !worst.contains_key(&p.file) {
            worst.insert(p.file, p.level);
        }
    }
    let lines = rows(files, &this.folded).into_iter().map(|(f, depth)| {
        let (path, dir, text) = (f.path.clone(), f.dir, f.text);
        let expanded = !this.folded.contains(&path);
        let ink = match worst.get(&path) {
            Some(Severity::Error) => theme::danger(),
            Some(Severity::Warning) => theme::warning(),
            None if !dir && !text => theme::text_faint(),
            None => theme::text(),
        };
        let tip = match (dir, text) {
            (true, _) => path.clone(),
            (false, true) => format!("{path}, {}", bytes(f.size)),
            (false, false) => format!("{path}, {}. The editor does not open it.", bytes(f.size)),
        };
        let dirty = this.docs.iter().any(|d| d.file == path && d.dirty);
        let id = SharedString::from(format!("source-row-{path}"));
        kit::file_row(
            id,
            depth,
            this.front.as_ref() == Some(&path),
            false,
            false,
            size,
        )
        .child(match dir {
            true => {
                let folder = path.clone();
                kit::twisty(
                    SharedString::from(format!("source-twisty-{path}")),
                    expanded,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.fold(&folder, cx);
                    }),
                )
                .into_any_element()
            }
            false => div().w(px(16.)).flex_none().into_any_element(),
        })
        .child(kit::kind_icon(dir, theme::text_muted()))
        .child(
            kit::elided_with(
                SharedString::from(format!("source-name-{path}")),
                leaf(&path).to_string(),
                tip,
                ink,
                px(size),
            )
            .flex_1()
            .min_w(px(0.)),
        )
        .when(dirty, |row| row.child(dot()))
        .on_click(cx.listener(move |this, _, _, cx| match (dir, text) {
            (true, _) => this.fold(&path, cx),
            (false, true) => this.open(path.clone(), cx),
            (false, false) => {}
        }))
    });
    let lines: Vec<AnyElement> = lines.map(|l| l.into_any_element()).collect();
    let more = this.files.as_ref().is_some_and(|f| f.more);
    crate::ui::kit::scroll_area(
        div()
            .id("source-files")
            .w(px(TREE))
            .flex_none()
            .h_full()
            .py_1()
            .overflow_y_scroll()
            .bg(theme::pane_bg())
            .border_r_1()
            .border_color(theme::border())
            .children(lines)
            .when(more, |this| {
                this.child(quiet("There are more files than this list holds.".into()))
            }),
    )
    .into_any_element()
}

/// The mark of a change that is not saved.
pub fn dot() -> impl IntoElement {
    div()
        .size(px(7.))
        .flex_none()
        .rounded_full()
        .bg(theme::warning())
}

impl SourceEditor {
    fn fold(&mut self, folder: &str, cx: &mut Context<Self>) {
        if !self.folded.remove(folder) {
            self.folded.insert(folder.to_string());
        }
        cx.notify();
    }
}

fn tabs(this: &SourceEditor, cx: &mut Context<SourceEditor>) -> AnyElement {
    let tabs = this.docs.iter().map(|doc| {
        let front = Some(&doc.file) == this.front.as_ref();
        let (file, closing) = (doc.file.clone(), doc.file.clone());
        div()
            .id(SharedString::from(format!("source-tab-{file}")))
            .h_full()
            .pl_3()
            .pr_1()
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .border_b_2()
            .border_color(match front {
                true => theme::accent(),
                false => theme::transparent(),
            })
            .when(front, |this| this.bg(theme::app_bg()))
            .cursor_pointer()
            .child(
                div()
                    .text_size(theme::font(Family::Chrome, Role::Body))
                    .text_color(if front {
                        theme::text()
                    } else {
                        theme::text_muted()
                    })
                    .child(leaf(&file).to_string()),
            )
            .when(doc.dirty, |this| this.child(dot()))
            .child(
                div()
                    .id(SharedString::from(format!("source-close-{file}")))
                    .size(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|this| this.bg(theme::hover()))
                    .child(
                        Icon::new(IconName::Close)
                            .with_size(theme::icon_sm())
                            .text_color(theme::text_faint()),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_tab(closing.clone(), window, cx);
                    })),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.open(file.clone(), cx)))
    });
    div()
        .id("source-tabs")
        .h(px(28.))
        .flex_none()
        .flex()
        .items_center()
        .overflow_x_scroll()
        .bg(theme::pane_bg())
        .border_b_1()
        .border_color(theme::border())
        .children(tabs.map(|t| t.into_any_element()).collect::<Vec<_>>())
        .into_any_element()
}

/// Why the file is not saved, over its text.
fn trouble(doc: &Doc, cx: &mut Context<SourceEditor>) -> Option<AnyElement> {
    doc.state.as_ref()?;
    let why = match doc.trouble.as_ref()? {
        Trouble::Failed(why) => {
            return Some(kit::banner("source-failed", Status::Error, why, None));
        }
        Trouble::Conflict(why) => why,
    };
    let (mine, theirs) = (doc.file.clone(), doc.file.clone());
    Some(
        div()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .pl_3()
            .pr_1()
            .py_1()
            .bg(theme::warning_soft())
            .border_l(px(theme::accent_edge()))
            .border_color(theme::warning())
            .child(
                div()
                    .flex_1()
                    .min_w(px(180.))
                    .text_size(theme::font(Family::Chrome, Role::Body))
                    .text_color(theme::text())
                    .child(why.clone()),
            )
            .child(ghost_button(
                "source-overwrite",
                None,
                "Overwrite",
                cx.listener(move |this, _, _, cx| this.resolve(mine.clone(), true, cx)),
            ))
            .child(ghost_button(
                "source-take",
                None,
                "Take the file from disk",
                cx.listener(move |this, _, _, cx| this.resolve(theirs.clone(), false, cx)),
            ))
            .into_any_element(),
    )
}

/// The result of the last check, and the list of what is wrong.
fn strip(this: &SourceEditor, cx: &mut Context<SourceEditor>) -> AnyElement {
    let problems = this.problems();
    let errors = problems
        .iter()
        .filter(|p| p.level == Severity::Error)
        .count();
    let warnings = problems.len() - errors;
    let meta = theme::font(Family::Chrome, Role::Meta);
    let (ink, words) = match (errors, warnings) {
        _ if this.report.is_none() => (theme::text_faint(), "Checking\u{2026}".to_string()),
        (0, 0) => (theme::success(), "No problems".to_string()),
        (0, w) => (theme::warning(), count(w, "warning")),
        (e, 0) => (theme::danger(), count(e, "error")),
        (e, w) => (
            theme::danger(),
            format!("{}, {}", count(e, "error"), count(w, "warning")),
        ),
    };
    let mut facts = Vec::new();
    if let Some(report) = &this.report {
        facts.extend(report.api.as_ref().map(|api| format!("API {api}")));
        if report.modules > 0 {
            facts.push(count(report.modules, "module"));
        }
        facts.push(match report.permissions.len() {
            0 => "No permissions".into(),
            n => count(n, "permission"),
        });
    }
    if this.checking && this.report.is_some() {
        facts.insert(0, "Checking\u{2026}".into());
    }
    let asks = this.report.as_ref().map(|r| r.permissions.join("\n"));
    let open = this.listed && !problems.is_empty();
    let list = problems.into_iter().enumerate().map(|(ix, p)| {
        let ink = match p.level {
            Severity::Error => theme::danger(),
            Severity::Warning => theme::warning(),
        };
        let place = match (p.file.is_empty(), p.line) {
            (true, _) => String::new(),
            (false, 0) => p.file.clone(),
            (false, line) => format!("{}:{line}:{}", p.file, p.col),
        };
        let known = !p.file.is_empty();
        div()
            .id(("source-problem", ix))
            .px_3()
            .py_0p5()
            .flex()
            .items_start()
            .gap_2()
            .when(known, |row| {
                row.cursor_pointer().hover(|this| this.bg(theme::hover()))
            })
            .child(
                div()
                    .pt_1p5()
                    .child(div().size(px(7.)).rounded_full().bg(ink)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_size(theme::font(Family::Chrome, Role::Body))
                    .text_color(theme::text())
                    .child(p.text.clone()),
            )
            .child(
                mono(place, theme::text_muted())
                    .flex_none()
                    .text_size(theme::font(Family::Content, Role::Meta)),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if known {
                    this.go(p.file.clone(), p.line, p.col, window, cx);
                }
            }))
            .into_any_element()
    });
    let list: Vec<AnyElement> = list.collect();
    div()
        .flex_none()
        .flex()
        .flex_col()
        .bg(theme::pane_bg())
        .border_t_1()
        .border_color(theme::border())
        .child(
            div()
                .id("source-strip")
                .h(px(26.))
                .px_3()
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .child(div().size(px(7.)).flex_none().rounded_full().bg(ink))
                .child(
                    div()
                        .flex_none()
                        .text_size(meta)
                        .text_color(theme::text())
                        .child(words),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(meta)
                        .text_color(theme::text_faint())
                        .child(facts.join(" \u{b7} ")),
                )
                .when(!list.is_empty(), |row| {
                    row.child(
                        Icon::new(match open {
                            true => IconName::ChevronDown,
                            false => IconName::ChevronUp,
                        })
                        .with_size(theme::icon_sm())
                        .text_color(theme::text_faint()),
                    )
                })
                .when_some(asks.filter(|a| !a.is_empty()), |row, asks| {
                    row.tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(asks.clone()).build(window, cx)
                    })
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.listed = !this.listed;
                    cx.notify();
                })),
        )
        .when(open, |this| {
            this.child(crate::ui::kit::scroll_area(
                div()
                    .id("source-problems")
                    .max_h(px(PROBLEMS))
                    .pb_1()
                    .overflow_y_scroll()
                    .children(list),
            ))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_found_in_what_the_host_says() {
        let at = |text: &str| place_in(text);
        let place = |f: &str, l, c| Some((f.to_string(), l, c));
        assert_eq!(
            at("The reload failed: src/main.tsx:12:5: Unexpected token"),
            place("src/main.tsx", 12, 5)
        );
        assert_eq!(
            at("at draw (src/view.ts:3:14)"),
            place("src/view.ts", 3, 14)
        );
        assert_eq!(at("`src/a.ts` imports `b`"), None);
        assert_eq!(at("no answer from http://localhost:80:1"), None);
        assert_eq!(at("it took 10:20:30"), None);
        assert_eq!(at(""), None);
    }

    #[test]
    fn a_folded_folder_hides_what_it_holds() {
        let file = |path: &str, dir| FileInfo {
            path: path.into(),
            dir,
            size: 1,
            text: !dir,
        };
        let files = [
            file("src", true),
            file("src/view", true),
            file("src/view/a.ts", false),
            file("src/main.ts", false),
            file("srcs.ts", false),
        ];
        let names = |folded: &[&str]| -> Vec<(String, usize)> {
            let folded = folded.iter().map(|f| f.to_string()).collect();
            let rows = rows(&files, &folded).into_iter();
            rows.map(|(f, depth)| (f.path.clone(), depth)).collect()
        };
        assert_eq!(names(&[]).len(), 5);
        assert_eq!(names(&[])[2], ("src/view/a.ts".to_string(), 2));
        assert_eq!(names(&["src/view"]).len(), 4);
        let two = [("src".to_string(), 0), ("srcs.ts".to_string(), 0)];
        assert_eq!(names(&["src"]), two);
    }
}
