//! The form over `space.toml`: a contributed viewer (`D204`) of the IDE editor. It edits the buffer of
//! the tab, so the form and the text are two views of one file, and the tab saves both.
//!
//! The text is the only truth. The form reads it with [`diagnose`], and each edit changes one key of
//! it with [`manifest_edit::set`], so the comments and the order of the file stay. A text field
//! commits on Enter, when it loses the keyboard, and before a save. A choice commits at once.
//!
//! The form of a tab is in the [`Forms`] global, by the project and the key of the tab. It outlives
//! the buffer, because a read of a changed file makes a new one. The editor drops the form when the
//! tab closes or takes another path ([`forget`]).

use std::collections::HashMap;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Global, InteractiveElement, IntoElement,
    ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, WeakEntity, Window, div, px, relative,
};
use gpui_component::IconName;
use gpui_component::input::{EditorState, InputEvent, InputState, Position};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::spaces::SpaceSettings;
use kubiq_spaces::manifest::{
    Access, AgentAccess, Bound, Limits, Manifest, Need, Oidc, Pane, Proc, Scope,
};
use kubiq_spaces::manifest_edit::{self, Diagnosis, diagnose, entry};
use kubiq_spaces::permissions::PermissionRow;
use kubiq_spaces::scopes::{Effective, wanted};
use kubiq_spaces::work::{Problem, Severity};
use kubiq_spaces::{api, manifest};
use serde_json::{Value, json};

use crate::app::{AppState, SaveFile};
use crate::ext::viewer::{self, Claim, ViewerCtx, ViewerSpec};
use crate::ext::{Registry, ids};
use crate::state::WindowRegistry;
use crate::state::editor::ViewLayout;
use crate::theme::{self, Family, Role};
use crate::ui::kit::{
    self, Status, Width, check_box_if, choice_group, form_group, ghost_button, icon_button,
    label_block, mono, pill_row, section_label, section_note, state_chip, status_line,
    text_field_with, type_tag,
};
use crate::ui::spaces::settings::ask_line;
use crate::ui::viewer::surface;

/// The form first, then the text. The base draws the text, which is the buffer of the tab.
const LAYOUTS: &[ViewLayout] = &[ViewLayout::Preview, ViewLayout::Source];

pub fn register(reg: &mut Registry<ViewerSpec>) {
    viewer::register(
        reg,
        ViewerSpec {
            id: ids::SPACE_MANIFEST_VIEWER,
            label: "Space manifest",
            claims,
            layouts: LAYOUTS,
            default_layout: ViewLayout::Preview,
            language: None,
            live_reload: true,
            render,
            menu: None,
            header_left: None,
            header_right: None,
        },
    );
}

/// A file with exactly the name of a manifest, in any folder. No built-in viewer names `.toml`, so a
/// default is enough.
pub fn claims(path: &str, _head: Option<&str>) -> Claim {
    match path.rsplit('/').next() {
        Some(manifest::FILE) => Claim::Default,
        _ => Claim::No,
    }
}

/// The forms of the open tabs, by the project and the key of the tab.
#[derive(Default)]
struct Forms(HashMap<(ProjectId, String), Entity<ManifestForm>>);

impl Global for Forms {}

/// The form of an open tab, when the tab has drawn it.
pub fn form_of(project: ProjectId, tab: &str, cx: &App) -> Option<Entity<ManifestForm>> {
    let forms = &cx.try_global::<Forms>()?.0;
    forms.get(&(project, tab.to_string())).cloned()
}

/// Drop the form of a tab: the tab closed, or it has another path.
pub fn forget(project: ProjectId, tab: &str, cx: &mut App) {
    if cx.has_global::<Forms>() {
        cx.global_mut::<Forms>()
            .0
            .remove(&(project, tab.to_string()));
    }
}

fn render(ctx: &ViewerCtx<'_>, _: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(project) = ctx.app.project(cx) else {
        return div().into_any_element();
    };
    let tab = ctx.file.key();
    let form = form_of(project, &tab, cx).unwrap_or_else(|| {
        let app = cx.weak_entity();
        let form = cx.new(|_| ManifestForm::new(app, tab.clone()));
        // A project that left the window took its tabs with it, and nobody said so here.
        let mut forms = std::mem::take(&mut cx.default_global::<Forms>().0);
        forms.retain(|_, form| form.read(cx).buffer.upgrade().is_some());
        forms.insert((project, tab), form.clone());
        cx.default_global::<Forms>().0 = forms;
        form
    });
    // The rules are those of the project that owns a linked workspace.
    let project = WindowRegistry::read(cx).project_of(project);
    let rules = &ctx.app.workbench.settings.host.spaces;
    let editable = ctx.file.save_refusal().is_none();
    form.update(cx, |form, cx| {
        form.follow(ctx.buffer, editable, project, rules, cx)
    });
    surface().child(form).into_any_element()
}

/// What the text of a field becomes in the file.
#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    /// A key that must stay. An empty field writes an empty text, and the check says so.
    Must,
    /// A key, or an entry of a list, that goes when the field is empty.
    May,
    Number,
    /// A new entry of a list. The field is empty again after it.
    Add,
    /// The name of a new library.
    Library,
}

struct Field {
    input: Entity<InputState>,
    path: Vec<String>,
    how: How,
    /// The value in the file.
    of: String,
    /// That value as the field shows it. Another text in the field is not written yet.
    shown: String,
    /// Why the text of the field was not written.
    refused: Option<String>,
    /// The last frame that drew the field.
    frame: u64,
    _heard: Subscription,
}

/// The state of the form of one open `space.toml`.
pub struct ManifestForm {
    app: WeakEntity<AppState>,
    /// The key of its tab.
    tab: String,
    /// The buffer of the tab. The tab owns it.
    buffer: WeakEntity<EditorState>,
    _watched: Option<Subscription>,
    /// The editor can save the file.
    editable: bool,
    /// The project that the tab is in, and the switches of the settings.
    project: Option<ProjectId>,
    rules: SpaceSettings,
    scroll: ScrollHandle,
    /// The text that was read last, and what it says.
    text: Option<String>,
    seen: Diagnosis,
    /// The last manifest that read. The form shows it while the text does not read.
    good: Option<Manifest>,
    /// The form can write: the editor can save the file, and its text reads.
    live: bool,
    fields: HashMap<String, Field>,
    frame: u64,
    /// Why the last change was not written.
    failed: Option<String>,
}

