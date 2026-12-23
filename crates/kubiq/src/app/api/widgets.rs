//! The request tab's inputs: built once for each tab, filled from the text when the text is ahead
//! of them, and read back into one edit when the user types.

use std::collections::BTreeMap;

use super::*;
use crate::state::api::tab::{Doc, Facet, FileLoad};
use crate::state::api::widgets::{ApiWidgets, PairRow, Table};
use crate::state::node::RootKind;
use kubiq_http::edit::Field;
use kubiq_http::model::{Auth, Body, Pair, Param, ParamKind, Part, PartValue, Variable};

/// What separates the paths of a multipart file part in its field.
const PATHS: &str = ", ";

/// One row as the text has it.
#[derive(Default)]
struct RowText {
    name: String,
    value: String,
    disabled: bool,
    kind: ParamKind,
    files: bool,
    paths: Vec<String>,
    content_type: Option<String>,
    secret: bool,
    extra: Option<String>,
}

impl From<&Pair> for RowText {
    fn from(pair: &Pair) -> Self {
        RowText {
            name: pair.name.clone(),
            value: pair.value.clone(),
            disabled: pair.disabled,
            ..Default::default()
        }
    }
}

/// What the empty value cell says.
fn value_hint(files: bool) -> &'static str {
    match files {
        true => "Paths in the collection's folder, with a comma between",
        false => "Value",
    }
}

/// The paths that a file part's field says. While it says what the text has, they are the text's
/// own.
fn part_paths(field: &str, held: &[String]) -> Vec<String> {
    if field == held.join(PATHS) {
        return held.to_vec();
    }
    field
        .split(PATHS.trim())
        .map(|path| path.trim().to_string())
        .filter(|path| !path.is_empty())
        .collect()
}

/// Whether a row on screen says what a row of the text says.
fn same_row(row: &PairRow, text: &RowText, cx: &App) -> bool {
    let value = row.value.read(cx).value();
    let value = match row.files {
        true => text.files && part_paths(&value, &row.paths) == text.paths,
        false => !text.files && value == text.value,
    };
    value
        && row.name.read(cx).value() == text.name
        && row.disabled == text.disabled
        && row.kind == text.kind
        && row.content_type == text.content_type
        && row.secret == text.secret
}

fn set_input(
    input: &Entity<InputState>,
    value: &str,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    if input.read(cx).value() != value {
        let value = value.to_string();
        input.update(cx, |state, cx| state.set_value(value, window, cx));
    }
}

fn set_editor(
    editor: &Entity<EditorState>,
    value: &str,
    language: &'static str,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    editor.update(cx, |state, cx| {
        if state.language_name() != language {
            state.set_highlighter(language, cx);
        }
        if state.value() != value {
            state.set_value(value.to_string(), window, cx);
        }
    });
}

impl AppState {
    /// Settle the request tabs for this frame: put back the ones a layout names, ask for the files
    /// that nothing asked for, build the inputs, and fill the ones that are behind the text.
    pub(in crate::app) fn build_api_widgets(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        // The Explorer lens draws the section too, and a project's saved mode comes back with no
        // arrival, so the sources are asked for here. Only the first call sends.
        if self.mode_enabled(RailMode::API, cx) || self.section_on(RootKind::Apis, cx) {
            self.ask_api_sources(project);
        }
        self.restore_api_tabs(project);
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let mut ask = Vec::new();
        for tab in &mut open.api.tabs {
            if tab.load == FileLoad::Idle {
                tab.load = FileLoad::Loading;
                ask.push(tab.file.clone());
            }
        }
        let keys: Vec<String> = open.api.tabs.iter().map(|tab| tab.key.clone()).collect();
        let unbuilt: Vec<String> = open
            .api
            .tabs
            .iter()
            .filter(|tab| tab.widgets.is_none())
            .map(|tab| tab.key.clone())
            .collect();
        for file in ask {
            self.ask_api(project, ApiRequest::Open(file));
        }
        for key in unbuilt {
            let widgets = self.api_widgets(window, cx);
            if let Some(tab) = self.api_mut(cx).and_then(|api| api.tab_mut(&key)) {
                tab.widgets = Some(widgets);
            }
        }
        for key in keys {
            self.fill_api_tab(&key, window, cx);
            self.focus_api_tab(&key, window, cx);
        }
    }

