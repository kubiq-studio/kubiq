//! One tab over a file of an API source: a request or an environment.
//!
//! **The YAML text is the truth.** The form is read from the text, a form change is one
//! `kubiq_http::edit` on the text, and a YAML change reads the form again. An edit that the engine
//! refuses leaves the text as it was. The API lens has its own tab, and does not share the buffer
//! of an IDE file tab.
//!
//! [`ApiTab::seq`] counts the text's versions. The form's inputs and the YAML editor each record the
//! version they were filled from, so the one that is behind is filled again when it is on screen.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use kubiq_http::edit::{self, Edit, Field};
use kubiq_http::model::{Auth, Body, Environment, Example, Request, SavedResponse};
use kubiq_http::read;
use kubiq_proto::api::{
    ApiFile, Exchange, HistoryRow, Layer, OpenedFile, SaveRefusal, SendFailure, SendSpec,
    VariableView,
};
use kubiq_proto::ids::{ApiHistoryId, ApiSendId};

use super::body::{BodyKind, BodyView};
use super::widgets::ApiWidgets;
use super::{ApiAction, api_key, is_environment};

/// Which view of the text the tab draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Facet {
    #[default]
    Form,
    Yaml,
}

/// The request form's subtabs, in the order they are drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pane {
    #[default]
    Params,
    Headers,
    Body,
    Auth,
    Docs,
}

impl Pane {
    pub const ALL: [Pane; 5] = [
        Pane::Params,
        Pane::Headers,
        Pane::Body,
        Pane::Auth,
        Pane::Docs,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Pane::Params => "Params",
            Pane::Headers => "Headers",
            Pane::Body => "Body",
            Pane::Auth => "Auth",
            Pane::Docs => "Docs",
        }
    }
}

/// The response area's subtabs, in the order they are drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Answer {
    #[default]
    Body,
    Headers,
    Sent,
    History,
}

impl Answer {
    pub const ALL: [Answer; 4] = [Answer::Body, Answer::Headers, Answer::Sent, Answer::History];

    pub fn label(self) -> &'static str {
        match self {
            Answer::Body => "Body",
            Answer::Headers => "Headers",
            Answer::Sent => "Sent",
            Answer::History => "History",
        }
    }
}

/// How far the file has got.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FileLoad {
    /// Nothing asked yet: a tab that a saved layout names.
    #[default]
    Idle,
    Loading,
    Ready,
    Failed(String),
}

/// What the text holds.
#[derive(Clone, Debug, PartialEq)]
pub enum Doc {
    Request(Box<Request>),
    Environment(Environment),
    /// The text cannot be read. Why.
    Broken(String),
}

/// A send that has not been answered.
#[derive(Clone, Debug)]
pub struct Running {
    pub id: ApiSendId,
    pub spec: SendSpec,
    pub confirmed: bool,
    pub started: Instant,
}

/// The answer to the last send.
#[derive(Clone)]
pub enum Outcome {
    /// `body` was made ready off the main thread, before the answer got here.
    Answered {
        exchange: Box<Exchange>,
        body: BodyView,
    },
    /// The send that failed is kept, so a question that was closed can be asked again.
    Failed {
        failure: SendFailure,
        spec: SendSpec,
        confirmed: bool,
    },
}

/// A history row on screen instead of the last answer.
#[derive(Clone)]
pub struct Viewing {
    pub id: ApiHistoryId,
    /// `None` until it is read.
    pub result: Option<Result<(Box<Exchange>, BodyView), String>>,
}