/// Replace the text of a buffer, and keep the place of the cursor and of the page. The user can undo
/// it, and the tab hears it, as after typing. `set_value` does neither.
fn put(state: &Entity<EditorState>, text: String, window: &mut Window, cx: &mut App) {
    state.update(cx, |state, cx| {
        let (at, scroll) = (state.selected_range(), state.scroll_offset());
        state.replace_all(text, window, cx);
        let end = state.text().len();
        state.set_selected_range(at.start.min(end)..at.end.min(end), cx);
        state.set_scroll_offset(scroll, cx);
    });
}

fn owned(path: &[&str]) -> Vec<String> {
    path.iter().map(|part| part.to_string()).collect()
}

/// The path with one more part.
fn under(path: &[String], part: impl Into<String>) -> Vec<String> {
    let mut path = path.to_vec();
    path.push(part.into());
    path
}

/// The key that a problem is about: its first word, for example `space.id`.
fn key_of(problem: &Problem) -> &str {
    let words = &problem.text;
    if words.contains("no `space.api`") {
        return "space.api";
    }
    let first = words.split([' ', ':', '[']).next().unwrap_or_default();
    first.trim_matches('`')
}

fn is_about(problem: &Problem, base: &str) -> bool {
    let rest = key_of(problem).strip_prefix(base);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// Put many writes in an order in which none moves the place of another: the values first, and then
/// what goes, from the end of a list to its start.
fn in_order(writes: &mut [(Vec<String>, Value)]) {
    let place = |path: &[String]| -> Vec<(usize, String)> {
        let number = |part: &str| part.trim_matches(['[', ']']).parse().unwrap_or(0);
        path.iter().map(|p| (number(p), p.clone())).collect()
    };
    writes.sort_by_cached_key(|(path, value)| {
        let goes = value.is_null();
        (goes, goes.then(|| std::cmp::Reverse(place(path))))
    });
}

fn status(problem: &Problem) -> Status {
    match problem.level {
        Severity::Error => Status::Error,
        Severity::Warning => Status::Warning,
    }
}

/// A label at the left, its control beside it, and what is wrong under both.
fn line(label: &str, note: &str, control: AnyElement, faults: Vec<AnyElement>) -> AnyElement {
    let name = div().w(px(200.)).flex_none().flex();
    let value = div().flex_1().min_w(px(220.));
    div()
        .w(relative(1.))
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .gap_x_4()
                .gap_y_1()
                .child(name.child(label_block(label, note)))
                .child(value.child(control)),
        )
        .children(faults)
        .into_any_element()
}

/// The box around one folder, one program or one library. A field in it is darker, as in a modal.
fn boxed(rows: Vec<AnyElement>) -> AnyElement {
    div()
        .w(relative(1.))
        .p_3()
        .flex()
        .flex_col()
        .gap_3()
        .bg(theme::surface_raised())
        .border_l(px(theme::accent_edge()))
        .border_color(theme::border_focus())
        .children(rows)
        .into_any_element()
}

impl ManifestForm {
    fn new(app: WeakEntity<AppState>, tab: String) -> Self {
        ManifestForm {
            app,
            tab,
            buffer: WeakEntity::new_invalid(),
            _watched: None,
            editable: false,
            project: None,
            rules: SpaceSettings::default(),
            scroll: ScrollHandle::new(),
            text: None,
            seen: Diagnosis::default(),
            good: None,
            live: false,
            fields: HashMap::new(),
            frame: 0,
            failed: None,
        }
    }

    /// Take what the tab has now, before the form draws.
    fn follow(
        &mut self,
        buffer: &Entity<EditorState>,
        editable: bool,
        project: ProjectId,
        rules: &SpaceSettings,
        cx: &mut Context<Self>,
    ) {
        if self.buffer.entity_id() != buffer.entity_id() {
            self.buffer = buffer.downgrade();
            self._watched = Some(cx.observe(buffer, |_, _, cx| cx.notify()));
        }
        (self.editable, self.project) = (editable, Some(project));
        if self.rules != *rules {
            self.rules = rules.clone();
        }
    }

    /// The field at a path such as `space/id`, when the form shows it.
    pub fn input(&self, key: &str) -> Option<&Entity<InputState>> {
        self.fields.get(key).map(|field| &field.input)
    }

    pub fn problems(&self) -> &[Problem] {
        &self.seen.problems
    }

    /// Permissions on the card, for the text as it is now.
    pub fn asks(&self) -> &[PermissionRow] {
        &self.seen.asks
    }

    /// Can the user change something here?
    pub fn is_live(&self) -> bool {
        self.live
    }

    /// Read the text again, when it is another one.
    fn read(&mut self, text: String) {
        if self.text.as_ref() == Some(&text) {
            return;
        }
        self.seen = diagnose(&text);
        if let Some(manifest) = &self.seen.manifest {
            self.good = Some(manifest.clone());
        }
        self.text = Some(text);
    }

    /// Does the file itself say this, or is it a default?
    fn says(&self, path: &[&str]) -> bool {
        manifest_edit::has(self.text.as_deref().unwrap_or_default(), path)
    }

    /// Write one key into the text of the tab.
    fn write(
        &mut self,
        path: &[String],
        value: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(buffer) = self.buffer.upgrade().filter(|_| self.live) else {
            return;
        };
        let text = buffer.read(cx).value().to_string();
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        match manifest_edit::set(&text, &path, value) {
            Ok(new) => {
                self.failed = None;
                if new != text {
                    put(&buffer, new, window, cx);
                }
            }
            Err(why) => self.failed = Some(why),
        }
        cx.notify();
    }

    /// A choice or a button: write this and what the fields hold.
    fn act(&mut self, path: &[String], value: &Value, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_with(vec![(path.to_vec(), value.clone())], window, cx);
    }

