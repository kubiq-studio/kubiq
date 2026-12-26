//! The form over `space.toml`. It edits the text buffer of the source editor, so the form and the
//! text are two views of one file.
//!
//! The text is the only truth. The form reads it with [`diagnose`], and each edit changes one key of
//! it with [`manifest_edit::set`], so the comments and the order of the file stay. A text field
//! commits on Enter and when it loses the keyboard. A choice commits at once.

use std::collections::HashMap;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    WeakEntity, Window, div, px, relative,
};
use gpui_component::IconName;
use gpui_component::input::{InputEvent, InputState};
use kubiq_spaces::manifest::{Access, Limits, Manifest, Proc, Scope};
use kubiq_spaces::manifest_edit::{self, Diagnosis, diagnose, entry};
use kubiq_spaces::permissions::PermissionRow;
use kubiq_spaces::scopes::{Effective, wanted};
use kubiq_spaces::work::{Problem, Severity};
use kubiq_spaces::{api, manifest};
use serde_json::{Value, json};

use crate::theme::{self, Family, Role};
use crate::ui::kit::{
    self, Status, Width, check_box_if, choice_group, form_group, ghost_button, icon_button,
    label_block, mono, pill_row, section_label, section_note, state_chip, status_line,
    text_field_with, type_tag,
};
use crate::ui::spaces::code::SaveSource;
use crate::ui::spaces::editor::{After, MANIFEST, SourceEditor};
use crate::ui::spaces::settings::ask_line;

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
    editor: WeakEntity<SourceEditor>,
    /// The text that was read last, and what it says.
    text: Option<String>,
    seen: Diagnosis,
    /// The last manifest that read. The form shows it while the text does not read.
    good: Option<Manifest>,
    /// The form can write: the space is a folder, and its manifest reads.
    live: bool,
    fields: HashMap<String, Field>,
    frame: u64,
    /// Why the last change was not written.
    failed: Option<String>,
}

