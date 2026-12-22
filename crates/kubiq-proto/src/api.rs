//! The API family's records: a project's API sources, the requests in them, and one send.
//!
//! The model — a request, an environment, a layer — is defined once, in `kubiq-http`, and
//! re-exported here (the runbook family's precedent). What is below is the contract's own.
//!
//! **A file is addressed by its source and its path inside the collection's folder.** The host
//! resolves the pair through a containment check, so a path that leaves the folder is refused.
//!
//! **The host sends.** The window hands over the text it shows, so a request can be sent before it
//! is saved. It never holds a secret: a secret's value goes in once, in a [`Secret`], and only its
//! presence comes back. A response reaches the asking window as it arrived, because the person
//! must be able to read it. History and the tape hold it masked.

use serde::{Deserialize, Serialize};

use crate::ids::{ApiHistoryId, ApiSendId, ApiSourceId};
use crate::messages::Secret;

pub use kubiq_http::model::{ItemKind, Pair};
pub use kubiq_http::resolve::Layer;

/// Where a source's collection is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum CollectionPlace {
    /// A folder: relative to the project's folder, or absolute.
    Folder { path: String },
    /// A folder Kubiq keeps in the project's data directory.
    Internal,
}

/// One entry of the project's API list. The interface mints the id, as it does a KB source's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiSource {
    pub id: ApiSourceId,
    pub name: String,
    pub collection: CollectionPlace,
}

/// A file of a source.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ApiFile {
    pub source: ApiSourceId,
    /// `/`-separated, relative to the collection's folder.
    pub path: String,
}

/// One item of a collection, as its section draws it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiNode {
    /// A folder's is the folder, not its `folder.yml`.
    pub path: String,
    pub name: String,
    pub kind: ItemKind,
    /// Upper case, for an HTTP request.
    pub method: Option<String>,
    /// Why the file cannot be read. The row still opens.
    pub problem: Option<String>,
    /// Sorted: `seq`, then name. Folders first.
    pub children: Vec<ApiNode>,
}

/// One environment of a source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiEnvironment {
    pub name: String,
    /// Its file, relative to the collection's folder.
    pub path: String,
    /// A person's send of a method that changes data asks first. This machine's mark.
    pub protected: bool,
    /// Certificates are not checked. Refused on a protected environment.
    pub verify_off: bool,
    /// A PEM file on the host, trusted beside the system's roots.
    pub ca_file: Option<String>,
    /// The secrets it declares, and whether each has a value here.
    pub secrets: Vec<(String, bool)>,
    pub problem: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiTree {
    pub source: ApiSourceId,
    pub items: Vec<ApiNode>,
    pub environments: Vec<ApiEnvironment>,
    /// Why the collection cannot be listed: the folder is gone, or is no collection.
    pub problem: Option<String>,
}

/// A collection the host found in the project that no source names yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiFound {
    pub name: String,
    /// Relative to the project's folder.
    pub path: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NewItem {
    Request,
    Folder,
    Environment,
}

/// What to send, and with what. The same fields name what [`ApiRequest::Variables`] reports on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendSpec {
    pub file: ApiFile,
    /// The editor's text. `None` is the file on disk.
    pub text: Option<String>,
    /// An index into the request's examples.
    pub example: Option<usize>,
    /// By name: each source uses its environment of that name.
    pub environment: Option<String>,
}

/// One variable a request uses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VariableView {
    pub name: String,
    /// `None`: it has no value, and a send is refused.
    pub layer: Option<Layer>,
    pub secret: bool,
    /// Never a secret's.
    pub value: Option<String>,
}

/// The request as it left: masked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentView {
    pub method: String,
    pub url: String,
    pub headers: Vec<Pair>,
    pub body: String,
}

/// An answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResponseView {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<Pair>,
    #[serde(with = "serde_bytes")]
    pub body: Vec<u8>,
    /// The whole body's size, which is more than `body` holds when `truncated`.
    pub size: u64,
    pub truncated: bool,
    pub elapsed_ms: u64,
    /// Each URL a redirect led to.
    pub redirects: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exchange {
    pub sent: SentView,
    pub response: ResponseView,
}

/// Why nothing was sent, or no answer came.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SendFailure {
    /// Names with no value. Refused before the network.
    Unresolved(Vec<String>),
    /// The person has not said that these secrets may go to `origin`. [`ApiRequest::AllowOrigin`],
    /// then the same send again.
    NeedsOrigin {
        origin: String,
        secrets: Vec<String>,
    },
    /// A method that changes data, on a protected environment. The same send again, `confirmed`.
    NeedsConfirm {
        method: String,
        /// Masked.
        url: String,
    },
    Cancelled,
    /// The network, the certificate, the file.
    Failed(String),
}

/// One row of a request's history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryRow {
    pub id: ApiHistoryId,
    /// Unix milliseconds.
    pub at: i64,
    pub environment: Option<String>,
    pub example: Option<String>,
    pub method: String,
    /// Masked.
    pub url: String,
    pub outcome: HistoryOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistoryOutcome {
    Answered { status: u16, elapsed_ms: u64 },
    Failed(String),
}

