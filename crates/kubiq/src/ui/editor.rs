//! One open file, and what it is showing.
//!
//! A tab is not always a buffer. It exists from the click that asked for the file, so a click has
//! an effect straight away, and what it draws until the bytes arrive — or instead of them, when the
//! read failed or the file is not text — is this module's business.
//!
//! **The tabs are the dock's.** Each open file is its own panel, so its tab belongs to the group it
//! sits in and a file can be dragged beside another. What is left here is what one file draws, and
//! the two things its tab asks of the file it names: [`label`] and [`state_colour`]. The centre
//! panel keeps only the page that says no file is open, which is what it is in IDE mode.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use anyhow::Result;
use gpui::{
    AnyElement, App, AppContext as _, Context, IntoElement, ParentElement, Rgba, SharedString,
    Styled, Task, Window, div, px,
};
#[cfg(not(target_family = "wasm"))]
use gpui_component::highlighter::{Language, LanguageConfig, LanguageRegistry};
use gpui_component::input::{
    CompletionProvider, DefinitionProvider, EditorState, HoverProvider, RangeDecoration,
    RangeDecorationCollection, RangeDecorationStyle, Rope, RopeExt as _,
};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit, InsertReplaceEdit,
    LocationLink,
};

use crate::app::AppState;
use crate::state::document;
use crate::state::{FileBody, FileLanguage, OpenFile, SaveState};
use crate::theme;
use crate::ui::kit::mono;
use crate::ui::mark;

/// The highlight queries gpui-component's own `swift` and `csharp` languages ship without: the
/// grammar crates bundle one, gpui-component just never wired it in, so its two built-in entries
/// parse the file and highlight none of it. Vendored verbatim (MIT, same as the grammar crates
/// already pulled in) from `tree-sitter-swift` and `tree-sitter-c-sharp`'s own `queries/highlights.scm`.
#[cfg(not(target_family = "wasm"))]
const SWIFT_HIGHLIGHTS: &str = include_str!("languages/swift/highlights.scm");
#[cfg(not(target_family = "wasm"))]
const CSHARP_HIGHLIGHTS: &str = include_str!("languages/csharp/highlights.scm");

/// Replace gpui-component's query-less `swift` and `csharp` languages with ones that actually
/// highlight. Idempotent, so called once at startup, before any file can ask for either language.
#[cfg(not(target_family = "wasm"))]
pub fn register_extra_languages() {
    let registry = LanguageRegistry::singleton();
    registry.register(
        "swift",
        &LanguageConfig::new(
            "swift",
            tree_sitter::Language::new(tree_sitter_swift::LANGUAGE),
            Vec::new(),
            SWIFT_HIGHLIGHTS,
            "",
            "",
        ),
    );
    registry.register(
        "csharp",
        &LanguageConfig::new(
            "csharp",
            tree_sitter::Language::new(tree_sitter_c_sharp::LANGUAGE),
            Vec::new(),
            CSHARP_HIGHLIGHTS,
            "",
            "",
        ),
    );
}

/// A browser build has no tree-sitter grammar, so it has no language to register.
#[cfg(target_family = "wasm")]
pub fn register_extra_languages() {}

/// A browser build shows each file as plain text: the component library has no grammar there.
#[cfg(target_family = "wasm")]
pub fn highlighter_language(_: FileLanguage) -> SharedString {
    SharedString::new_static("text")
}

