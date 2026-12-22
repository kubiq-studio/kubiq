//! What Kubiq reads out of an OpenCollection file. A field here is a field Kubiq draws or sends;
//! everything else stays in the file's text and is named in [`Request::notes`] when it matters.

use serde::{Deserialize, Serialize};

/// A header, a query or path parameter, or a form field.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pair {
    pub name: String,
    pub value: String,
    #[serde(default)]
    pub disabled: bool,
}

impl Pair {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
            disabled: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParamKind {
    #[default]
    Query,
    /// A `:name` segment of the URL.
    Path,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Param {
    pub kind: ParamKind,
    pub pair: Pair,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RawKind {
    Json,
    Text,
    Xml,
    Sparql,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PartValue {
    Text(String),
    /// Paths, relative to the collection's folder.
    Files(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub name: String,
    pub value: PartValue,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub disabled: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Body {
    #[default]
    None,
    Raw {
        kind: RawKind,
        text: String,
    },
    Form(Vec<Pair>),
    Multipart(Vec<Part>),
    /// One file, relative to the collection's folder.
    File {
        path: String,
        content_type: String,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyPlace {
    #[default]
    Header,
    Query,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Auth {
    /// The folder's auth, then the collection's.
    #[default]
    Inherit,
    None,
    Basic {
        username: String,
        password: String,
    },
    Bearer {
        token: String,
    },
    ApiKey {
        key: String,
        value: String,
        place: KeyPlace,
    },
    /// A type Kubiq does not send yet (`oauth2`, `awsv4`, …). A send is refused.
    Unsupported(String),
}

/// `None` in a field is "inherit".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub timeout_ms: Option<u64>,
    pub follow_redirects: Option<bool>,
    pub max_redirects: Option<u32>,
    pub encode_url: Option<bool>,
}

/// A variable of a request, a folder, a collection or an environment. A secret never has a value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Variable {
    pub name: String,
    pub value: String,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub disabled: bool,
}

/// A named set of inputs. `None` takes the request's own field.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Example {
    pub name: String,
    pub method: Option<String>,
    pub url: Option<String>,
    pub headers: Option<Vec<Pair>>,
    pub params: Option<Vec<Param>>,
    pub body: Option<Body>,
    pub response: Option<SavedResponse>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedResponse {
    pub status: Option<u16>,
    pub status_text: String,
    pub headers: Vec<Pair>,
    /// `json`, `text`, `xml`, `html` or `binary`.
    pub body_type: String,
    pub body: String,
}

/// One request file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub name: String,
    pub seq: Option<i64>,
    pub method: String,
    pub url: String,
    pub headers: Vec<Pair>,
    pub params: Vec<Param>,
    pub body: Body,
    pub auth: Auth,
    pub variables: Vec<Variable>,
    pub settings: Settings,
    pub examples: Vec<Example>,
    pub docs: String,
    /// What the file asks for and Kubiq does not do, one plain sentence each: "This request has a
    /// script. Kubiq does not run it."
    pub notes: Vec<String>,
}

impl Request {
    /// The request with example `at` laid over it. An index past the end is the request itself.
    pub fn with_example(&self, at: Option<usize>) -> Request {
        let mut out = self.clone();
        let Some(example) = at.and_then(|at| self.examples.get(at)) else {
            return out;
        };
        if let Some(method) = &example.method {
            out.method = method.clone();
        }
        if let Some(url) = &example.url {
            out.url = url.clone();
        }
        if let Some(headers) = &example.headers {
            out.headers = headers.clone();
        }
        if let Some(params) = &example.params {
            out.params = params.clone();
        }
        if let Some(body) = &example.body {
            out.body = body.clone();
        }
        out
    }
}

/// What a folder or a collection gives the requests under it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Defaults {
    pub headers: Vec<Pair>,
    pub auth: Auth,
    pub variables: Vec<Variable>,
    pub settings: Settings,
}

/// `opencollection.yml` or `folder.yml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub name: String,
    pub seq: Option<i64>,
    pub defaults: Defaults,
    pub docs: String,
}

/// One `environments/*.yml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Environment {
    pub name: String,
    pub extends: Option<String>,
    pub variables: Vec<Variable>,
}

/// What a YAML file of a collection is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemKind {
    Folder,
    Http,
    /// A GraphQL, gRPC, WebSocket, script or app item. Listed, never sent.
    Other,
}