    /// Give a tab that was opened by hand the keyboard, once its form is there. A request with no
    /// URL gets the caret in that field.
    fn focus_api_tab(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.api_mut(cx).and_then(|api| api.tab_mut(key)) else {
            return;
        };
        if !tab.wants_focus || tab.load != FileLoad::Ready {
            return;
        }
        let Some(widgets) = &tab.widgets else {
            return;
        };
        tab.wants_focus = false;
        let url = widgets.url.clone();
        let focus = widgets.focus.clone();
        match tab.request().is_some_and(|request| request.url.is_empty()) {
            true => url.update(cx, |state, cx| state.focus(window, cx)),
            false => window.focus(&focus, cx),
        }
    }

    /// The inputs of one tab, empty. A rename changes the tab's key and keeps its inputs, so each
    /// handler finds the tab by the input.
    fn api_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) -> ApiWidgets {
        let url = text_input(window, cx, "https://\u{2026} or a curl command", "");
        let yaml = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("yaml")
                .line_number(true)
                .soft_wrap(false)
        });
        let body = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .line_number(true)
                .soft_wrap(true)
        });
        let raw = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("text")
                .line_number(true)
                .soft_wrap(true)
        });
        let docs = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Notes about this request, as Markdown")
                .auto_grow(4, 400)
        });
        let body_path = text_input(window, cx, "Path in the collection's folder", "");
        let body_type = text_input(window, cx, "Content type", "");
        let auth = [
            text_input(window, cx, "", ""),
            text_input(window, cx, "", ""),
        ];
        let ca_file = text_input(window, cx, "Path of a PEM file on the host", "");

        let mut subs = Vec::new();
        subs.push(
            cx.subscribe(&url, |this, url, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    let text = url.read(cx).value().to_string();
                    // Half a curl command is not a URL to write into the file.
                    if text.trim_start().starts_with("curl ") {
                        return;
                    }
                    if let Some(key) = this.api_key_of(cx, |w| w.url == url) {
                        this.api_form_field(&key, Field::Url(text), cx);
                    }
                }
                InputEvent::PressEnter { .. } => {
                    if let Some(key) = this.api_key_of(cx, |w| w.url == url) {
                        this.send_api(&key, cx);
                    }
                }
                _ => {}
            }),
        );
        subs.push(cx.subscribe(&yaml, |this, yaml, event: &InputEvent, cx| {
            if let InputEvent::Change = event
                && let Some(key) = this.api_key_of(cx, |w| w.yaml == yaml)
            {
                let text = yaml.read(cx).value().to_string();
                if let Some(tab) = this.api_mut(cx).and_then(|api| api.tab_mut(&key))
                    && tab.text != text
                {
                    tab.set_text(text);
                    tab.yaml_seq = tab.seq;
                    tab.error = None;
                }
                this.api_text_changed(&key, cx);
            }
        }));
        subs.push(cx.subscribe(&body, |this, body, event: &InputEvent, cx| {
            if let InputEvent::Change = event
                && let Some(key) = this.api_key_of(cx, |w| w.body == body)
            {
                let text = body.read(cx).value().to_string();
                if let Some(body) = this.api_raw_body(&key, text, cx) {
                    this.api_form_field(&key, Field::Body(body), cx);
                }
            }
        }));
        subs.push(cx.subscribe(&docs, |this, docs, event: &InputEvent, cx| {
            if let InputEvent::Change = event
                && let Some(key) = this.api_key_of(cx, |w| w.docs == docs)
            {
                let text = docs.read(cx).value().to_string();
                this.api_form_edit(&key, &Edit::Docs(text), cx);
            }
        }));
        for input in [&body_path, &body_type] {
            subs.push(cx.subscribe(input, |this, input, event: &InputEvent, cx| {
                if let InputEvent::Change = event
                    && let Some(key) =
                        this.api_key_of(cx, |w| w.body_path == input || w.body_type == input)
                {
                    this.api_file_body_changed(&key, cx);
                }
            }));
        }
        for input in &auth {
            subs.push(cx.subscribe(input, |this, input, event: &InputEvent, cx| {
                if let InputEvent::Change = event
                    && let Some(key) = this.api_key_of(cx, |w| w.auth.contains(&input))
                {
                    this.api_auth_changed(&key, cx);
                }
            }));
        }
        subs.push(
            cx.subscribe(&ca_file, |this, ca_file, event: &InputEvent, cx| {
                if let InputEvent::PressEnter { .. } | InputEvent::Blur = event
                    && let Some(key) = this.api_key_of(cx, |w| w.ca_file == ca_file)
                {
                    let path = ca_file.read(cx).value().to_string();
                    this.set_api_tls(&key, None, Some(path), cx);
                }
            }),
        );
        ApiWidgets {
            focus: cx.focus_handle(),
            split: cx.new(|_| gpui_component::resizable::ResizableState::default()),
            url,
            yaml,
            docs,
            body,
            body_path,
            body_type,
            auth,
            ca_file,
            raw,
            tables: BTreeMap::new(),
            next_row: 0,
            _subscriptions: subs,
        }
    }

    /// The key of the tab an input belongs to.
    fn api_key_of(&self, cx: &App, owns: impl Fn(&ApiWidgets) -> bool) -> Option<String> {
        self.api(cx)?
            .tabs
            .iter()
            .find(|tab| tab.widgets.as_ref().is_some_and(&owns))
            .map(|tab| tab.key.clone())
    }

    // ── Text to form ────────────────────────────────────────────────

    fn fill_api_tab(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.api(cx).and_then(|api| api.tab(key)) else {
            return;
        };
        let Some(widgets) = tab.widgets.as_ref() else {
            return;
        };
        let (seq, answer_seq) = (tab.seq, tab.answer_seq);
        if tab.raw_seq != answer_seq {
            let raw = widgets.raw.clone();
            let (text, language) = match tab.on_screen() {
                Some((_, body)) => (body.text.clone(), body.language),
                None => ("".into(), "text"),
            };
            set_editor(&raw, &text, language, window, cx);
            if let Some(tab) = self.api_mut(cx).and_then(|api| api.tab_mut(key)) {
                tab.raw_seq = answer_seq;
            }
        }
        let Some(tab) = self.api(cx).and_then(|api| api.tab(key)) else {
            return;
        };
        let Some(widgets) = tab.widgets.as_ref() else {
            return;
        };
        match tab.facet {
            Facet::Yaml if tab.yaml_seq != seq => {
                let (yaml, text) = (widgets.yaml.clone(), tab.text.clone());
                set_editor(&yaml, &text, "yaml", window, cx);
                if let Some(tab) = self.api_mut(cx).and_then(|api| api.tab_mut(key)) {
                    tab.yaml_seq = seq;
                }
            }
            Facet::Form if tab.form_seq != seq => {
                match &tab.doc {
                    Doc::Request(_) => self.fill_api_request(key, window, cx),
                    Doc::Environment(_) => self.fill_api_environment(key, window, cx),
                    Doc::Broken(_) => return,
                }
                if let Some(tab) = self.api_mut(cx).and_then(|api| api.tab_mut(key)) {
                    tab.form_seq = seq;
                }
            }
            _ => {}
        }
        self.fill_api_machine_values(key, window, cx);
    }

    fn fill_api_request(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.api(cx).and_then(|api| api.tab(key)) else {
            return;
        };
        let (Some(shown), Some(widgets)) = (tab.shown(), tab.widgets.as_ref()) else {
            return;
        };
        let (url, docs, body) = (
            widgets.url.clone(),
            widgets.docs.clone(),
            widgets.body.clone(),
        );
        let (body_path, body_type) = (widgets.body_path.clone(), widgets.body_type.clone());
        let auth = widgets.auth.clone();
        set_input(&url, &shown.url, window, cx);
        if docs.read(cx).value() != shown.docs {
            docs.update(cx, |state, cx| state.set_value(shown.docs, window, cx));
        }
        let (first, second, labels) = match &shown.auth {
            Auth::Basic { username, password } => (
                username.as_str(),
                password.as_str(),
                ["User name", "Password"],
            ),
            Auth::Bearer { token } => (token.as_str(), "", ["Token", ""]),
            Auth::ApiKey { key, value, .. } => (key.as_str(), value.as_str(), ["Name", "Value"]),
            _ => ("", "", ["", ""]),
        };
        for (input, (value, label)) in auth.iter().zip([(first, labels[0]), (second, labels[1])]) {
            set_input(input, value, window, cx);
            input.update(cx, |state, cx| state.set_placeholder(label, window, cx));
        }
        let mut form = Vec::new();
        let mut parts = Vec::new();
        match &shown.body {
            Body::Raw { kind, text } => {
                let language = match kind {
                    kubiq_http::model::RawKind::Json => "json",
                    kubiq_http::model::RawKind::Xml => "html",
                    _ => "text",
                };
                set_editor(&body, text, language, window, cx);
            }
            Body::Form(list) => form = list.iter().map(RowText::from).collect(),
            Body::Multipart(list) => {
                parts = list
                    .iter()
                    .map(|part| {
                        let (value, files, paths) = match &part.value {
                            PartValue::Text(text) => (text.clone(), false, Vec::new()),
                            PartValue::Files(paths) => (paths.join(PATHS), true, paths.clone()),
                        };
                        RowText {
                            name: part.name.clone(),
                            value,
                            files,
                            paths,
                            disabled: part.disabled,
                            content_type: part.content_type.clone(),
                            ..Default::default()
                        }
                    })
                    .collect()
            }
            Body::File { path, content_type } => {
                set_input(&body_path, path, window, cx);
                set_input(&body_type, content_type, window, cx);
            }
            Body::None => {}
        }
        let params = shown
            .params
            .iter()
            .map(|param| RowText {
                kind: param.kind,
                ..RowText::from(&param.pair)
            })
            .collect();
        let headers = shown.headers.iter().map(RowText::from).collect();
        self.fill_api_table(key, Table::Params, params, window, cx);
        self.fill_api_table(key, Table::Headers, headers, window, cx);
        self.fill_api_table(key, Table::Form, form, window, cx);
        self.fill_api_table(key, Table::Parts, parts, window, cx);
    }

    fn fill_api_environment(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(api) = self.api(cx) else {
            return;
        };
        let Some(tab) = api.tab(key) else {
            return;
        };
        let Some(environment) = tab.environment() else {
            return;
        };
        let rows = environment
            .variables
            .iter()
            .map(|variable| RowText {
                name: variable.name.clone(),
                value: variable.value.clone(),
                disabled: variable.disabled,
                secret: variable.secret,
                extra: Some(tab.machine_value(&variable.name).unwrap_or("").to_string()),
                ..Default::default()
            })
            .collect();
        self.fill_api_table(key, Table::Variables, rows, window, cx);
        if let Some(tab) = self.api_mut(cx).and_then(|api| api.tab_mut(key)) {
            tab.values_stale = true;
        }
    }

    /// This machine's values and the CA file, which are not in the text. A field with the caret in
    /// it is left alone.
    fn fill_api_machine_values(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(api) = self.api(cx) else {
            return;
        };
        let Some(tab) = api.tab(key).filter(|tab| tab.values_stale) else {
            return;
        };
        let Some(widgets) = tab.widgets.as_ref() else {
            return;
        };
        let mut fill: Vec<(Entity<InputState>, String)> = widgets
            .rows(Table::Variables)
            .iter()
            .filter(|row| !row.secret)
            .filter_map(|row| {
                let name = row.name.read(cx).value();
                let value = tab.machine_value(&name).unwrap_or("").to_string();
                Some((row.extra.clone()?, value))
            })
            .collect();
        let ca_file = api
            .environment_at(&tab.file)
            .and_then(|environment| environment.ca_file.clone())
            .unwrap_or_default();
        fill.push((widgets.ca_file.clone(), ca_file));
        for (input, value) in fill {
            if !input.read(cx).focus_handle(cx).is_focused(window) {
                set_input(&input, &value, window, cx);
            }
        }
        if let Some(tab) = self.api_mut(cx).and_then(|api| api.tab_mut(key)) {
            tab.values_stale = false;
        }
    }

    /// Make a table's rows the given ones. A row that is there keeps its inputs, so the caret stays
    /// where it is. When the rows with a name are right already, nothing changes, so a change
    /// elsewhere in the request keeps a row that has no name yet.
    fn fill_api_table(
        &mut self,
        key: &str,
        table: Table,
        rows: Vec<RowText>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let right = self
            .api(cx)
            .and_then(|api| api.tab(key)?.widgets.as_ref())
            .is_some_and(|widgets| {
                let named: Vec<&PairRow> = widgets
                    .rows(table)
                    .iter()
                    .filter(|row| !row.name.read(cx).value().trim().is_empty())
                    .collect();
                named.len() == rows.len()
                    && named
                        .iter()
                        .zip(&rows)
                        .all(|(row, text)| same_row(row, text, cx))
            });
        if right {
            return;
        }
        let held: Vec<(Entity<InputState>, Entity<InputState>)> = self
            .api(cx)
            .and_then(|api| api.tab(key)?.widgets.as_ref())
            .map(|widgets| {
                widgets
                    .rows(table)
                    .iter()
                    .map(|row| (row.name.clone(), row.value.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let count = rows.len();
        for (at, text) in rows.into_iter().enumerate() {
            let Some((name, value)) = held.get(at) else {
                self.push_api_row(key, table, text, window, cx);
                continue;
            };
            set_input(name, &text.name, window, cx);
            set_input(value, &text.value, window, cx);
            let extra = self.api_table_mut(key, table, cx).and_then(|held| {
                let row = held.get_mut(at)?;
                row.disabled = text.disabled;
                row.kind = text.kind;
                row.files = text.files;
                row.paths = text.paths;
                row.content_type = text.content_type;
                row.secret = text.secret;
                row.extra.clone()
            });
            if let Some(extra) = extra {
                extra.update(cx, |state, cx| state.set_masked(text.secret, window, cx));
                if text.secret {
                    set_input(&extra, "", window, cx);
                }
            }
        }
        if let Some(held) = self.api_table_mut(key, table, cx) {
            held.truncate(count);
        }
    }

    fn api_table_mut(&mut self, key: &str, table: Table, cx: &App) -> Option<&mut Vec<PairRow>> {
        let widgets = self.api_mut(cx)?.tab_mut(key)?.widgets.as_mut()?;
        Some(widgets.tables.entry(table).or_default())
    }

    fn push_api_row(
        &mut self,
        key: &str,
        table: Table,
        text: RowText,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = text_input(window, cx, "Name", &text.name);
        let value = text_input(window, cx, value_hint(text.files), &text.value);
        let extra = (table == Table::Variables).then(|| {
            let input = text_input(
                window,
                cx,
                "",
                match text.secret {
                    true => "",
                    false => text.extra.as_deref().unwrap_or(""),
                },
            );
            input.update(cx, |state, cx| state.set_masked(text.secret, window, cx));
            input
        });
        let mut subs = Vec::new();
        for input in [&name, &value] {
            subs.push(
                cx.subscribe(input, move |this, input, event: &InputEvent, cx| {
                    if let InputEvent::Change = event
                        && let Some(key) = this.api_key_of(cx, |w| {
                            w.rows(table)
                                .iter()
                                .any(|row| row.name == input || row.value == input)
                        })
                    {
                        this.api_rows_changed(&key, table, cx);
                    }
                }),
            );
        }
        if let Some(extra) = &extra {
            subs.push(cx.subscribe_in(
                extra,
                window,
                move |this, extra, event: &InputEvent, window, cx| {
                    let entered = matches!(event, InputEvent::PressEnter { .. });
                    if (entered || matches!(event, InputEvent::Blur))
                        && let Some(key) = this.api_key_of(cx, |w| {
                            w.rows(table)
                                .iter()
                                .any(|row| row.extra.as_ref() == Some(extra))
                        })
                    {
                        this.save_api_machine_value(&key, extra, entered, window, cx);
                    }
                },
            ));
        }
        let Some(widgets) = self
            .api_mut(cx)
            .and_then(|api| api.tab_mut(key)?.widgets.as_mut())
        else {
            return;
        };
        widgets.next_row += 1;
        let row = PairRow {
            id: widgets.next_row,
            name,
            value,
            disabled: text.disabled,
            kind: text.kind,
            files: text.files,
            paths: text.paths,
            content_type: text.content_type,
            secret: text.secret,
            extra,
            _subscriptions: subs,
        };
        widgets.tables.entry(table).or_default().push(row);
    }

    // ── Form to text ────────────────────────────────────────────────

    /// Set a field from the form's own input.
    fn api_form_field(&mut self, key: &str, field: Field, cx: &mut Context<Self>) {
        let Some(edit) = self
            .api(cx)
            .and_then(|api| api.tab(key))
            .map(|tab| tab.field(field))
        else {
            return;
        };
        self.api_form_edit(key, &edit, cx);
    }

    /// Write a table's rows into the text. A row with no name is a draft and is left out.
    fn api_rows_changed(&mut self, key: &str, table: Table, cx: &mut Context<Self>) {
        let Some(widgets) = self.api(cx).and_then(|api| api.tab(key)?.widgets.as_ref()) else {
            return;
        };
        let rows: Vec<(&PairRow, Pair)> = widgets
            .rows(table)
            .iter()
            .map(|row| {
                let pair = Pair {
                    name: row.name.read(cx).value().to_string(),
                    value: row.value.read(cx).value().to_string(),
                    disabled: row.disabled,
                };
                (row, pair)
            })
            .filter(|(_, pair)| !pair.name.trim().is_empty())
            .collect();
        let pairs = || rows.iter().map(|(_, pair)| pair.clone()).collect();
        let field = match table {
            Table::Params => Field::Params(
                rows.iter()
                    .map(|(row, pair)| Param {
                        kind: row.kind,
                        pair: pair.clone(),
                    })
                    .collect(),
            ),
            Table::Headers => Field::Headers(pairs()),
            Table::Form => Field::Body(Body::Form(pairs())),
            Table::Parts => Field::Body(Body::Multipart(
                rows.iter()
                    .map(|(row, pair)| Part {
                        name: pair.name.clone(),
                        value: match row.files {
                            true => PartValue::Files(part_paths(&pair.value, &row.paths)),
                            false => PartValue::Text(pair.value.clone()),
                        },
                        content_type: row.content_type.clone(),
                        disabled: pair.disabled,
                    })
                    .collect(),
            )),
            Table::Variables => {
                let list = rows
                    .iter()
                    .map(|(row, pair)| Variable {
                        name: pair.name.clone(),
                        // A secret's value is never in the file.
                        value: match row.secret {
                            true => String::new(),
                            false => pair.value.clone(),
                        },
                        secret: row.secret,
                        disabled: pair.disabled,
                    })
                    .collect();
                self.api_form_edit(key, &Edit::EnvironmentVariables(list), cx);
                return;
            }
        };
        self.api_form_field(key, field, cx);
    }

    /// Add an empty row and put the caret in it.
    pub fn add_api_row(
        &mut self,
        key: &str,
        table: Table,
        kind: ParamKind,
        files: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = RowText {
            kind,
            files,
            extra: Some(String::new()),
            ..Default::default()
        };
        self.push_api_row(key, table, text, window, cx);
        let name = self
            .api_table_mut(key, table, cx)
            .and_then(|rows| rows.last().map(|row| row.name.clone()));
        if let Some(name) = name {
            name.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
    }

    /// Move the caret from a cell of a table to the same column of another row. `down` from the last
    /// row makes a row when `grow` is set. `false` when no cell of the table has the caret.
    pub fn step_api_row(
        &mut self,
        key: &str,
        table: Table,
        down: bool,
        grow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(rows) = self
            .api(cx)
            .and_then(|api| api.tab(key)?.widgets.as_ref())
            .map(|widgets| widgets.rows(table))
        else {
            return false;
        };
        let cells = |row: &PairRow| {
            [
                Some(row.name.clone()),
                Some(row.value.clone()),
                row.extra.clone(),
            ]
        };
        let here = |input: &Entity<InputState>| input.read(cx).focus_handle(cx).is_focused(window);
        let Some((at, column)) = rows.iter().enumerate().find_map(|(at, row)| {
            let column = cells(row)
                .iter()
                .position(|cell| cell.as_ref().is_some_and(here))?;
            Some((at, column))
        }) else {
            return false;
        };
        // Enter in the third field keeps its value, which is the field's own work.
        if grow && column == 2 {
            return false;
        }
        // Enter goes along the row first: the name, then the value.
        let (to, column) = match (grow, column, down) {
            (true, 0, _) => (Some(at), 1),
            (true, _, _) => (Some(at + 1), 0),
            (false, column, true) => (Some(at + 1), column),
            (false, column, false) => (at.checked_sub(1), column),
        };
        let target = to.and_then(|to| rows.get(to)).and_then(|row| {
            // A secret has no value cell.
            let column = match row.secret && column == 1 {
                true => 2,
                false => column,
            };
            cells(row)[column].clone()
        });
        // The new row is of the kind of the one it follows.
        let (kind, files) = (rows[at].kind, rows[at].files);
        match target {
            Some(input) => input.update(cx, |state, cx| state.focus(window, cx)),
            None if grow => self.add_api_row(key, table, kind, files, window, cx),
            None => {}
        }
        true
    }

    /// Change what a row is: a query or a path parameter, a text or a file part.
    pub fn toggle_api_row_kind(
        &mut self,
        key: &str,
        table: Table,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self
            .api_table_mut(key, table, cx)
            .and_then(|rows| rows.iter_mut().find(|row| row.id == id))
        else {
            return;
        };
        if table == Table::Parts {
            row.files = !row.files;
            let (value, files) = (row.value.clone(), row.files);
            value.update(cx, |state, cx| {
                state.set_placeholder(value_hint(files), window, cx)
            });
        } else {
            row.kind = match row.kind {
                ParamKind::Query => ParamKind::Path,
                ParamKind::Path => ParamKind::Query,
            };
        }
        self.api_rows_changed(key, table, cx);
    }

    pub fn remove_api_row(&mut self, key: &str, table: Table, id: u64, cx: &mut Context<Self>) {
        if let Some(rows) = self.api_table_mut(key, table, cx) {
            rows.retain(|row| row.id != id);
        }
        self.api_rows_changed(key, table, cx);
    }

    /// Switch a row on or off.
    pub fn toggle_api_row(&mut self, key: &str, table: Table, id: u64, cx: &mut Context<Self>) {
        if let Some(row) = self
            .api_table_mut(key, table, cx)
            .and_then(|rows| rows.iter_mut().find(|row| row.id == id))
        {
            row.disabled = !row.disabled;
        }
        self.api_rows_changed(key, table, cx);
    }

    /// Make a variable secret or plain. A new secret's value leaves the file.
    pub fn toggle_api_secret(
        &mut self,
        key: &str,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((value, extra, secret)) =
            self.api_table_mut(key, Table::Variables, cx)
                .and_then(|rows| {
                    let row = rows.iter_mut().find(|row| row.id == id)?;
                    row.secret = !row.secret;
                    Some((row.value.clone(), row.extra.clone(), row.secret))
                })
        else {
            return;
        };
        if secret {
            set_input(&value, "", window, cx);
        }
        if let Some(extra) = extra {
            set_input(&extra, "", window, cx);
            extra.update(cx, |state, cx| state.set_masked(secret, window, cx));
        }
        self.api_rows_changed(key, Table::Variables, cx);
    }

    fn api_file_body_changed(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(widgets) = self.api(cx).and_then(|api| api.tab(key)?.widgets.as_ref()) else {
            return;
        };
        let body = Body::File {
            path: widgets.body_path.read(cx).value().to_string(),
            content_type: widgets.body_type.read(cx).value().to_string(),
        };
        self.api_form_field(key, Field::Body(body), cx);
    }

    fn api_auth_changed(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.api(cx).and_then(|api| api.tab(key)) else {
            return;
        };
        let (Some(request), Some(widgets)) = (tab.request(), tab.widgets.as_ref()) else {
            return;
        };
        let [first, second] = &widgets.auth;
        let (first, second) = (
            first.read(cx).value().to_string(),
            second.read(cx).value().to_string(),
        );
        let auth = match &request.auth {
            Auth::Basic { .. } => Auth::Basic {
                username: first,
                password: second,
            },
            Auth::Bearer { .. } => Auth::Bearer { token: first },
            Auth::ApiKey { place, .. } => Auth::ApiKey {
                key: first,
                value: second,
                place: *place,
            },
            _ => return,
        };
        self.api_form_edit(key, &Edit::Auth(auth), cx);
    }

    /// Commit a variable's third field. This machine's value is kept on Enter and when the caret
    /// leaves. A secret is kept on Enter or Save alone, and its field is then empty again.
    pub fn save_api_machine_value(
        &mut self,
        key: &str,
        extra: &Entity<InputState>,
        entered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, source, environment)) = self.api_environment_of(key, cx) else {
            return;
        };
        let Some(tab) = self.api(cx).and_then(|api| api.tab(key)) else {
            return;
        };
        let Some(row) = tab.widgets.as_ref().and_then(|widgets| {
            widgets
                .rows(Table::Variables)
                .iter()
                .find(|row| row.extra.as_ref() == Some(extra))
        }) else {
            return;
        };
        let name = row.name.read(cx).value().trim().to_string();
        let value = extra.read(cx).value().to_string();
        let secret = row.secret;
        let changed = match secret {
            true => entered && !value.is_empty(),
            false => value != tab.machine_value(&name).unwrap_or(""),
        };
        if name.is_empty() || !changed {
            return;
        }
        let value = Some(value).filter(|value| !value.is_empty());
        self.set_api_value(source, environment, name, secret, value, cx);
        if secret {
            set_input(extra, "", window, cx);
        }
    }
}