/// The highlighter's language for one of ours. This is the only place the two enums meet.
#[cfg(not(target_family = "wasm"))]
pub fn highlighter_language(language: FileLanguage) -> Language {
    match language {
        FileLanguage::Tsx => Language::Tsx,
        FileLanguage::TypeScript => Language::TypeScript,
        FileLanguage::JavaScript => Language::JavaScript,
        FileLanguage::Json => Language::Json,
        FileLanguage::Rust => Language::Rust,
        FileLanguage::Markdown => Language::Markdown,
        FileLanguage::Yaml => Language::Yaml,
        FileLanguage::Java => Language::Java,
        FileLanguage::Python => Language::Python,
        FileLanguage::Go => Language::Go,
        FileLanguage::CSharp => Language::CSharp,
        FileLanguage::Bash => Language::Bash,
        FileLanguage::C => Language::C,
        FileLanguage::Swift => Language::Swift,
        FileLanguage::Css => Language::Css,
        FileLanguage::Html => Language::Html,
        FileLanguage::Sql => Language::Sql,
        FileLanguage::Toml => Language::Toml,
        FileLanguage::Kotlin => Language::Kotlin,
        FileLanguage::Diff => Language::Diff,
        FileLanguage::JsonLines => Language::Json,
        FileLanguage::Xml => Language::Html,
        FileLanguage::Ini => Language::Toml,
        FileLanguage::Make | FileLanguage::Just => Language::Make,
        FileLanguage::Dockerfile | FileLanguage::Dotenv => Language::Bash,
        FileLanguage::GraphQL => Language::GraphQL,
        FileLanguage::Proto => Language::Proto,
        FileLanguage::Lua => Language::Lua,
        FileLanguage::Php => Language::Php,
        FileLanguage::Plain => Language::Plain,
    }
}

/// What a tab's dot reports: the file, not the repository.
///
/// Nothing reads version control, so this is the file's own state — whether it is still arriving,
/// whether it is on its way to disk, whether that failed, and whether it holds an unsaved edit.
pub fn dirty_colour(file: &OpenFile, unsaved: bool) -> Rgba {
    match (&file.save, &file.body) {
        // A guest tab saves like any other now — `Message::WriteHostFile` rather than
        // `Message::WriteProjectFile` — so its dot reports the same states below.
        (SaveState::Failed(_), _) => theme::danger(),
        (SaveState::Saving(_), _) => theme::info(),
        (_, FileBody::Failed(_)) => theme::danger(),
        (_, FileBody::Loading) => theme::text_faint(),
        _ if unsaved => theme::warning(),
        _ => theme::text_muted(),
    }
}

/// The colour a file tab's title takes from the repository, the same mapping the explorer uses.
pub fn git_colour(file: &OpenFile, explorer: &crate::state::ExplorerState) -> Rgba {
    // A guest tab's path is absolute and outside the explorer's project, so a lookup is a
    // guaranteed miss anyway; asked directly, it stays quiet instead of drawing "untracked".
    // An untitled buffer names nothing on disk, so version control has nothing to say about it.
    if file.guest || file.untitled {
        return theme::text_faint();
    }
    crate::ui::explorer::git_colour(explorer.git_status(&file.path))
}

/// The tab's label. The dot and git colour are drawn by the dock's tab skin, so the label itself
/// is just the name — the file's own report lives next to it, not inside it.
pub fn label(file: &OpenFile) -> SharedString {
    SharedString::from(format!("{}{}", file.name, file.subject.suffix()))
}

/// The centre panel in IDE and Git modes, which is only ever the page saying no file is open.
///
/// As soon as one is, the file panels are the centre and this one steps aside — hidden rather than
/// removed, so it comes back where it was left when the last tab closes.
pub fn render(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let open = app.editor(cx).is_some_and(|editor| !editor.open.is_empty());
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .bg(theme::app_bg())
        .child(match open {
            // Reached for the frame between a tab opening and the dock settling its panel.
            true => note("\u{2026}", theme::text_faint()),
            // A surface that is about to hold a file says so without furniture — no button, no
            // menu, just the mark that owns the window. See `ui/mark.rs`.
            false => mark::alone(app, cx),
        })
        .into_any_element()
}

/// One file panel's body: the file its tab key names, drawn by its viewer.
///
/// **The viewer seam.** What draws a file is `ViewerKind`'s answer rather than this function's
/// shape, so everything past the lookup is `ui/viewer/`'s — including the plain text case, which
/// is the editor viewer among the others rather than the arm the rest fall out of.
pub fn render_file(
    app: &AppState,
    key: &str,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(file) = app.file(key, cx) else {
        // A panel whose tab has gone is hidden rather than drawn, so this is the frame between
        // the two.
        return note("No file open", theme::text_faint());
    };
    super::viewer::render(app, file, window, cx)
}