    fn commit_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_with(Vec::new(), window, cx);
    }

    fn commit_with(
        &mut self,
        mut all: Vec<(Vec<String>, Value)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for key in self.fields.keys().cloned().collect::<Vec<_>>() {
            all.extend(self.typed(&key, window, cx));
        }
        in_order(&mut all);
        for (path, value) in all {
            self.write(&path, &value, window, cx);
        }
    }

    /// Write a field that has another text than the file.
    fn commit(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((path, value)) = self.typed(key, window, cx) {
            self.write(&path, &value, window, cx);
        }
    }

    /// What the user typed in a field and the file does not have, and its place.
    fn typed(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Vec<String>, Value)> {
        let live = self.live;
        let field = self.fields.get_mut(key).filter(|_| live)?;
        let typed = field.input.read(cx).value().to_string();
        if typed == field.shown {
            if field.refused.take().is_some() {
                cx.notify();
            }
            return None;
        }
        // A space at the end of an expression means a space.
        let exact = field.path.iter().any(|p| p == "args" || p == "extra_args");
        let value = match exact && !typed.trim().is_empty() {
            true => typed.clone(),
            false => typed.trim().to_string(),
        };
        let mut path = field.path.clone();
        let json = match field.how {
            How::Must => Ok(json!(value)),
            _ if value.is_empty() => Ok(Value::Null),
            How::May | How::Add => Ok(json!(value)),
            How::Number => match value.parse::<u32>() {
                Ok(n) => Ok(json!(n)),
                Err(_) => Err("Write a whole number.".to_string()),
            },
            How::Library => {
                let libs = self.good.as_ref().map(|m| &m.libs);
                path.push(value.clone());
                let file = format!("vendor/{}.mjs", value.replace('/', "-"));
                match libs.is_some_and(|libs| libs.contains_key(&value)) {
                    true => Err(format!("There is a library `{value}` already.")),
                    false => Ok(json!({ "path": file })),
                }
            }
        };
        let json = match json {
            Ok(json) => json,
            Err(why) => {
                field.refused = Some(why);
                cx.notify();
                return None;
            }
        };
        field.refused = None;
        if matches!(field.how, How::Add | How::Library) {
            field.shown = String::new();
            let input = field.input.clone();
            input.update(cx, |input, cx| input.set_value("", window, cx));
            if json.is_null() {
                return None;
            }
        } else {
            (field.of, field.shown) = (value, typed);
        }
        Some((path, json))
    }

    /// The entry field for one value of the file. Its key is its path.
    fn field(
        &mut self,
        path: Vec<String>,
        how: How,
        value: &str,
        hint: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = match how {
            // The place of the next entry moves, and the field stays.
            How::Add => format!("{}/add", path[..path.len() - 1].join("/")),
            How::Library => "libs/add".to_string(),
            _ => path.join("/"),
        };
        if !self.fields.contains_key(&key) {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint.to_string())
                    .default_value(value.to_string())
            });
            let name = key.clone();
            let heard = cx.subscribe_in(&input, window, move |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.commit(&name, window, cx);
                }
            });
            let field = Field {
                shown: input.read(cx).value().to_string(),
                input,
                path: Vec::new(),
                how,
                of: value.to_string(),
                refused: None,
                frame: 0,
                _heard: heard,
            };
            self.fields.insert(key.clone(), field);
        }
        let (frame, live) = (self.frame, self.live);
        let field = self.fields.get_mut(&key).expect("the field was made");
        (field.path, field.frame) = (path, frame);
        if field.of != value {
            field.of = value.to_string();
            field.refused = None;
            let input = field.input.clone();
            input.update(cx, |input, cx| {
                input.set_value(value.to_string(), window, cx)
            });
            field.shown = input.read(cx).value().to_string();
        }
        let id = SharedString::from(format!("manifest-{key}"));
        let entry = text_field_with(id, &field.input, Width::Fill, window, cx, |input| {
            input.disabled(!live)
        });
        let refused = field.refused.as_ref();
        div()
            .w(relative(1.))
            .flex()
            .flex_col()
            .gap_1()
            .child(entry)
            .children(refused.map(|why| status_line(Status::Error, why)))
            .into_any_element()
    }

    /// What is wrong with the key `base` and with what is in it, but not with the keys of `others`.
    fn faults(&self, base: &str, others: &[String]) -> Vec<AnyElement> {
        let problems = self.seen.problems.iter();
        problems
            .filter(|p| is_about(p, base) && !others.iter().any(|other| is_about(p, other)))
            .map(|p| status_line(status(p), &p.text))
            .collect()
    }

    fn remove(
        &self,
        path: &[String],
        tip: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let id = SharedString::from(format!("manifest-remove-{}", path.join("/")));
        let path = path.to_vec();
        self.live.then(|| {
            let gone =
                cx.listener(move |this, _, window, cx| this.act(&path, &Value::Null, window, cx));
            icon_button(id, IconName::Close, tip, false, gone).into_any_element()
        })
    }

    /// The button under a whole row or a whole table. It says what it removes.
    fn remove_all(
        &self,
        path: &[String],
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let id = SharedString::from(format!("manifest-remove-{}", path.join("/")));
        let path = path.to_vec();
        self.live.then(|| {
            let gone =
                cx.listener(move |this, _, window, cx| this.act(&path, &Value::Null, window, cx));
            let button = ghost_button(id, Some(IconName::Close), label, gone);
            div().flex().child(button).into_any_element()
        })
    }

    /// The entries of a list, each in a field, and a field for one more.
    fn list(
        &mut self,
        path: &[String],
        values: &[String],
        hint: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut rows = Vec::new();
        for (ix, value) in values.iter().enumerate() {
            let at = under(path, entry(ix));
            let field = self.field(at.clone(), How::May, value, hint, window, cx);
            let field = div()
                .flex_1()
                .min_w(px(0.))
                .max_w(px(kit::TEXT_FIELD_MAX))
                .child(field);
            let row = div().flex().items_start().gap_1().child(field);
            let row = row.children(self.remove(&at, "Remove", cx));
            rows.push(row.into_any_element());
        }
        if self.live {
            let at = under(path, entry(values.len()));
            let hint = format!("Add: {hint}");
            rows.push(self.field(at, How::Add, "", &hint, window, cx));
        } else if values.is_empty() {
            rows.push(section_note("None."));
        }
        let column = div().flex().flex_col().gap_1();
        column.children(rows).into_any_element()
    }

    /// A closed set of values. Each option writes its value at its path.
    fn choice(
        &self,
        id: impl Into<gpui::ElementId>,
        options: Vec<(&'static str, Vec<String>, Value)>,
        selected: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let labels: Vec<(&str, Option<&str>)> = options.iter().map(|o| (o.0, None)).collect();
        let form = cx.weak_entity();
        choice_group(id, &labels, selected, self.live, move |ix, window, cx| {
            let (_, path, value) = &options[ix];
            let _ = form.update(cx, |form, cx| form.act(path, value, window, cx));
        })
        .into_any_element()
    }

    /// A boolean that is off when the key is absent.
    fn tick(&self, path: Vec<String>, on: bool, cx: &mut Context<Self>) -> AnyElement {
        self.tick_off(path, on, Value::Null, cx)
    }

    /// A boolean that `off` turns off. It is `false` for a key that is on when it is absent.
    fn tick_off(
        &self,
        path: Vec<String>,
        on: bool,
        off: Value,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = SharedString::from(format!("manifest-{}", path.join("/")));
        let flip = cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
            let value = if on { off.clone() } else { json!(true) };
            this.act(&path, &value, window, cx)
        });
        check_box_if(id, on, self.live, "The form is read-only", flip).into_any_element()
    }

    /// A button that adds a row to a list of tables.
    fn add_row(
        &self,
        id: &'static str,
        label: &'static str,
        path: Vec<String>,
        value: Value,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.live.then(|| {
            let add = cx.listener(move |this, _, window, cx| this.act(&path, &value, window, cx));
            let button = ghost_button(id, Some(IconName::Plus), label, add);
            div().flex().child(button).into_any_element()
        })
    }

    fn space(
        &mut self,
        m: &Manifest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let newest = api::newest(api::lines()).short().to_string();
        let s = &m.space;
        let api = s.api.as_deref().unwrap_or_default();
        let icon = s.icon.as_deref().unwrap_or_default();
        const ID: &str =
            "Lower-case words joined with dots. The settings and the data belong to this id.";
        const API: &str = "The oldest version of the API that you tested with.";
        let rows = [
            ("id", "Id", ID, How::Must, &*s.id, "studio.kubiq.demo"),
            ("name", "Name", "", How::Must, &s.name, "My space"),
            ("version", "Version", "", How::Must, &s.version, "0.1.0"),
            (
                "description",
                "Description",
                "",
                How::May,
                &s.description,
                "What it is for",
            ),
            (
                "icon",
                "Icon",
                "The name of an icon.",
                How::May,
                icon,
                "chart",
            ),
            ("api", "API", API, How::May, api, &newest),
        ];
        let rows = rows.map(|(key, label, note, how, value, hint)| {
            let field = self.field(owned(&["space", key]), how, value, hint, window, cx);
            line(
                label,
                note,
                field,
                self.faults(&format!("space.{key}"), &[]),
            )
        });
        let mut rows: Vec<AnyElement> = rows.into();
        let path = owned(&["space", "tags"]);
        let tags = self.list(&path, &s.tags, "monitoring", window, cx);
        let note = "Words shown in the list of spaces.";
        rows.push(line("Tags", note, tags, self.faults("space.tags", &[])));
        rows.push(self.pane(s.pane, cx));
        rows.push(self.bound(s.scope, cx));
        rows.push(self.requires(&s.requires, cx));
        rows
    }

    /// What the build of Kubiq must have.
    fn requires(&self, needs: &[Need], cx: &mut Context<Self>) -> AnyElement {
        let path = owned(&["space", "requires"]);
        let options = vec![
            ("Each build", path.clone(), Value::Null),
            ("GPUI Fast", path, json!(["gpui-fast"])),
        ];
        let fast = needs.contains(&Need::GpuiFast);
        let choice = self.choice("manifest-requires", options, usize::from(fast), cx);
        let note = "The builds of Kubiq that load the space. A space with NSH views always requires GPUI Fast.";
        line("Requires", note, choice, self.faults("space.requires", &[]))
    }

    /// What the space belongs to while it runs.
    fn bound(&self, bound: Bound, cx: &mut Context<Self>) -> AnyElement {
        let path = owned(&["space", "scope"]);
        let options = vec![
            ("The project", path.clone(), Value::Null),
            ("The application", path, json!("app")),
        ];
        let choice = self.choice("manifest-scope", options, usize::from(bound.is_app()), cx);
        let note = "The project: the space reaches the files of the project in which it opens. The application: the space runs once for all projects and has no files of a project.";
        line("Runs in", note, choice, self.faults("space.scope", &[]))
    }

    /// Where the tab of the space opens first.
    fn pane(&self, pane: Pane, cx: &mut Context<Self>) -> AnyElement {
        let path = owned(&["space", "pane"]);
        let sides = [
            (Pane::Centre, "Main view", Value::Null),
            (Pane::Left, "Left dock", json!("left")),
            (Pane::Right, "Right dock", json!("right")),
            (Pane::Bottom, "Bottom dock", json!("bottom")),
        ];
        let selected = sides.iter().position(|(side, ..)| *side == pane);
        let options = sides.map(|(_, label, value)| (label, path.clone(), value));
        let choice = self.choice("manifest-pane", options.into(), selected.unwrap_or(0), cx);
        let note = "A space in a side dock stands beside the main view.";
        line("Opens in", note, choice, self.faults("space.pane", &[]))
    }

    fn entry_module(
        &mut self,
        m: &Manifest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let value = match self.says(&["space", "entry"]) {
            true => m.space.entry.as_str(),
            false => "",
        };
        let path = owned(&["space", "entry"]);
        let field = self.field(path, How::May, value, "src/main.ts (default)", window, cx);
        let faults = self.faults("space.entry", &[]);
        vec![line("Module", "The file that runs first.", field, faults)]
    }

    fn http(
        &mut self,
        m: &Manifest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let hosts = m.permissions.http.as_ref().map_or(&[][..], |h| &h.hosts);
        let path = owned(&["permissions", "http", "hosts"]);
        let list = self.list(&path, hosts, "api.example.com", window, cx);
        let note = "A name, `*.example.com` or `localhost:8080`.";
        let faults = self.faults("permissions.http", &[]);
        vec![line("Hosts", note, list, faults)]
    }

    fn files(
        &mut self,
        m: &Manifest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let base = owned(&["permissions", "fs"]);
        // A space of the application has no `$project`.
        let (hint, note) = match m.space.scope {
            Bound::Project => (
                "$project",
                "`$project`, `$home/\u{2026}` or an absolute path.",
            ),
            Bound::App => ("$home/Documents", "`$home/\u{2026}` or an absolute path."),
        };
        let mut out = Vec::new();
        for (ix, fs) in m.permissions.fs.iter().enumerate() {
            let row = under(&base, entry(ix));
            let path = under(&row, "root");
            let root = self.field(path, How::Must, &fs.root, hint, window, cx);
            let write = self.tick(under(&row, "write"), fs.write, cx);
            let mut rows = vec![line("Folder", note, root, Vec::new())];
            let note = "Also change and make files there.";
            rows.push(line("Write", note, write, Vec::new()));
            rows.extend(self.remove_all(&row, "Remove the folder", cx));
            out.push(boxed(rows));
        }
        let next = under(&base, entry(m.permissions.fs.len()));
        let row = json!({"root": hint});
        out.extend(self.add_row("manifest-add-fs", "Add folder", next, row, cx));
        out.extend(self.faults("permissions.fs", &[]));
        out
    }

    fn programs(
        &mut self,
        m: &Manifest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let base = owned(&["permissions", "proc"]);
        let procs = &m.permissions.proc;
        let mut out = Vec::new();
        for (ix, proc) in procs.iter().enumerate() {
            out.push(self.program(&under(&base, entry(ix)), proc, window, cx));
        }
        let mut names = (1..).map(|n| format!("command-{n}"));
        let name = names.find(|name| !procs.iter().any(|p| p.name == *name));
        let next = under(&base, entry(procs.len()));
        let row = json!({"name": name, "program": ""});
        out.extend(self.add_row("manifest-add-proc", "Add program", next, row, cx));
        let rows = procs.iter().map(|p| format!("permissions.proc.{}", p.name));
        out.extend(self.faults("permissions.proc", &rows.collect::<Vec<_>>()));
        out
    }

    fn program(
        &mut self,
        row: &[String],
        proc: &Proc,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let most = proc.max_args.map(|n| n.to_string()).unwrap_or_default();
        let time = proc.timeout_ms.map(|n| n.to_string()).unwrap_or_default();
        let more = proc.extra_args.as_deref().unwrap_or_default();
        let text = [
            (
                "name",
                "Name",
                "The name of the program in the script.",
                How::Must,
                &*proc.name,
                "git-status",
            ),
            (
                "program",
                "Program",
                "One program, with no arguments and no shell.",
                How::Must,
                &proc.program,
                "git",
            ),
            (
                "extra_args",
                "More arguments",
                "The expression that each further argument must match.",
                How::May,
                more,
                "No further arguments",
            ),
            (
                "max_args",
                "Most arguments",
                "How many further arguments there can be.",
                How::Number,
                &most,
                "Default",
            ),
            (
                "timeout_ms",
                "Time limit",
                "In milliseconds, for `proc.exec`.",
                How::Number,
                &time,
                "Default",
            ),
        ];
        let text = text.map(|(key, label, note, how, value, hint)| {
            let field = self.field(under(row, key), how, value, hint, window, cx);
            line(label, note, field, Vec::new())
        });
        let [name, program, extra, max, timeout] = text;
        let args = self.list(&under(row, "args"), &proc.args, "status", window, cx);
        let note = "One regular expression for each argument.";
        let args = line("Arguments", note, args, Vec::new());
        let env = self.list(&under(row, "env"), &proc.env, "AWS_PROFILE", window, cx);
        let note = "The names of the variables of the user that the program gets.";
        let env = line("Variables", note, env, Vec::new());
        let stream = self.tick(under(row, "stream"), proc.stream, cx);
        let note = "`proc.spawn` can start it, and it runs until the space closes.";
        let stream = line("Long-running", note, stream, Vec::new());
        let mut rows = vec![name, program, args, extra, max, env, timeout, stream];
        rows.extend(self.faults(&format!("permissions.proc.{}", proc.name), &[]));
        rows.extend(self.remove_all(row, "Remove the program", cx));
        boxed(rows)
    }

    fn kubiq(&self, m: &Manifest, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let table = owned(&["permissions", "kubiq"]);
        let now = m.permissions.kubiq.clone().unwrap_or_default();
        let at = |key: &str| under(&table, key);
        let projects = vec![
            // The two others say nothing without it, so the whole table goes.
            ("None", table.clone(), Value::Null),
            ("Current", at("projects"), json!("current")),
            ("All", at("projects"), json!("all")),
        ];
        let chosen = match now.projects {
            None => 0,
            Some(Scope::Current) => 1,
            Some(Scope::All) => 2,
        };
        let projects = self.choice("manifest-kubiq-projects", projects, chosen, cx);
        let note = "The allowed projects. Tasks and agents are those of these projects.";
        let mut rows = vec![line("Projects", note, projects, Vec::new())];
        if m.permissions.kubiq.is_some() {
            let tasks = vec![
                ("None", at("tasks"), Value::Null),
                ("Read", at("tasks"), json!("read")),
                ("Write", at("tasks"), json!("write")),
            ];
            let chosen = match now.tasks {
                None => 0,
                Some(Access::Read) => 1,
                Some(Access::Write) => 2,
            };
            let tasks = self.choice("manifest-kubiq-tasks", tasks, chosen, cx);
            rows.push(line("Tasks", "Write includes Read.", tasks, Vec::new()));
            let agents = vec![
                ("None", at("agents"), Value::Null),
                ("Read", at("agents"), json!("read")),
                ("Message", at("agents"), json!("message")),
            ];
            let chosen = match now.agents {
                None => 0,
                Some(AgentAccess::Read) => 1,
                Some(AgentAccess::Message) => 2,
            };
            let agents = self.choice("manifest-kubiq-agents", agents, chosen, cx);
            let note = "Their names, activity and models. Not their conversations. Message includes Read, and sends texts to an agent that the user selects.";
            rows.push(line("Agents", note, agents, Vec::new()));
        }
        rows.extend(self.faults("permissions.kubiq", &[]));
        rows
    }

    fn picks(&self, m: &Manifest, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let table = owned(&["permissions", "pick"]);
        let read = m.permissions.pick.as_ref().is_some_and(|p| p.read);
        let write = m.permissions.pick.as_ref().is_some_and(|p| p.write);
        let read = self.tick_off(under(&table, "read"), read, json!(false), cx);
        let write = self.tick(under(&table, "write"), write, cx);
        let note = "Files that the user selects with `fs.pick`, also outside the project.";
        let mut rows = vec![line("Read", note, read, Vec::new())];
        let note = "Also change what the user selects.";
        rows.push(line("Write", note, write, Vec::new()));
        rows.extend(self.faults("permissions.pick", &[]));
        rows.extend(
            m.permissions
                .pick
                .as_ref()
                .and_then(|_| self.remove_all(&table, "Remove the permission", cx)),
        );
        rows
    }

    fn connections(
        &mut self,
        m: &Manifest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let base = owned(&["permissions", "connections"]);
        let mut out = Vec::new();
        for (ix, one) in m.permissions.connections.iter().enumerate() {
            let row = under(&base, entry(ix));
            let at = |key: &str| under(&row, key);
            let provider = self.field(
                at("provider"),
                How::Must,
                &one.provider,
                "github",
                window,
                cx,
            );
            let access = vec![
                ("Read", at("access"), json!("read")),
                ("Write", at("access"), json!("write")),
            ];
            let chosen = usize::from(one.access == Access::Write);
            let id = SharedString::from(format!("manifest-connection-{ix}"));
            let access = self.choice(id, access, chosen, cx);
            let paths = self.list(&at("paths"), &one.paths, "/repos/acme/.*", window, cx);
            let mut rows = vec![
                line(
                    "Provider",
                    "The user selects which connection.",
                    provider,
                    Vec::new(),
                ),
                line(
                    "Access",
                    "Read sends GET and HEAD only.",
                    access,
                    Vec::new(),
                ),
                line(
                    "Paths",
                    "Expressions that the whole path must match. Empty is each path.",
                    paths,
                    Vec::new(),
                ),
            ];
            rows.extend(self.remove_all(&row, "Remove the connection", cx));
            out.push(boxed(rows));
        }
        let next = under(&base, entry(m.permissions.connections.len()));
        let row = json!({"provider": "github"});
        out.extend(self.add_row("manifest-add-connection", "Add connection", next, row, cx));
        out.extend(self.faults("permissions.connections", &[]));
        out
    }

    fn secrets(
        &mut self,
        m: &Manifest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let base = owned(&["permissions", "secrets"]);
        let secrets = &m.permissions.secrets;
        let mut out = Vec::new();
        for (ix, one) in secrets.iter().enumerate() {
            let row = under(&base, entry(ix));
            let at = |key: &str| under(&row, key);
            let label = one.label.as_deref().unwrap_or_default();
            let name = self.field(at("name"), How::Must, &one.name, "openai", window, cx);
            let label = self.field(at("label"), How::May, label, "OpenAI key", window, cx);
            let hosts = self.list(&at("hosts"), &one.hosts, "api.example.com", window, cx);
            let body = self.tick(at("body"), one.body, cx);
            let note = "The only hosts that get the value.";
            let mut rows = vec![
                line(
                    "Name",
                    "The name of the secret in the script.",
                    name,
                    Vec::new(),
                ),
                line("Label", "Shown to the user.", label, Vec::new()),
                line("Hosts", note, hosts, Vec::new()),
                line(
                    "In the body",
                    "The value can also go into the body of a request. A service can keep that, and a later answer can bring it back.",
                    body,
                    Vec::new(),
                ),
            ];
            rows.extend(self.remove_all(&row, "Remove the secret", cx));
            out.push(boxed(rows));
        }
        let mut names = (1..).map(|n| format!("secret-{n}"));
        let name = names.find(|name| !secrets.iter().any(|s| s.name == *name));
        let next = under(&base, entry(secrets.len()));
        let row = json!({"name": name, "hosts": ["api.example.com"]});
        out.extend(self.add_row("manifest-add-secret", "Add secret", next, row, cx));
        out.extend(self.faults("permissions.secrets", &[]));
        out
    }

    fn oidc(
        &mut self,
        m: &Manifest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let base = owned(&["permissions", "oidc"]);
        let services = &m.permissions.oidc;
        let mut out = Vec::new();
        for (ix, one) in services.iter().enumerate() {
            let row = under(&base, entry(ix));
            let at = |key: &str| under(&row, key);
            let redirect = one.redirect.as_deref().unwrap_or_default();
            let usual = Oidc::REDIRECT;
            let name = self.field(at("name"), How::Must, &one.name, "company", window, cx);
            let hosts = self.list(&at("hosts"), &one.hosts, "login.example.com", window, cx);
            let redirect = self.field(at("redirect"), How::May, redirect, usual, window, cx);
            let mut rows = vec![
                line(
                    "Name",
                    "The name of the service in the script.",
                    name,
                    Vec::new(),
                ),
                line("Hosts", "The hosts of the sign-in page.", hosts, Vec::new()),
                line(
                    "Redirect",
                    "The address on this machine for the answer. Without a port, each sign-in takes a free one.",
                    redirect,
                    Vec::new(),
                ),
            ];
            rows.extend(self.remove_all(&row, "Remove the service", cx));
            out.push(boxed(rows));
        }
        let mut names = (1..).map(|n| format!("service-{n}"));
        let name = names.find(|name| !services.iter().any(|s| s.name == *name));
        let next = under(&base, entry(services.len()));
        let row = json!({"name": name, "hosts": ["login.example.com"]});
        out.extend(self.add_row("manifest-add-oidc", "Add sign-in service", next, row, cx));
        out.extend(self.faults("permissions.oidc", &[]));
        out
    }

    fn channel(&self, m: &Manifest, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let table = owned(&["permissions", "channel"]);
        let now = m.permissions.channel.as_ref();
        let functions = now.is_some_and(|c| c.functions);
        let functions = self.tick(under(&table, "functions"), functions, cx);
        let events = now.is_some_and(|c| c.events);
        let events = self.tick(under(&table, "events"), events, cx);
        let note = "Agents call the functions of `channel.expose`, with no click of the user.";
        let mut rows = vec![line("Functions", note, functions, Vec::new())];
        let note = "The events of `channel.event` go to the agents that subscribed.";
        rows.push(line("Events", note, events, Vec::new()));
        rows.extend(self.faults("permissions.channel", &[]));
        rows.extend(now.and_then(|_| self.remove_all(&table, "Remove the permission", cx)));
        rows
    }

    fn agents(
        &mut self,
        m: &Manifest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let table = owned(&["permissions", "agents"]);
        let at = |key: &str| under(&table, key);
        let now = m.permissions.agents.as_ref();
        let chat = now.is_some_and(|a| a.chat);
        let chat = self.tick_off(at("chat"), chat, json!(false), cx);
        let note = "`agents.start` opens a chat that the user sees.";
        let mut rows = vec![line("Chats", note, chat, Vec::new())];
        let headless = self.tick(at("headless"), now.is_some_and(|a| a.headless), cx);
        let note = "Also start agents with no tab. They end when the space closes.";
        rows.push(line("Headless", note, headless, Vec::new()));
        if let Some(now) = now {
            let mcps = self.list(&at("mcps"), &now.mcps, "manage-kubiq-tasks", window, cx);
            let note = "The MCP servers that a started agent can get.";
            rows.push(line("MCP servers", note, mcps, Vec::new()));
            let list = &now.definitions;
            let definitions = self.list(&at("definitions"), list, "reviewer", window, cx);
            let note = "The agent definitions that can start.";
            rows.push(line("Definitions", note, definitions, Vec::new()));
            rows.extend(self.remove_all(&table, "Remove the permission", cx));
        }
        rows.extend(self.faults("permissions.agents", &[]));
        rows
    }

    fn shell(
        &mut self,
        m: &Manifest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let base = owned(&["permissions", "shell"]);
        let lines = &m.permissions.shell;
        let mut out = Vec::new();
        for (ix, one) in lines.iter().enumerate() {
            let row = under(&base, entry(ix));
            let at = |key: &str| under(&row, key);
            let time = one.timeout_ms.map(|n| n.to_string()).unwrap_or_default();
            let name = self.field(at("name"), How::Must, &one.name, "count-lines", window, cx);
            let hint = "wc -l \"$file\"";
            let command = self.field(at("command"), How::Must, &one.command, hint, window, cx);
            let time = self.field(at("timeout_ms"), How::Number, &time, "Default", window, cx);
            let env = self.list(&at("env"), &one.env, "AWS_PROFILE", window, cx);
            let stream = self.tick(at("stream"), one.stream, cx);
            let params: Vec<String> = (one.params.iter())
                .map(|(name, re)| format!("{name} = {re}"))
                .collect();
            let params = match params.is_empty() {
                true => "None".to_string(),
                false => params.join(", "),
            };
            let params = mono(params, theme::text_muted()).into_any_element();
            let note = "One line for `sh`. A parameter is a variable in it.";
            let of_params = "The variables, each with its expression. Change them in Source.";
            let of_env = "The names of the variables of the user that the line gets.";
            let of_stream = "`shell.spawn` can start it, and it runs until the space closes.";
            let mut rows = vec![
                line(
                    "Name",
                    "The name of the line in the script.",
                    name,
                    Vec::new(),
                ),
                line("Command", note, command, Vec::new()),
                line("Parameters", of_params, params, Vec::new()),
                line("Variables", of_env, env, Vec::new()),
                line(
                    "Time limit",
                    "In milliseconds, for `shell.run`.",
                    time,
                    Vec::new(),
                ),
                line("Long-running", of_stream, stream, Vec::new()),
            ];
            rows.extend(self.remove_all(&row, "Remove the line", cx));
            out.push(boxed(rows));
        }
        let mut names = (1..).map(|n| format!("line-{n}"));
        let name = names.find(|name| !lines.iter().any(|s| s.name == *name));
        let next = under(&base, entry(lines.len()));
        let row = json!({"name": name, "command": "true"});
        out.extend(self.add_row("manifest-add-shell", "Add line", next, row, cx));
        out.extend(self.faults("permissions.shell", &[]));
        out
    }

    fn tools(
        &mut self,
        m: &Manifest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let base = owned(&["permissions", "tools"]);
        let mut out = Vec::new();
        for (ix, one) in m.permissions.tools.iter().enumerate() {
            let row = under(&base, entry(ix));
            let at = |key: &str| under(&row, key);
            let server = self.field(
                at("server"),
                How::Must,
                &one.server,
                "manage-kubiq-tasks",
                window,
                cx,
            );
            let tools = self.list(&at("tools"), &one.tools, "list_tags", window, cx);
            let note = "The only tools of the server that are allowed.";
            let mut rows = vec![
                line("Server", "An MCP server of Kubiq.", server, Vec::new()),
                line("Tools", note, tools, Vec::new()),
            ];
            rows.extend(self.remove_all(&row, "Remove the server", cx));
            out.push(boxed(rows));
        }
        let next = under(&base, entry(m.permissions.tools.len()));
        let row = json!({"server": "manage-kubiq-tasks", "tools": ["list_tags"]});
        out.extend(self.add_row("manifest-add-tools", "Add server", next, row, cx));
        out.extend(self.faults("permissions.tools", &[]));
        out
    }

    fn web(
        &mut self,
        m: &Manifest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let note = "The origins that a page can send requests to.";
        let connect = ("connect", "Connect", note, &m.web.connect);
        let note = "The origins of pictures, fonts and media.";
        let resource = ("resource", "Resources", note, &m.web.resource);
        for (key, label, note, values) in [connect, resource] {
            let path = owned(&["web", key]);
            let list = self.list(&path, values, "https://api.example.com", window, cx);
            let faults = self.faults(&format!("web.{key}"), &[]);
            out.push(line(label, note, list, faults));
        }
        let live = self.tick(owned(&["web", "live"]), m.web.live, cx);
        let note = "A page can run in the browser of the system, inside the window.";
        out.push(line("Live pages", note, live, Vec::new()));
        let webgl = self.tick(owned(&["web", "webgl"]), m.web.webgl, cx);
        let note = "A page can use the graphics card, for WebGL.";
        out.push(line("WebGL", note, webgl, self.faults("web.webgl", &[])));
        let nsh = self.tick(owned(&["ui", "nsh"]), m.ui.nsh, cx);
        let note = "A view in TSX can run inside Kubiq, on GPUI Fast.";
        out.push(line("NSH views", note, nsh, self.faults("ui", &[])));
        out
    }

    fn libs(
        &mut self,
        m: &Manifest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        for (name, lib) in &m.libs {
            let row = owned(&["libs", name]);
            let path = under(&row, "path");
            let file = self.field(path, How::Must, &lib.path, "vendor/library.mjs", window, cx);
            let hash = match &lib.sha256 {
                None => mono("Not pinned", theme::text_faint()).into_any_element(),
                Some(hash) => kit::elided(
                    SharedString::from(format!("manifest-hash-{name}")),
                    hash.clone(),
                    theme::text_muted(),
                    theme::font(Family::Content, Role::Meta),
                )
                .into_any_element(),
            };
            let title = mono(name.clone(), theme::text()).into_any_element();
            let note = "The name of the library in an `import`.";
            let mut rows = vec![
                line("Name", note, title, Vec::new()),
                line("File", "", file, Vec::new()),
                line("SHA-256", "", hash, Vec::new()),
            ];
            rows.extend(self.faults(&format!("libs.{name}"), &[]));
            rows.extend(self.remove_all(&row, "Remove the library", cx));
            out.push(boxed(rows));
        }
        let rows: Vec<String> = m.libs.keys().map(|name| format!("libs.{name}")).collect();
        out.extend(self.faults("libs", &rows));
        if self.live {
            let hint = "Add: the name of a library";
            out.push(self.field(owned(&["libs"]), How::Library, "", hint, window, cx));
        } else if m.libs.is_empty() {
            out.push(section_note("None."));
        }
        if self.live && !m.libs.is_empty() {
            let words = "The Checks panel pins the libraries: it writes the hash of each one here.";
            out.push(section_note(words));
        }
        out
    }

    fn limits(
        &mut self,
        m: &Manifest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let default = Limits::default();
        let (memory, step) = (manifest::MEMORY_MB, manifest::STEP_MS);
        let rows = [
            (
                "memory_mb",
                "Memory",
                format!("In MB, from {} to {}.", memory.start(), memory.end()),
                m.limits.memory_mb,
                default.memory_mb,
            ),
            (
                "step_ms",
                "Step",
                format!(
                    "The longest that one step can run, in milliseconds, from {} to {}.",
                    step.start(),
                    step.end()
                ),
                m.limits.step_ms,
                default.step_ms,
            ),
        ];
        let rows = rows.map(|(key, label, note, value, default)| {
            let value = match self.says(&["limits", key]) {
                true => value.to_string(),
                false => String::new(),
            };
            let path = owned(&["limits", key]);
            let hint = format!("{default} (default)");
            let field = self.field(path, How::Number, &value, &hint, window, cx);
            let faults = self.faults(&format!("limits.{key}"), &[]);
            line(label, &note, field, faults)
        });
        rows.into()
    }

    /// The consent card as the user will see it, for the text as it is now.
    fn consent(&self, m: &Manifest, rules: &Effective) -> Vec<AnyElement> {
        if self.seen.errors() > 0 {
            let words = "Correct the errors to see the permissions on the card.";
            return vec![section_note(words)];
        }
        if self.seen.asks.is_empty() {
            let words = "No permission required.";
            return vec![section_note(words)];
        }
        let off = |row: &PermissionRow| row.scopes.iter().any(|s| rules.off.contains(s));
        let asks = self.seen.asks.iter();
        let mut out: Vec<AnyElement> = asks.map(|row| ask_line(row, off(row))).collect();
        let parts = wanted(m).into_iter().map(|scope| {
            let label = scope.info().label;
            if !rules.off.contains(&scope) {
                return type_tag(label);
            }
            let words = format!("{label}: off in the settings");
            state_chip(words, theme::warning(), 1.0).into_any_element()
        });
        out.push(pill_row(parts).gap_3().into_any_element());
        out
    }

    /// Put the text of the tab in view, with the cursor at a place.
    pub fn show_text(&mut self, line: u32, col: u32, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab.clone();
        let _ = self.app.update(cx, |app, cx| {
            app.set_view_layout(&tab, ViewLayout::Source, cx)
        });
        if let Some(buffer) = self.buffer.upgrade() {
            let at = Position::new(line.saturating_sub(1), col.saturating_sub(1));
            buffer.update(cx, |state, cx| state.set_cursor_position(at, window, cx));
        }
    }

    /// Every problem. A click goes to its line in the text.
    fn problem_list(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rows = self.seen.problems.iter().enumerate().map(|(ix, p)| {
            let (at, col) = (p.line, p.col);
            let words = match at {
                0 => p.text.clone(),
                at => format!("Line {at}: {}", p.text),
            };
            let go = cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                this.show_text(at, col, window, cx)
            });
            div()
                .id(("manifest-problem", ix))
                .py_0p5()
                .when(at > 0, |row| {
                    row.cursor_pointer()
                        .hover(|this| this.bg(theme::hover()))
                        .on_click(go)
                })
                .child(status_line(status(p), &words))
        });
        let rows: Vec<_> = rows.collect();
        let list = div().flex().flex_col().child(section_label("Problems"));
        (!rows.is_empty()).then(|| list.children(rows).into_any_element())
    }

    fn sections(
        &mut self,
        m: &Manifest,
        rules: &Effective,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        vec![
            form_group("Space", self.space(m, window, cx)),
            form_group("Entry", self.entry_module(m, window, cx)),
            form_group("Permissions on the card", self.consent(m, rules)),
            form_group("Permissions: HTTP", self.http(m, window, cx)),
            form_group("Permissions: files", self.files(m, window, cx)),
            form_group("Permissions: programs", self.programs(m, window, cx)),
            form_group("Permissions: Kubiq", self.kubiq(m, cx)),
            form_group("Permissions: selected files", self.picks(m, cx)),
            form_group("Permissions: connections", self.connections(m, window, cx)),
            form_group("Permissions: secrets", self.secrets(m, window, cx)),
            form_group("Permissions: sign-in", self.oidc(m, window, cx)),
            form_group("Permissions: work with agents", self.channel(m, cx)),
            form_group("Permissions: start agents", self.agents(m, window, cx)),
            form_group("Permissions: shell", self.shell(m, window, cx)),
            form_group("Permissions: tools", self.tools(m, window, cx)),
            form_group("Web", self.web(m, window, cx)),
            form_group("Libraries", self.libs(m, window, cx)),
            form_group("Limits", self.limits(m, window, cx)),
        ]
    }
}