/// What a window asks. Each names what answers it, to the asker unless it says otherwise.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ApiRequest {
    /// [`ApiEvent::Sources`].
    Sources,
    /// Replace the list. [`ApiEvent::Sources`] to every window. A new internal source gets its
    /// folder and an empty collection. A removed source keeps its files.
    SetSources(Vec<ApiSource>),
    /// Look for collections in the project. [`ApiEvent::Found`].
    Find,
    /// [`ApiEvent::Tree`].
    Tree(ApiSourceId),
    /// [`ApiEvent::Opened`].
    Open(ApiFile),
    /// Write a file that exists. `base` is the revision the text came from: a file that changed
    /// since is not written. [`ApiEvent::Saved`], then [`ApiEvent::Tree`] to every window.
    Save {
        file: ApiFile,
        text: String,
        base: String,
    },
    /// The host chooses the file name from `name`. `text` is a whole request's (a pasted curl
    /// command). [`ApiEvent::Created`], then [`ApiEvent::Tree`] to every window.
    Create {
        source: ApiSourceId,
        /// The folder to make it in, empty for the top level. Ignored for an environment.
        folder: String,
        item: NewItem,
        name: String,
        text: Option<String>,
    },
    /// Change an item's name in its file, and the file's or folder's own name to match.
    /// [`ApiEvent::Moved`] and [`ApiEvent::Tree`] to every window.
    Rename { file: ApiFile, name: String },
    /// [`ApiEvent::Removed`] and [`ApiEvent::Tree`] to every window.
    Delete(ApiFile),
    /// [`ApiEvent::Started`], then one [`ApiEvent::Done`].
    Send {
        id: ApiSendId,
        spec: SendSpec,
        /// The person said yes to [`SendFailure::NeedsConfirm`].
        confirmed: bool,
    },
    /// Release the tab at once. The thread ends at its timeout.
    Cancel(ApiSendId),
    /// [`ApiEvent::Variables`].
    Variables(SendSpec),
    /// The request as a bash curl command, each secret as `{{name}}`. [`ApiEvent::Curl`].
    Curl(SendSpec),
    /// This machine's value of a variable, over the environment file's. `None` forgets it.
    /// Answered with [`ApiEvent::ValuesChanged`] to every window, as the next four are.
    SetValue {
        source: ApiSourceId,
        environment: String,
        name: String,
        value: Option<String>,
    },
    /// File a secret, sealed. `None` forgets it. Its allowed origins go with it.
    SetSecret {
        source: ApiSourceId,
        environment: String,
        name: String,
        value: Option<Secret>,
    },
    /// The person said that these secrets may go to `origin`.
    AllowOrigin {
        source: ApiSourceId,
        environment: String,
        origin: String,
        secrets: Vec<String>,
    },
    SetProtected {
        source: ApiSourceId,
        environment: String,
        protected: bool,
    },
    SetTls {
        source: ApiSourceId,
        environment: String,
        verify_off: bool,
        ca_file: Option<String>,
    },
    /// [`ApiEvent::History`], newest first.
    History(ApiFile),
    /// [`ApiEvent::HistoryEntry`].
    ReadHistory { file: ApiFile, id: ApiHistoryId },
    /// [`ApiEvent::History`], empty.
    ClearHistory(ApiFile),
}

/// What the host says.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ApiEvent {
    Sources(Vec<ApiSource>),
    Found(Vec<ApiFound>),
    Tree(ApiTree),
    Opened {
        file: ApiFile,
        result: Result<OpenedFile, String>,
    },
    Saved {
        file: ApiFile,
        result: Result<String, SaveRefusal>,
    },
    Created {
        source: ApiSourceId,
        item: NewItem,
        result: Result<ApiFile, String>,
    },
    Moved {
        from: ApiFile,
        to: ApiFile,
    },
    Removed(ApiFile),
    Started(ApiSendId),
    Done {
        id: ApiSendId,
        result: Result<Box<Exchange>, SendFailure>,
    },
    Variables {
        spec: Box<SendSpec>,
        /// Or why the request cannot be read.
        result: Result<Vec<VariableView>, String>,
    },
    Curl(Result<String, String>),
    /// A value, a secret, a mark or an allowed origin changed: ask for [`ApiRequest::Variables`]
    /// again. The tree follows with the new marks.
    ValuesChanged {
        source: ApiSourceId,
    },
    History {
        file: ApiFile,
        rows: Vec<HistoryRow>,
    },
    /// Masked, each body cut at 256 KB.
    HistoryEntry {
        file: ApiFile,
        id: ApiHistoryId,
        result: Result<Box<Exchange>, String>,
    },
    /// A request that none of the above can answer: no such source, an unwritable folder.
    Refused {
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenedFile {
    pub text: String,
    pub revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SaveRefusal {
    /// The file changed since `base`. This is what it holds now.
    Changed(OpenedFile),
    Failed(String),
}