fn note(text: impl Into<SharedString>, colour: Rgba) -> AnyElement {
    div()
        .flex()
        .flex_1()
        .min_h(px(0.))
        .items_center()
        .justify_center()
        .child(mono(text, colour))
        .into_any_element()
}

/// The `/` menu in the annotated-document editor.
///
/// **The only [`CompletionProvider`] Kubiq implements.** The menu itself is the library's — it is
/// drawn, keyboard-driven and dismissed by the editor already — so what is written here is the
/// answer to "what does `/` offer", and nothing else. The commands are plain data in
/// [`crate::state::document::SLASH_COMMANDS`]; this is the mapping onto LSP's vocabulary.
///
/// It is installed on the document buffer alone (`app/boot.rs`), never on a file tab: `/` is a
/// path separator in most of what the editor opens, and a menu over every slash typed into a
/// source file would be a bug rather than a feature.
pub struct SlashCommands;

impl CompletionProvider for SlashCommands {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _window: &mut gpui::Window,
        _cx: &mut gpui::App,
    ) -> Task<Result<CompletionResponse>> {
        let source = text.to_string();
        let Some(typed) = document::slash_prefix(&source, offset) else {
            return Task::ready(Ok(CompletionResponse::Array(Vec::new())));
        };
        let start = offset.saturating_sub(typed.len());
        let range = lsp_types::Range::new(
            text.offset_to_position(start),
            text.offset_to_position(offset),
        );
        let items = document::slash_commands(typed)
            .into_iter()
            .map(|command| slash_item(&range, command))
            .collect();
        Task::ready(Ok(CompletionResponse::Array(items)))
    }

    /// The typed character opens the menu, and the letters after it keep filtering. Anything that
    /// is not in a `/word` answers with an empty list above, so a generous trigger costs one
    /// synchronous scan of the line rather than a wrong menu.
    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut gpui::App) -> bool {
        new_text == "/" || new_text.chars().all(|ch| ch.is_alphanumeric())
    }
}

fn slash_item(replace: &lsp_types::Range, command: &document::SlashCommand) -> CompletionItem {
    CompletionItem {
        label: command.label.to_string(),
        kind: Some(lsp_types::CompletionItemKind::SNIPPET),
        detail: Some(command.detail.to_string()),
        text_edit: Some(CompletionTextEdit::InsertAndReplace(InsertReplaceEdit {
            new_text: command.insert.to_string(),
            insert: *replace,
            replace: *replace,
        })),
        insert_text: None,
        ..Default::default()
    }
}

/// The `show_document` target of a go-to-definition answer that is a list rather than a place.
/// The path says which list. The provider answers with it, and `AppState::code_nav_show_document`
/// opens the popover instead of letting the component move the caret.
pub const NAV_DEFINITIONS: &str = "kubiq:nav/definitions";
pub const NAV_OCCURRENCES: &str = "kubiq:nav/occurrences";
/// The target of a name the buffer does not define. `show_document` asks the host for its
/// definitions (`FindDefinition`) only when the gesture is made, so a pointer moving over names
/// sends nothing.
pub const NAV_PROJECT: &str = "kubiq:nav/project";
/// The target of a jump inside the same buffer. The component moves the caret itself for any
/// target that is not `http` or `https`, so the URI only has to be one it does not open.
const NAV_BUFFER: &str = "kubiq:buffer";