/// What stands in the place of the text while the user has the form in view. The form lives as long
/// as the editor, in [`SourceEditor::form`].
pub fn manifest_editor(
    editor: &mut SourceEditor,
    _: &mut Window,
    cx: &mut Context<SourceEditor>,
) -> AnyElement {
    let this = cx.entity();
    let form = editor
        .form
        .get_or_insert_with(|| cx.new(|cx| ManifestForm::new(&this, cx)));
    form.clone().into_any_element()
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

/// The box around one folder, one program or one library.
fn boxed(rows: Vec<AnyElement>) -> AnyElement {
    div()
        .w(relative(1.))
        .p_3()
        .flex()
        .flex_col()
        .gap_3()
        .bg(theme::surface())
        .border_l(px(theme::accent_edge()))
        .border_color(theme::border_focus())
        .children(rows)
        .into_any_element()
}

impl ManifestForm {
    pub fn new(editor: &Entity<SourceEditor>, cx: &mut Context<Self>) -> Self {
        cx.observe(editor, |_, _, cx| cx.notify()).detach();
        ManifestForm {
            editor: editor.downgrade(),
            text: None,
            seen: Diagnosis::default(),
            good: None,
            live: false,
            fields: HashMap::new(),
            frame: 0,
            failed: None,
        }
    }

    /// The field at a path such as `space/id`, when the form shows it.
    pub fn input(&self, key: &str) -> Option<&Entity<InputState>> {
        self.fields.get(key).map(|field| &field.input)
    }

    pub fn problems(&self) -> &[Problem] {
        &self.seen.problems
    }

    /// What the user will be asked, for the text as it is now.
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

    /// Write one key into the text of the editor.
    fn write(
        &mut self,
        path: &[String],
        value: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor.upgrade().filter(|_| self.live) else {
            return;
        };
        let Some(text) = editor.read(cx).manifest_text(cx) else {
            return;
        };
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        match manifest_edit::set(&text, &path, value) {
            Ok(new) => {
                self.failed = None;
                if new != text {
                    editor.update(cx, |editor, cx| editor.set_manifest_text(new, window, cx));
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
        id: &'static str,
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
        let id = SharedString::from(format!("manifest-{}", path.join("/")));
        let flip = cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
            let value = if on { Value::Null } else { json!(true) };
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
        const ID: &str = "Lower-case words joined with dots. The rules and the data go by it.";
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
                "What the space does",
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
        rows.into()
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
        let mut out = Vec::new();
        for (ix, fs) in m.permissions.fs.iter().enumerate() {
            let row = under(&base, entry(ix));
            let path = under(&row, "root");
            let root = self.field(path, How::Must, &fs.root, "$project", window, cx);
            let write = self.tick(under(&row, "write"), fs.write, cx);
            let note = "`$project`, `$home/\u{2026}` or an absolute path.";
            let mut rows = vec![line("Folder", note, root, Vec::new())];
            let note = "The space can also change and make files there.";
            rows.push(line("Write", note, write, Vec::new()));
            rows.extend(self.remove(&row, "Remove the folder", cx));
            out.push(boxed(rows));
        }
        let next = under(&base, entry(m.permissions.fs.len()));
        let row = json!({"root": "$project"});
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
                "The script calls the program by this name.",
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
        rows.extend(self.remove(row, "Remove the program", cx));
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
        let note =
            "The projects that the space sees. Tasks and agents are those of these projects.";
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
            ];
            let chosen = usize::from(now.agents.is_some());
            let agents = self.choice("manifest-kubiq-agents", agents, chosen, cx);
            let note = "Their names, activity and models. Not what they say.";
            rows.push(line("Agents", note, agents, Vec::new()));
        }
        rows.extend(self.faults("permissions.kubiq", &[]));
        rows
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
            let note = "The script imports it by this name.";
            let mut rows = vec![
                line("Name", note, title, Vec::new()),
                line("File", "", file, Vec::new()),
                line("SHA-256", "", hash, Vec::new()),
            ];
            rows.extend(self.faults(&format!("libs.{name}"), &[]));
            rows.extend(self.remove(&row, "Remove the library", cx));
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
            let pin = cx.listener(|this, _, window, cx| {
                this.commit_all(window, cx);
                let _ = this.editor.update(cx, |editor, cx| {
                    editor.save_all(After::Pin, window, cx);
                });
            });
            let pin = ghost_button("manifest-pin", None, "Pin", pin);
            let pin = div().flex().child(pin).into_any_element();
            let note = "Saves every file, and writes the hash of each library.";
            out.push(line("Pin the libraries", note, pin, Vec::new()));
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
            let words = "Correct the errors to see what the user will be asked.";
            return vec![section_note(words)];
        }
        if self.seen.asks.is_empty() {
            let words = "Nothing. The space asks for no permission.";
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

    /// Every problem. A click goes to its line in the text.
    fn problem_list(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rows = self.seen.problems.iter().enumerate().map(|(ix, p)| {
            let (at, col) = (p.line, p.col);
            let words = match at {
                0 => p.text.clone(),
                at => format!("Line {at}: {}", p.text),
            };
            let go = cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                let _ = this.editor.update(cx, |editor, cx| {
                    editor.show_form(false, cx);
                    editor.go(MANIFEST.into(), at, col, window, cx);
                });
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
            form_group("What the user will be asked", self.consent(m, rules)),
            form_group("Permissions: HTTP", self.http(m, window, cx)),
            form_group("Permissions: files", self.files(m, window, cx)),
            form_group("Permissions: programs", self.programs(m, window, cx)),
            form_group("Permissions: Kubiq", self.kubiq(m, cx)),
            form_group("Web", self.web(m, window, cx)),
            form_group("Libraries", self.libs(m, window, cx)),
            form_group("Limits", self.limits(m, window, cx)),
        ]
    }
}

/// What the settings say about the space that is edited, under the project that it runs in.
fn rules(editor: &SourceEditor, id: &str, cx: &App) -> Effective {
    let hub = editor.hub.read(cx);
    let project = match hub.front() {
        Some(space) => space.read(cx).project,
        None => hub.project(),
    };
    hub.effective(project, id)
}

impl Render for ManifestForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor = self.editor.upgrade();
        let text = editor.as_ref().and_then(|e| e.read(cx).manifest_text(cx));
        self.read(text.unwrap_or_default());
        self.frame += 1;
        let editable = editor.as_ref().is_some_and(|e| e.read(cx).is_editable());
        let reads = self.seen.manifest.is_some();
        self.live = editable && reads;

        let mut body: Vec<AnyElement> = Vec::new();
        if !editable {
            let words = "This manifest is read-only.";
            body.push(status_line(Status::Pending, words));
        }
        if !reads {
            let words = match self.good {
                Some(_) => "The text does not read. The form shows the last text that did.",
                None => "The text does not read. Correct it in the text view.",
            };
            body.push(kit::banner("manifest-broken", Status::Error, words, None));
        }
        if let Some(why) = &self.failed {
            let words = format!("The change was not written: {why}");
            body.push(status_line(Status::Error, &words));
        }
        body.extend(self.problem_list(cx));
        if let (Some(m), Some(editor)) = (self.good.clone(), editor) {
            let rules = rules(editor.read(cx), &m.space.id, cx);
            body.extend(self.sections(&m, &rules, window, cx));
        }
        // The fields of a row that went go with it.
        let frame = self.frame;
        self.fields.retain(|_, field| field.frame == frame);

        let column = div().max_w(px(760.)).flex().flex_col().gap_4();
        crate::ui::kit::scroll_area(
            div()
                .id("space-manifest-form")
                .size_full()
                .overflow_y_scroll()
                .p_4()
                .on_action(cx.listener(|this, _: &SaveSource, window, cx| {
                    // What the field holds is saved too. The editor takes the key after this.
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