pub struct ApiTab {
    pub key: String,
    pub file: ApiFile,
    pub load: FileLoad,
    pub text: String,
    /// The text as the file holds it.
    pub saved: String,
    pub revision: String,
    /// The text of the save that has not been answered.
    pub saving: Option<String>,
    pub doc: Doc,
    pub example: Option<usize>,
    pub facet: Facet,
    pub pane: Pane,
    /// Why the last change was refused, or the last save failed.
    pub error: Option<String>,
    /// What the file holds now, when it changed under this tab.
    pub conflict: Option<OpenedFile>,
    /// The file is gone, and the tab holds changes.
    pub gone: bool,
    pub variables: Vec<VariableView>,
    /// What the variables were asked for last. Another answer is late.
    pub asked: Option<SendSpec>,
    /// The debounce of that question: only the last timer asks.
    pub ask_epoch: u64,
    pub running: Option<Running>,
    pub outcome: Option<Outcome>,
    pub answer: Answer,
    /// The JSON body is drawn as text.
    pub raw: bool,
    /// The JSON tree nodes that are shut.
    pub shut: HashSet<usize>,
    /// The JSON tree nodes on screen. Kept, because a large body has many.
    pub json_rows: Arc<Vec<usize>>,
    pub json_selected: Option<usize>,
    /// `None` until the host says.
    pub history: Option<Vec<HistoryRow>>,
    pub viewing: Option<Viewing>,
    pub seq: u64,
    pub form_seq: u64,
    pub yaml_seq: u64,
    /// This machine's values arrived after the environment form was filled.
    pub values_stale: bool,
    /// Counts the responses, so the raw text is filled once for each.
    pub answer_seq: u64,
    pub raw_seq: u64,
    /// The tab was opened by hand and takes the keyboard when its form is there.
    pub wants_focus: bool,
    pub widgets: Option<ApiWidgets>,
}

impl ApiTab {
    pub fn new(file: ApiFile) -> Self {
        Self {
            key: api_key(&file),
            file,
            load: FileLoad::Idle,
            text: String::new(),
            saved: String::new(),
            revision: String::new(),
            saving: None,
            doc: Doc::Broken(String::new()),
            example: None,
            facet: Facet::default(),
            pane: Pane::default(),
            error: None,
            conflict: None,
            gone: false,
            variables: Vec::new(),
            asked: None,
            ask_epoch: 0,
            running: None,
            outcome: None,
            answer: Answer::default(),
            raw: false,
            shut: HashSet::new(),
            json_rows: Arc::default(),
            json_selected: None,
            history: None,
            viewing: None,
            seq: 1,
            form_seq: 0,
            yaml_seq: 0,
            values_stale: false,
            answer_seq: 0,
            raw_seq: 0,
            wants_focus: false,
            widgets: None,
        }
    }

    pub fn is_environment(&self) -> bool {
        is_environment(&self.file.path)
    }

    /// Whether the text differs from the file.
    pub fn dirty(&self) -> bool {
        self.gone || self.text != self.saved
    }

    /// The name the tab shows: the one in the file, else the file's own.
    pub fn title(&self) -> String {
        let name = match &self.doc {
            Doc::Request(request) => request.name.as_str(),
            Doc::Environment(environment) => environment.name.as_str(),
            Doc::Broken(_) => "",
        };
        match name.trim() {
            "" => super::file_stem(&self.file.path).to_string(),
            name => name.to_string(),
        }
    }

    pub fn request(&self) -> Option<&Request> {
        match &self.doc {
            Doc::Request(request) => Some(request),
            _ => None,
        }
    }

    pub fn environment(&self) -> Option<&Environment> {
        match &self.doc {
            Doc::Environment(environment) => Some(environment),
            _ => None,
        }
    }

    /// The request as the form draws it: the chosen example over the request.
    pub fn shown(&self) -> Option<Request> {
        self.request()
            .map(|request| request.with_example(self.example))
    }

    /// Replace the text and read it again. Every view of it is then behind.
    pub fn set_text(&mut self, text: String) {
        self.text = text;
        self.seq += 1;
        self.doc = match self.is_environment() {
            true => match read::environment(&self.text) {
                Ok(environment) => Doc::Environment(environment),
                Err(error) => Doc::Broken(error.to_string()),
            },
            false => match read::request(&self.text) {
                Ok(request) => Doc::Request(Box::new(request)),
                Err(error) => Doc::Broken(error.to_string()),
            },
        };
        let examples = self.request().map_or(0, |request| request.examples.len());
        if self.example.is_some_and(|at| at >= examples) {
            self.example = None;
        }
    }