/// Go to definition inside one buffer (tier 1 of code navigation): `kubiq_code::resolve_local`
/// over the buffer's text, unsaved edits included.
///
/// The component takes the first location only, and underlines the word only when there is one.
/// So the answer is always one location or none. Several definitions, or a caret already on the
/// definition, answer with a `kubiq:nav/…` target whose selection is the word itself, and
/// `show_document` turns that into a popover.
///
/// **A pointer and a caret read an offset differently.** The component asks with the pointer while
/// `secondary` is held, and its click jumps only when the click offset is inside the underlined
/// range, end excluded. So a pointer offset counts only on a character of the name. A caret (`F12`,
/// the context menu) asks without `secondary`, and a caret just after a name counts as on it.
///
/// The component asks on every pointer move. The last answer is kept with the text it was made
/// from, so a move inside the same name, or inside the same run that named nothing, parses nothing.
///
/// **A name the buffer does not define** answers with one [`NAV_PROJECT`] location over the
/// identifier, so the component underlines it and a click or `F12` reaches `show_document`. Only
/// identifier nodes qualify, so a keyword, a comment or a string is never underlined. The host is
/// asked at the gesture, never on a move.
///
/// **The cache key is a cheap version, never the text.** [`SymbolMarks`] bumps `rev` when the
/// buffer's text changes, an edit or a reload. An answer holds for the same `rev` and length.
pub struct LocalDefinitions {
    ext: String,
    /// One answer for each asker, so a pointer and a caret do not evict each other.
    last: [RefCell<Option<Resolved>>; 2],
    /// The last identifier answer, for a name with no in-file definition.
    ident: RefCell<Option<Identified>>,
    /// The text version. Changes whenever the text does.
    rev: Cell<u64>,
}

/// Who asks [`LocalDefinitions`]: each one has its own kept answer.
#[derive(Clone, Copy)]
enum Asker {
    Pointer = 0,
    Caret = 1,
}

/// One identifier answer of [`LocalDefinitions`], and the text version and range it holds for.
struct Identified {
    version: (u64, usize),
    run: Range<usize>,
    found: Option<Range<usize>>,
}

/// One answer of [`LocalDefinitions`], and the text version and range it holds for.
struct Resolved {
    version: (u64, usize),
    /// The run of name characters the answer was made for. Any offset on it has the same answer.
    run: Range<usize>,
    local: Option<kubiq_code::Local>,
}

impl LocalDefinitions {
    pub fn new(ext: String) -> Self {
        Self {
            ext,
            last: [RefCell::new(None), RefCell::new(None)],
            ident: RefCell::new(None),
            rev: Cell::new(0),
        }
    }

    /// The cache key of `text`: the version [`SymbolMarks`] keeps, and the length.
    fn version(&self, text: &Rope) -> (u64, usize) {
        (self.rev.get(), text.len())
    }

    /// The identifier whose characters include the one at `offset`, as a byte range. `None` for a
    /// keyword, a comment, a string or punctuation.
    fn identifier(&self, text: &Rope, offset: usize) -> Option<Range<usize>> {
        let version = self.version(text);
        if let Some(kept) = self
            .ident
            .borrow()
            .as_ref()
            .filter(|kept| kept.run.contains(&offset) && kept.version == version)
        {
            return kept.found.clone();
        }
        let found = kubiq_code::symbol_at(&text.to_string(), &self.ext, offset)
            .map(|token| token.start..token.end)
            .filter(|range| range.contains(&offset));
        *self.ident.borrow_mut() = Some(Identified {
            version,
            run: name_run(text, offset),
            found: found.clone(),
        });
        found
    }

    /// The name at `offset`, from the last answer when it still holds. Parses on this thread.
    fn resolve(&self, asker: Asker, text: &Rope, offset: usize) -> Option<kubiq_code::Local> {
        if let Some(kept) = self.cached(asker, text, offset) {
            return kept;
        }
        let local = kubiq_code::resolve_local(&text.to_string(), &self.ext, offset)
            .filter(|local| on_name(local, offset).is_some());
        self.keep(asker, self.version(text), text, offset, local.clone());
        local
    }

