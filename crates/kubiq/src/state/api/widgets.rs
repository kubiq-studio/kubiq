//! The inputs of one request tab. Built once for the tab, when there is a `Window`, and filled from
//! the text when the text moves ahead of them (`app::api::widgets`).

use std::collections::BTreeMap;

use gpui::{Entity, FocusHandle, Subscription};
use gpui_component::input::{EditorState, InputState, TextareaState};
use gpui_component::resizable::ResizableState;
use kubiq_http::model::ParamKind;

/// The tables of the form. Each is a list of [`PairRow`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Table {
    Params,
    Headers,
    Form,
    Parts,
    /// An environment's variables.
    Variables,
}

/// One row of a table. A row with an empty name is a draft: it is on screen and not in the text.
pub struct PairRow {
    /// The row's own number, which stays while other rows come and go.
    pub id: u64,
    pub name: Entity<InputState>,
    pub value: Entity<InputState>,
    pub disabled: bool,
    /// A parameter's kind.
    pub kind: ParamKind,
    /// The value is a list of file paths: a multipart part.
    pub files: bool,
    /// The paths as the text has them. A path can hold the comma that separates them in the field.
    pub paths: Vec<String>,
    /// A multipart part's own type, kept as the file has it.
    pub content_type: Option<String>,
    /// A variable's secret mark.
    pub secret: bool,
    /// A variable's third field: this machine's value, or the secret to file.
    pub extra: Option<Entity<InputState>>,
    pub _subscriptions: Vec<Subscription>,
}

pub struct ApiWidgets {
    /// The tab's own keyboard focus, for its shortcuts when no field has the caret.
    pub focus: FocusHandle,
    /// The height that a text body and the answer share. Kept while another subtab is on screen.
    pub split: Entity<ResizableState>,
    pub url: Entity<InputState>,
    pub yaml: Entity<EditorState>,
    pub docs: Entity<TextareaState>,
    pub body: Entity<EditorState>,
    pub body_path: Entity<InputState>,
    pub body_type: Entity<InputState>,
    /// The two text fields of the auth form: user name and password, token, or key and value.
    pub auth: [Entity<InputState>; 2],
    /// An environment's CA file.
    pub ca_file: Entity<InputState>,
    /// The response as text, read only.
    pub raw: Entity<EditorState>,
    pub tables: BTreeMap<Table, Vec<PairRow>>,
    pub next_row: u64,
    pub _subscriptions: Vec<Subscription>,
}

impl ApiWidgets {
    pub fn rows(&self, table: Table) -> &[PairRow] {
        self.tables.get(&table).map_or(&[], Vec::as_slice)
    }
}