    /// Make one change to the text. A refusal is kept in [`Self::error`], and the text stays.
    pub fn edit(&mut self, change: &Edit) -> bool {
        match edit::apply(&self.text, change) {
            Ok(text) => {
                self.error = None;
                if text != self.text {
                    self.set_text(text);
                }
                true
            }
            Err(error) => {
                self.error = Some(error.to_string());
                // The form shows what was typed and the text does not hold it: fill it again.
                self.form_seq = 0;
                false
            }
        }
    }

    /// A change that the form's own inputs made: they already show it.
    pub fn edit_from_form(&mut self, change: &Edit) -> bool {
        let done = self.edit(change);
        if done {
            self.form_seq = self.seq;
        }
        done
    }

    /// Set a field of the request, or of the chosen example.
    pub fn field(&self, field: Field) -> Edit {
        Edit::Field {
            example: self.example,
            field,
        }
    }

    /// Fill the request from a parsed curl command: everything the command says. The name, the
    /// docs and the examples stay.
    pub fn take_curl(&mut self, curl: Request) -> bool {
        let mut changes = vec![
            self.field(Field::Method(curl.method)),
            self.field(Field::Url(curl.url)),
            self.field(Field::Params(curl.params)),
            self.field(Field::Headers(curl.headers)),
            self.field(Field::Body(curl.body)),
        ];
        // An example has no auth of its own.
        if self.example.is_none() {
            changes.push(Edit::Auth(curl.auth));
        }
        let before = self.text.clone();
        for change in &changes {
            if !self.edit(change) {
                // All of it or nothing.
                let error = self.error.take();
                self.set_text(before);
                self.error = error;
                return false;
            }
        }
        true
    }

    // ── The file ────────────────────────────────────────────────────

    /// The host's answer to `Open`. A tab with changes keeps them: when the file differs from what
    /// the changes started from, the difference becomes the conflict.
    pub fn opened(&mut self, result: Result<OpenedFile, String>) {
        match result {
            Ok(opened) => {
                let first = self.load != FileLoad::Ready;
                self.load = FileLoad::Ready;
                self.gone = false;
                if first || !self.dirty() {
                    self.take_file(opened);
                } else if opened.text == self.saved {
                    self.revision = opened.revision;
                    self.conflict = None;
                } else if let Some(text) = self.renamed(&opened.text) {
                    self.saved = opened.text;
                    self.revision = opened.revision;
                    self.conflict = None;
                    self.set_text(text);
                } else {
                    self.conflict = Some(opened);
                }
            }
            Err(reason) if self.load == FileLoad::Ready => self.error = Some(reason),
            Err(reason) => self.load = FileLoad::Failed(reason),
        }
    }

    /// This tab's text with the name that the file has now, when the name is all that changed in the
    /// file and the tab did not change it too. The host writes the name as part of a rename.
    fn renamed(&self, file: &str) -> Option<String> {
        if self.is_environment() {
            return None;
        }
        let name = read::request(file).ok()?.name;
        if read::request(&self.saved).ok()?.name != self.request()?.name {
            return None;
        }
        let rename = Edit::Name(name);
        (edit::apply(&self.saved, &rename).ok()? == file).then_some(())?;
        edit::apply(&self.text, &rename).ok()
    }

    /// Show the file as it is, and lose what the tab held.
    pub fn take_file(&mut self, opened: OpenedFile) {
        self.saved = opened.text.clone();
        self.revision = opened.revision;
        self.conflict = None;
        self.error = None;
        if self.text != opened.text || self.seq == 1 {
            self.set_text(opened.text);
        }
    }