    /// As [`Self::resolve`], with the parse on a background thread. `rev` is the text version the
    /// caller read `text` at. The caller has checked [`kubiq_code::MAX_BYTES`].
    async fn resolve_off_thread(
        &self,
        asker: Asker,
        text: &Rope,
        offset: usize,
        rev: u64,
        cx: &mut gpui::AsyncApp,
    ) -> Option<kubiq_code::Local> {
        if let Some(kept) = self.cached(asker, text, offset) {
            return kept;
        }
        let (source, ext) = (text.to_string(), self.ext.clone());
        let local = cx
            .background_spawn(async move { kubiq_code::resolve_local(&source, &ext, offset) })
            .await
            .filter(|local| on_name(local, offset).is_some());
        self.keep(asker, (rev, text.len()), text, offset, local.clone());
        local
    }

    /// The asker's last answer, when it holds for `offset` in `text`. `Some(None)` is a kept "no
    /// name".
    fn cached(
        &self,
        asker: Asker,
        text: &Rope,
        offset: usize,
    ) -> Option<Option<kubiq_code::Local>> {
        let version = self.version(text);
        self.last[asker as usize]
            .borrow()
            .as_ref()
            .filter(|kept| kept.run.contains(&offset) && kept.version == version)
            .map(|kept| kept.local.clone())
    }

    /// Keep an answer made for the text at `version`.
    fn keep(
        &self,
        asker: Asker,
        version: (u64, usize),
        text: &Rope,
        offset: usize,
        local: Option<kubiq_code::Local>,
    ) {
        *self.last[asker as usize].borrow_mut() = Some(Resolved {
            version,
            run: name_run(text, offset),
            local,
        });
    }
}

/// A character that can be part of a name in one of the grammars.
fn name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// The run of name characters around the character at `offset`. Empty for a character that is not
/// part of a name.
fn name_run(text: &Rope, offset: usize) -> Range<usize> {
    let end = offset
        + text
            .chars_at(offset)
            .take_while(|c| name_char(*c))
            .map(char::len_utf8)
            .sum::<usize>();
    if end == offset {
        return offset..offset;
    }
    let mut start = offset;
    let mut back = text.chars_at(offset);
    while let Some(c) = back.prev()
        && name_char(c)
    {
        start -= c.len_utf8();
    }
    start..end
}

/// The occurrence of `local` whose characters include the one at `offset`.
fn on_name(local: &kubiq_code::Local, offset: usize) -> Option<Range<usize>> {
    local
        .occurrences
        .iter()
        .map(|o| o.range.clone())
        .find(|range| range.contains(&offset))
}

/// The offset to resolve: the character at `offset` when it is part of a name. A caret also reads
/// the character before it, so a caret just after a name is on that name.
fn probe(text: &Rope, offset: usize, caret: bool) -> Option<usize> {
    if offset > text.len() || !text.is_char_boundary(offset) {
        return None;
    }
    if text.chars_at(offset).next().is_some_and(name_char) {
        return Some(offset);
    }
    let before = text
        .chars_at(offset)
        .prev()
        .filter(|c| caret && name_char(*c))?;
    Some(offset - before.len_utf8())
}

impl DefinitionProvider for LocalDefinitions {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> Task<Result<Vec<LocationLink>>> {
        let none = || Task::ready(Ok(Vec::new()));
        // Checked before the text is copied: a buffer past the limit is never parsed.
        if text.len() > kubiq_code::MAX_BYTES {
            return none();
        }
        let caret = !window.modifiers().secondary(cx);
        let Some(offset) = probe(text, offset, caret) else {
            return none();
        };
        let range = |r: &Range<usize>| {
            lsp_types::Range::new(
                text.offset_to_position(r.start),
                text.offset_to_position(r.end),
            )
        };
        let asker = if caret { Asker::Caret } else { Asker::Pointer };
        let Some(local) = self.resolve(asker, text, offset) else {
            // Not defined in this buffer: maybe in another file of the project.
            let Some(word) = self.identifier(text, offset) else {
                return none();
            };
            let Ok(target_uri) = NAV_PROJECT.parse() else {
                return none();
            };
            return Task::ready(Ok(vec![LocationLink {
                origin_selection_range: Some(range(&word)),
                target_uri,
                target_range: range(&word),
                target_selection_range: range(&word),
            }]));
        };
        let Some(word) = on_name(&local, offset) else {
            return none();
        };
        let (uri, target) = match local.jump(offset) {
            kubiq_code::Jump::To(def) => (NAV_BUFFER, def),
            kubiq_code::Jump::Candidates => (NAV_DEFINITIONS, word.clone()),
            kubiq_code::Jump::Occurrences => (NAV_OCCURRENCES, word.clone()),
        };
        let Ok(target_uri) = uri.parse() else {
            return none();
        };
        Task::ready(Ok(vec![LocationLink {
            origin_selection_range: Some(range(&word)),
            target_uri,
            target_range: range(&target),
            target_selection_range: range(&target),
        }]))
    }
}