impl Render for ManifestForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(buffer) = self.buffer.upgrade() {
            let same = |text: &String| crate::ui::runbook::holds(&buffer, text, cx);
            if !self.text.as_ref().is_some_and(same) {
                self.read(buffer.read(cx).value().to_string());
            }
        }
        self.frame += 1;
        let reads = self.seen.manifest.is_some();
        self.live = self.editable && reads;

        let mut body: Vec<AnyElement> = Vec::new();
        if !self.editable {
            let words = "This manifest is read-only.";
            body.push(status_line(Status::Pending, words));
        }
        if !reads {
            let words = match self.good {
                Some(_) => "The text is not a valid manifest. The form shows the last valid one.",
                None => "The text is not a valid manifest. Correct it in Source.",
            };
            body.push(kit::banner("manifest-broken", Status::Error, words, None));
        }
        if let Some(why) = &self.failed {
            let words = format!("The change was not written: {why}");
            body.push(status_line(Status::Error, &words));
        }
        body.extend(self.problem_list(cx));
        if let Some(m) = self.good.clone() {
            let project = self.project.filter(|_| !m.space.scope.is_app());
            let rules = self.rules.effective(project, &m.space.id);
            body.extend(self.sections(&m, &rules, window, cx));
        }
        // The fields of a row that went go with it.
        let frame = self.frame;
        self.fields.retain(|_, field| field.frame == frame);

        let column = div().max_w(px(760.)).flex().flex_col().gap_4();
        crate::ui::kit::scroll_area_with(
            &self.scroll,
            div()
                .id("space-manifest-form")
                .size_full()
                .overflow_y_scroll()
                .p_4()
                .on_action(cx.listener(|this, _: &SaveFile, window, cx| {
                    // What the field holds is saved too. The window saves the tab after this.
                    this.commit_all(window, cx);
                    cx.propagate();
                }))
                .child(column.children(body)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_button_and_an_emptied_field_take_out_what_they_name() {
        let hosts: Vec<String> = (0..12).map(|n| format!("h{n}.example.com")).collect();
        let path = |n: usize| owned(&["permissions", "http", "hosts", &entry(n)]);
        let start = json!(hosts);
        let list = ["permissions", "http", "hosts"];
        let mut text = manifest_edit::set("manifest = 1\n", &list, &start).unwrap();
        // The button takes 1 out. The fields of 0 and of 10 are empty, and 2 has another text.
        let mut writes = vec![
            (path(1), Value::Null),
            (path(10), Value::Null),
            (path(2), json!("new.example.com")),
            (path(0), Value::Null),
        ];
        in_order(&mut writes);
        for (path, value) in &writes {
            let path: Vec<&str> = path.iter().map(String::as_str).collect();
            text = manifest_edit::set(&text, &path, value).unwrap();
        }
        for (n, host) in hosts.iter().enumerate() {
            let there = text.contains(&format!("\"{host}\""));
            assert_eq!(there, ![0, 1, 2, 10].contains(&n), "{host} in {text}");
        }
        assert!(text.contains("new.example.com"));
    }
}