    /// The host's answer to `Save`.
    pub fn save_answered(&mut self, result: Result<String, SaveRefusal>) {
        let Some(sent) = self.saving.take() else {
            return;
        };
        match result {
            Ok(revision) => {
                self.saved = sent;
                self.revision = revision;
                self.conflict = None;
                self.error = None;
            }
            Err(SaveRefusal::Changed(opened)) => self.conflict = Some(opened),
            Err(SaveRefusal::Failed(reason)) => self.error = Some(reason),
        }
    }

    // ── A send ──────────────────────────────────────────────────────

    /// What the tab would send now.
    pub fn spec(&self, environment: Option<String>) -> SendSpec {
        SendSpec {
            file: self.file.clone(),
            text: Some(self.text.clone()),
            example: self.example,
            environment,
        }
    }

    /// Take the answer to a send. `false` for an answer to an older one, which is dropped.
    pub fn done(
        &mut self,
        id: ApiSendId,
        result: Result<(Box<Exchange>, BodyView), SendFailure>,
    ) -> bool {
        if self.running.as_ref().is_none_or(|running| running.id != id) {
            return false;
        }
        let Some(running) = self.running.take() else {
            return false;
        };
        self.viewing = None;
        self.outcome = Some(match result {
            Ok((exchange, body)) => {
                if self.answer == Answer::History {
                    self.answer = Answer::Body;
                }
                Outcome::Answered { exchange, body }
            }
            Err(failure) => Outcome::Failed {
                failure,
                spec: running.spec,
                confirmed: running.confirmed,
            },
        });
        self.new_answer();
        true
    }

    /// The response area shows something else: its tree and its raw text start again.
    pub fn new_answer(&mut self) {
        self.answer_seq += 1;
        self.json_selected = None;
        self.shut = match self.on_screen() {
            Some((_, body)) => body.shut.clone(),
            None => HashSet::new(),
        };
        self.fill_json_rows();
    }

    fn fill_json_rows(&mut self) {
        self.json_rows = Arc::new(match self.on_screen().map(|(_, body)| &body.kind) {
            Some(BodyKind::Json(tree)) => tree.rows(&self.shut),
            _ => Vec::new(),
        });
    }

    /// Open or shut a container of the JSON tree.
    pub fn toggle_json(&mut self, node: usize) {
        if !self.shut.remove(&node) {
            self.shut.insert(node);
        }
        self.fill_json_rows();
    }

    /// The exchange the response area draws, and its body.
    pub fn on_screen(&self) -> Option<(&Exchange, &BodyView)> {
        match (&self.viewing, &self.outcome) {
            (Some(viewing), _) => match &viewing.result {
                Some(Ok((exchange, body))) => Some((exchange, body)),
                _ => None,
            },
            (None, Some(Outcome::Answered { exchange, body })) => Some((exchange, body)),
            _ => None,
        }
    }

    // ── Examples ────────────────────────────────────────────────────

    /// The entries of the example picker: the request, each example, and what changes them.
    pub fn example_entries(&self) -> Vec<ApiAction> {
        let Some(request) = self.request() else {
            return Vec::new();
        };
        let mut out = vec![ApiAction::Example {
            at: None,
            name: "No example".to_string(),
            chosen: self.example.is_none(),
        }];
        out.extend(
            request
                .examples
                .iter()
                .enumerate()
                .map(|(at, example)| ApiAction::Example {
                    at: Some(at),
                    name: example.name.clone(),
                    chosen: self.example == Some(at),
                }),
        );
        out.extend([ApiAction::Separator, ApiAction::AddExample]);
        if self.example.is_some() {
            out.extend([ApiAction::RenameExample, ApiAction::RemoveExample]);
        }
        out
    }