/// How long the caret rests before its name is marked. A held arrow key or a burst of typing
/// parses nothing until it stops.
const CARET_MARK_DELAY: Duration = Duration::from_millis(100);

/// Soft marks on a name the buffer can navigate to, so the reader sees what a `secondary`+click
/// would do before making it.
///
/// - **The caret.** Every occurrence of the name at the caret takes [`theme::symbol_highlight`],
///   and its definitions take [`theme::symbol_highlight_def`]. The marks follow the caret
///   [`CARET_MARK_DELAY`] after it stops, and go when it leaves the name.
/// - **The pointer.** The name under a resting pointer takes [`theme::symbol_highlight`], that
///   word only. The component calls [`HoverProvider::hover`] after its own hover delay, with the
///   pointer's offset. The provider answers no hover, so no popover opens: it only sets the mark.
///   `secondary` held is the component's underline instead, and the mark stays under it.
///
/// Both are range decorations of the component, painted under the selection and the text. They
/// follow edits by themselves. Both read the same [`LocalDefinitions`] answer the definition
/// provider keeps, so a name the pointer or the caret rests on is parsed once. Both parses run off
/// the window thread.
pub struct SymbolMarks {
    defs: Rc<LocalDefinitions>,
    caret: RangeDecorationCollection,
    pointer: RangeDecorationCollection,
    /// The caret and text version the caret marks were last asked for. The buffer notifies on
    /// every blink, and this keeps a blink from asking again.
    seen: Cell<Option<(usize, u64)>>,
    /// A fingerprint of the text, to see that it changed and bump the version.
    print: Cell<Option<u64>>,
    /// The range the pointer mark is on now.
    hovered: Rc<RefCell<Option<Range<usize>>>>,
    /// The pending caret mark. Replacing it drops the one before.
    task: RefCell<Task<()>>,
    /// The pending pointer mark. A new rest, or the pointer leaving, drops the one before.
    hover_task: RefCell<Task<()>>,
    /// [`theme::symbol_highlight`] when the buffer last notified, to see a palette switch.
    colour: Cell<Option<Rgba>>,
}

impl SymbolMarks {
    /// Give a new code buffer in-file navigation: the definition provider, and the marks on the
    /// caret's and the pointer's name. Called while the buffer is built.
    pub fn install(state: &mut EditorState, ext: String, cx: &mut Context<EditorState>) {
        let defs = Rc::new(LocalDefinitions::new(ext));
        let marks = Rc::new(Self {
            defs: defs.clone(),
            caret: state.create_range_decorations_collection(Vec::new(), cx),
            pointer: state.create_range_decorations_collection(Vec::new(), cx),
            seen: Cell::new(None),
            print: Cell::new(None),
            hovered: Rc::new(RefCell::new(None)),
            task: RefCell::new(Task::ready(())),
            hover_task: RefCell::new(Task::ready(())),
            colour: Cell::new(None),
        });
        let lsp = state.lsp_mut();
        lsp.definition_provider = Some(defs);
        lsp.hover_provider = Some(marks.clone());
        cx.observe_self(move |state, cx| marks.caret_moved(state, cx))
            .detach();
    }

    /// Clear the pointer mark: the pointer left the buffer. The component tells no provider that,
    /// so the buffer's wrapper calls this through the hover provider it installed.
    pub fn pointer_left(buffer: &gpui::Entity<EditorState>, window: &mut Window, cx: &mut App) {
        let Some(provider) = buffer.read(cx).lsp().hover_provider.clone() else {
            return;
        };
        // An empty text holds no name, so the answer is no mark.
        _ = provider.hover(&Rope::new(), 0, window, cx);
    }

    fn caret_moved(self: &Rc<Self>, state: &EditorState, cx: &mut Context<EditorState>) {
        // A mark keeps the colour it was set with. After a palette switch, both are set again
        // in the new one: the caret's through a new ask, the pointer's over its same range.
        let colour = theme::symbol_highlight();
        if self.colour.replace(Some(colour)) != Some(colour) {
            self.seen.set(None);
            let pointer = self.pointer.clone();
            // Inside the buffer's own update, which the mark also updates.
            cx.defer(move |cx| {
                let marks = pointer.get_ranges(cx).into_iter();
                pointer.set(marks.map(|range| fill(range, colour)).collect(), cx);
            });
        }
        let text = state.text().clone();
        let cursor = state.cursor();
        let print = fingerprint(&text);
        if self.print.replace(Some(print)) != Some(print) {
            self.defs.rev.set(self.defs.rev.get() + 1);
        }
        let rev = self.defs.rev.get();
        if self.seen.replace(Some((cursor, rev))) == Some((cursor, rev)) {
            return;
        }
        let marks = self.clone();
        let task = cx.spawn(async move |_, cx| {
            cx.background_executor().timer(CARET_MARK_DELAY).await;
            let found =
                match probe(&text, cursor, true).filter(|_| text.len() <= kubiq_code::MAX_BYTES) {
                    None => None,
                    Some(offset) => {
                        marks
                            .defs
                            .resolve_off_thread(Asker::Caret, &text, offset, rev, cx)
                            .await
                    }
                };
            let decorations = found.map_or_else(Vec::new, |local| {
                local
                    .occurrences
                    .iter()
                    .map(|o| {
                        let colour = match o.role {
                            kubiq_code::Role::Definition => theme::symbol_highlight_def(),
                            _ => theme::symbol_highlight(),
                        };
                        fill(o.range.clone(), colour)
                    })
                    .collect()
            });
            cx.update(|cx| marks.caret.set(decorations, cx));
        });
        *self.task.borrow_mut() = task;
    }
}