    /// Add an example that holds what the form shows, and choose it.
    pub fn add_example(&mut self) -> bool {
        let (Some(request), Some(shown)) = (self.request(), self.shown()) else {
            return false;
        };
        let at = request.examples.len();
        let example = Example {
            name: free_name(request, "Example"),
            method: Some(shown.method),
            url: Some(shown.url),
            headers: Some(shown.headers),
            params: Some(shown.params),
            body: Some(shown.body),
            response: None,
        };
        let done = self.edit(&Edit::AddExample(example));
        if done {
            self.example = Some(at);
        }
        done
    }

    /// Write the answer on screen into a new example, with the fields the request was sent with.
    pub fn save_example(&mut self, name: &str) -> bool {
        let (Some(request), Some(shown), Some(response)) =
            (self.request(), self.shown(), self.example_response())
        else {
            return false;
        };
        let at = request.examples.len();
        let example = Example {
            name: name.to_string(),
            method: Some(shown.method),
            url: Some(shown.url),
            headers: Some(shown.headers),
            params: Some(shown.params),
            body: Some(shown.body),
            response: Some(response),
        };
        let done = self.edit(&Edit::AddExample(example));
        if done {
            self.example = Some(at);
        }
        done
    }

    /// Whether an example can keep the last answer. Asked on each frame, so it copies nothing.
    pub fn can_save_example(&self) -> bool {
        matches!(&self.outcome, Some(Outcome::Answered { body, .. })
            if !body.cut
                && body.utf8
                && !matches!(body.kind, BodyKind::Image(_) | BodyKind::Binary))
    }

    /// The last answer as an example keeps it. `None` when the body is not text, or not all here.
    pub fn example_response(&self) -> Option<SavedResponse> {
        let Some(Outcome::Answered { exchange, body }) = &self.outcome else {
            return None;
        };
        self.can_save_example().then_some(())?;
        let response = &exchange.response;
        let body_type = match &body.kind {
            BodyKind::Json(_) => "json",
            BodyKind::Text => match body.language {
                "html" => "html",
                _ if super::body::header(&response.headers, "content-type")
                    .is_some_and(|value| value.contains("xml")) =>
                {
                    "xml"
                }
                _ => "text",
            },
            BodyKind::Empty => "text",
            BodyKind::Image(_) | BodyKind::Binary => return None,
        };
        Some(SavedResponse {
            status: Some(response.status),
            status_text: response.status_text.clone(),
            headers: response.headers.clone(),
            body_type: body_type.to_string(),
            body: String::from_utf8(response.body.clone()).ok()?,
        })
    }

    /// The name offered for a new example.
    pub fn free_example_name(&self) -> String {
        self.request()
            .map_or_else(String::new, |request| free_name(request, "Response"))
    }

    // ── Variables ───────────────────────────────────────────────────

    /// This machine's value of an environment's variable, from the last answer.
    pub fn machine_value(&self, name: &str) -> Option<&str> {
        self.variables
            .iter()
            .find(|view| view.name == name && view.layer == Some(Layer::Machine))
            .and_then(|view| view.value.as_deref())
    }

    /// The question whose answer holds this machine's values of an environment: a request, never
    /// sent, that uses every one of its variables. The contract has no direct one.
    pub fn machine_values_spec(&self) -> Option<SendSpec> {
        let environment = self.environment()?;
        let url: String = environment
            .variables
            .iter()
            .filter(|variable| !variable.secret && !variable.name.trim().is_empty())
            .map(|variable| format!("{{{{{}}}}}", variable.name))
            .collect();
        (!url.is_empty()).then(|| SendSpec {
            file: self.file.clone(),
            text: Some(edit::new_request("Values", "GET", &url, 1)),
            example: None,
            environment: Some(environment.name.clone()),
        })
    }

    /// Take the answer about the variables. A late one is dropped.
    pub fn take_variables(
        &mut self,
        spec: &SendSpec,
        result: Result<Vec<VariableView>, String>,
    ) -> bool {
        if self.asked.as_ref() != Some(spec) {
            return false;
        }
        self.variables = result.unwrap_or_default();
        // The machine's values are inputs of the environment form.
        self.values_stale = self.is_environment();
        true
    }
}

/// The body kinds the form offers, in the order they are drawn.
pub const BODY_KINDS: [&str; 7] = ["None", "JSON", "Text", "XML", "Form", "Multipart", "File"];

/// The place of a body in [`BODY_KINDS`].
pub fn body_kind(body: &Body) -> usize {
    use kubiq_http::model::RawKind;
    match body {
        Body::None => 0,
        Body::Raw { kind, .. } => match kind {
            RawKind::Json => 1,
            RawKind::Text | RawKind::Sparql => 2,
            RawKind::Xml => 3,
        },
        Body::Form(_) => 4,
        Body::Multipart(_) => 5,
        Body::File { .. } => 6,
    }
}

/// The auth kinds the form offers, in the order they are drawn.
pub const AUTH_KINDS: [&str; 5] = ["Inherit", "None", "Basic", "Bearer", "API key"];

/// The place of an auth in [`AUTH_KINDS`]. `None` for one that Kubiq cannot send.
pub fn auth_kind(auth: &Auth) -> Option<usize> {
    Some(match auth {
        Auth::Inherit => 0,
        Auth::None => 1,
        Auth::Basic { .. } => 2,
        Auth::Bearer { .. } => 3,
        Auth::ApiKey { .. } => 4,
        Auth::Unsupported(_) => return None,
    })
}

/// An empty auth of a kind.
pub fn auth_of(kind: usize) -> Auth {
    let empty = String::new;
    match kind {
        0 => Auth::Inherit,
        1 => Auth::None,
        2 => Auth::Basic {
            username: empty(),
            password: empty(),
        },
        3 => Auth::Bearer { token: empty() },
        _ => Auth::ApiKey {
            key: empty(),
            value: empty(),
            place: kubiq_http::model::KeyPlace::Header,
        },
    }
}

/// The body after a change of its kind. Raw text stays, and form fields become parts and back.
pub fn body_as(body: &Body, kind: usize) -> Body {
    use kubiq_http::model::{Pair, Part, PartValue, RawKind};
    let text = match body {
        Body::Raw { text, .. } => text.clone(),
        _ => String::new(),
    };
    let raw = |kind| Body::Raw {
        kind,
        text: text.clone(),
    };
    match kind {
        1 => raw(RawKind::Json),
        2 => raw(RawKind::Text),
        3 => raw(RawKind::Xml),
        4 => Body::Form(match body {
            Body::Form(list) => list.clone(),
            Body::Multipart(parts) => parts
                .iter()
                .filter_map(|part| match &part.value {
                    PartValue::Text(value) => Some(Pair {
                        name: part.name.clone(),
                        value: value.clone(),
                        disabled: part.disabled,
                    }),
                    PartValue::Files(_) => None,
                })
                .collect(),
            _ => Vec::new(),
        }),
        5 => Body::Multipart(match body {
            Body::Multipart(parts) => parts.clone(),
            Body::Form(list) => list
                .iter()
                .map(|pair| Part {
                    name: pair.name.clone(),
                    value: PartValue::Text(pair.value.clone()),
                    content_type: None,
                    disabled: pair.disabled,
                })
                .collect(),
            _ => Vec::new(),
        }),
        6 => match body {
            Body::File { .. } => body.clone(),
            _ => Body::File {
                path: String::new(),
                content_type: String::new(),
            },
        },
        _ => Body::None,
    }
}

/// `stem`, or `stem 2`, `stem 3` … when an example has the name.
fn free_name(request: &Request, stem: &str) -> String {
    (1..)
        .map(|n| match n {
            1 => stem.to_string(),
            n => format!("{stem} {n}"),
        })
        .find(|name| request.examples.iter().all(|example| example.name != *name))
        .unwrap_or_else(|| stem.to_string())
}