/// A fingerprint of `text`: the length, and a hash of the bytes up to [`kubiq_code::MAX_BYTES`].
/// Past the limit nothing is parsed, so the length stands for it.
fn fingerprint(text: &Rope) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.len().hash(&mut hasher);
    if text.len() <= kubiq_code::MAX_BYTES {
        for chunk in text.chunks() {
            chunk.hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// Move the pointer mark to `range`, when it is not there. The component asks inside its own update
/// of the buffer, which the mark also updates, so the change is deferred.
fn set_pointer_mark(
    hovered: &RefCell<Option<Range<usize>>>,
    pointer: &RangeDecorationCollection,
    range: Option<Range<usize>>,
    cx: &mut App,
) {
    if *hovered.borrow() == range {
        return;
    }
    hovered.replace(range.clone());
    let pointer = pointer.clone();
    let decorations = range
        .map(|range| vec![fill(range, theme::symbol_highlight())])
        .unwrap_or_default();
    cx.defer(move |cx| pointer.set(decorations, cx));
}

/// A soft fill over `range`, under the selection and the text.
fn fill(range: Range<usize>, colour: gpui::Rgba) -> RangeDecoration {
    RangeDecoration::new(range)
        .with_style(RangeDecorationStyle::Fill)
        .with_color(colour.into())
}

impl HoverProvider for SymbolMarks {
    /// The pointer rests on `offset`: mark the name there, or clear the mark. Never a hover.
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Option<lsp_types::Hover>>> {
        // A new rest, or the pointer leaving, drops the parse still pending for the one before.
        *self.hover_task.borrow_mut() = Task::ready(());
        let probed = probe(text, offset, false).filter(|_| text.len() <= kubiq_code::MAX_BYTES);
        let Some(offset) = probed else {
            set_pointer_mark(&self.hovered, &self.pointer, None, cx);
            return Task::ready(Ok(None));
        };
        if let Some(kept) = self.defs.cached(Asker::Pointer, text, offset) {
            let range = kept.and_then(|local| on_name(&local, offset));
            set_pointer_mark(&self.hovered, &self.pointer, range, cx);
            return Task::ready(Ok(None));
        }
        // The parse runs off the window thread. The mark is set when it returns, unless the
        // pointer rested elsewhere meanwhile, which dropped this task.
        let (defs, hovered, pointer) = (
            self.defs.clone(),
            self.hovered.clone(),
            self.pointer.clone(),
        );
        let (text, rev) = (text.clone(), self.defs.rev.get());
        *self.hover_task.borrow_mut() = cx.spawn(async move |cx| {
            let local = defs
                .resolve_off_thread(Asker::Pointer, &text, offset, rev, cx)
                .await;
            let range = local.and_then(|local| on_name(&local, offset));
            cx.update(|cx| set_pointer_mark(&hovered, &pointer, range, cx));
        });
        Task::ready(Ok(None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pointer_counts_only_on_a_character_of_the_name() {
        let text = Rope::from("let dx = a(dx);");
        let end = "let dx".len();
        assert_eq!(probe(&text, 4, false), Some(4));
        assert_eq!(probe(&text, end, false), None);
        // A caret just after the name is on it.
        assert_eq!(probe(&text, end, true), Some(end - 1));
        assert_eq!(probe(&text, end + 1, true), None);
    }

    #[test]
    fn a_run_is_the_name_characters_around_an_offset() {
        let text = Rope::from("foo(bar_1, $x)");
        assert_eq!(name_run(&text, 5), 4..9);
        assert_eq!(name_run(&text, 11), 11..13);
        assert_eq!(name_run(&text, 3), 3..3);
    }

    #[test]
    fn a_name_the_buffer_does_not_define_is_an_identifier_and_a_keyword_is_not() {
        let defs = LocalDefinitions::new("rs".to_string());
        let text = Rope::from("fn main() {\n    let r = sqrt(2.0);\n}\n");
        let at = text.to_string().find("sqrt").unwrap();
        assert_eq!(
            defs.resolve(Asker::Caret, &text, at),
            None,
            "sqrt is not defined here"
        );
        assert_eq!(defs.identifier(&text, at + 1), Some(at..at + 4));
        let kw = text.to_string().find("let").unwrap();
        assert_eq!(defs.identifier(&text, kw), None);
    }

    #[test]
    fn a_move_inside_the_same_name_reuses_the_answer() {
        let defs = LocalDefinitions::new("rs".to_string());
        let text = Rope::from("fn main() {\n    let dx = 1;\n    dx + dx;\n}\n");
        let use_at = text.to_string().rfind("dx").unwrap();
        let first = defs
            .resolve(Asker::Caret, &text, use_at)
            .expect("dx resolves");
        assert_eq!(first.name, "dx");
        let kept = defs.last[Asker::Caret as usize]
            .borrow()
            .as_ref()
            .map(|kept| kept.run.clone());
        assert_eq!(kept, Some(use_at..use_at + 2));
        assert_eq!(
            defs.resolve(Asker::Caret, &text, use_at + 1),
            Some(first.clone())
        );
        // The pointer keeps its own slot: the caret's answer is not evicted by it.
        let _ = defs.resolve(Asker::Pointer, &text, 0);
        assert!(defs.cached(Asker::Caret, &text, use_at).is_some());
        // A new text version drops the answer, even for the same length.
        defs.rev.set(1);
        assert!(defs.cached(Asker::Caret, &text, use_at).is_none());
    }

    #[test]
    fn a_same_length_replace_changes_the_fingerprint() {
        assert_ne!(
            fingerprint(&Rope::from("let a = 1;")),
            fingerprint(&Rope::from("let b = 1;"))
        );
    }
}
