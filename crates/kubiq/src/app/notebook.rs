//! The notebook family on the window's side: sending a request about a `.ipynb`, applying what
//! the host says about one, and the typed text of the open cell editors.
//!
//! **Typed text goes first.** A cell's editor sends its text [`TYPING_PAUSE`] after the last key.
//! A request that runs, writes, moves or sends cells is preceded by the text of every open editor
//! of the notebook (`state::notebook::needs_typed_text`), so the host never acts on older text.

use std::time::Duration;

use gpui::{App, Context, Window};
use kubiq_proto::ids::{NotebookRunId, ProjectId};
use kubiq_proto::messages::Message;
use kubiq_proto::notebook::{CellKind, CellOp, NotebookRequest};

use super::AppState;
use crate::state::OpenFile;
use crate::state::notebook::{Edit, Key, Notebooks, View, needs_typed_text, notebooks};

/// How long after the last key a cell's text goes to the host.
pub const TYPING_PAUSE: Duration = Duration::from_millis(300);

impl AppState {
    /// Send the host a request about a notebook, as it is.
    pub fn notebook_send(&self, key: &Key, request: NotebookRequest) {
        self.bus.send(Message::Notebook {
            project_id: key.0,
            path: key.1.clone(),
            request,
        });
    }

    /// Send the host a request about a notebook, after the typed text it depends on.
    pub fn notebook_request(
        &mut self,
        key: &Key,
        request: NotebookRequest,
        cx: &mut Context<Self>,
    ) {
        if needs_typed_text(&request) {
            self.notebook_flush(key, cx);
        }
        self.notebook_send(key, request);
        cx.notify();
    }

    /// Send the text of every open cell editor of the notebook that the host does not have.
    pub fn notebook_flush(&mut self, key: &Key, cx: &mut Context<Self>) {
        let open: Vec<(gpui::EntityId, gpui::Entity<_>)> = notebooks(cx)
            .views
            .iter()
            .filter(|((k, _), _)| k == key)
            .filter_map(|((_, window), v)| Some((*window, v.edit.as_ref()?.input.clone())))
            .collect();
        let mut ops = Vec::new();
        for (window, input) in open {
            let typed = input.read(cx).value().to_string();
            let books = notebooks(cx);
            let Some(edit) = books
                .views
                .get_mut(&(key.clone(), window))
                .and_then(|v| v.edit.as_mut())
            else {
                continue;
            };
            edit.timer = None;
            if edit.sent == typed {
                continue;
            }
            edit.sent = typed.clone();
            edit.note = None;
            let id = edit.cell.clone();
            if let Some(tab) = books.tabs.get_mut(key) {
                // The cell went while it was edited: there is nothing to write to.
                if tab.index_of(&id).is_none() {
                    continue;
                }
                tab.sent(&id, typed.clone());
            }
            ops.push(CellOp::Source { id, source: typed });
        }
        if !ops.is_empty() {
            self.notebook_ops(key, ops, cx);
        }
    }

    /// A key went into this window's cell editor: send its text when the person pauses. While a
    /// note about somebody else's edit is open, the text waits for the person's own step.
    pub fn notebook_typed(&mut self, key: &Key, cx: &mut Context<Self>) {
        let window = cx.entity_id();
        let Some((input, sent)) = notebooks(cx)
            .views
            .get(&(key.clone(), window))
            .and_then(|v| v.edit.as_ref())
            .map(|e| (e.input.clone(), e.sent.clone()))
        else {
            return;
        };
        let same = input.read(cx).value().as_ref() == sent;
        let Some(edit) = notebooks(cx)
            .views
            .get_mut(&(key.clone(), window))
            .and_then(|v| v.edit.as_mut())
        else {
            return;
        };
        // The text the host has: the field was filled, or a key was taken back.
        if same {
            edit.timer = None;
            return;
        }
        edit.typed = true;
        if edit.note.is_some() {
            edit.timer = None;
            return;
        }
        let k = key.clone();
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            this.update(cx, |this, cx| this.notebook_flush(&k, cx)).ok();
        });
        if let Some(edit) = notebooks(cx)
            .views
            .get_mut(&(key.clone(), window))
            .and_then(|v| v.edit.as_mut())
        {
            edit.timer = Some(timer);
        }
    }

    fn notebook_ops(&self, key: &Key, ops: Vec<CellOp>, cx: &mut Context<Self>) {
        let rev = notebooks(cx).tabs.get(key).map_or(0, |t| t.rev);
        self.notebook_send(key, NotebookRequest::Edit { rev, ops });
    }

    /// Change the cells, as one step, after the typed text.
    pub fn notebook_edit(&mut self, key: &Key, ops: Vec<CellOp>, cx: &mut Context<Self>) {
        self.notebook_flush(key, cx);
        self.notebook_ops(key, ops, cx);
        cx.notify();
    }

    /// Run a cell. A markdown or raw cell has nothing to run.
    pub fn notebook_run(&mut self, key: &Key, cell: &str, cx: &mut Context<Self>) {
        let code = notebooks(cx)
            .tabs
            .get(key)
            .and_then(|t| t.cell(cell))
            .is_some_and(|c| c.kind == CellKind::Code);
        if !code {
            self.notebook_flush(key, cx);
            return;
        }
        let request = NotebookRequest::Execute {
            run: NotebookRunId::generate(),
            cell: cell.to_string(),
        };
        self.notebook_request(key, request, cx);
    }

    /// Insert an empty cell of `kind` at `index` and select it. With `edit`, its editor opens when
    /// the host has added it. The window names the cell, so it knows which one to select.
    pub fn notebook_insert(
        &mut self,
        key: &Key,
        index: usize,
        kind: CellKind,
        edit: bool,
        cx: &mut Context<Self>,
    ) {
        let id = NotebookRunId::generate().to_string().to_lowercase();
        let id = id[id.len() - 10..].to_string();
        self.notebook_edit(
            key,
            vec![CellOp::Insert {
                index,
                id: Some(id.clone()),
                kind,
                source: String::new(),
            }],
            cx,
        );
        let window = cx.entity_id();
        let view: &mut View = notebooks(cx)
            .views
            .entry((key.clone(), window))
            .or_default();
        view.select(&id);
        view.awaited = Some((id, edit));
        cx.notify();
    }

    /// The window was told something about a notebook. Answers with the message when it is not
    /// this family's.
    pub(super) fn receive_notebook(
        &mut self,
        message: Message,
        cx: &mut Context<Self>,
    ) -> Option<Message> {
        match message {
            Message::NotebookEvent {
                project_id,
                path,
                event,
            } => {
                if let Some(tab) = notebooks(cx).tabs.get_mut(&(project_id, path)) {
                    tab.apply(*event);
                    cx.notify();
                }
                None
            }
            other => Some(other),
        }
    }

    /// The tab's ⌘S: the host serialises and writes the notebook.
    pub fn save_notebook(&mut self, key: &Key, _window: &mut Window, cx: &mut Context<Self>) {
        self.notebook_write(key, false, cx);
    }

    /// Write the notebook. `overwrite` also replaces a file that changed on disk.
    pub fn notebook_write(&mut self, key: &Key, overwrite: bool, cx: &mut Context<Self>) {
        let strip_outputs = self.cells_settings().strip_outputs;
        self.notebook_request(
            key,
            NotebookRequest::Save {
                strip_outputs,
                overwrite,
            },
            cx,
        );
    }

    /// Whether the notebook has edits that are not in the file: what the host holds, and the text
    /// of this window's open editor that is not sent yet. Only a window that opened the notebook
    /// answers yes, because the same file as plain text is another buffer.
    pub(crate) fn notebook_unsaved(&self, key: &Key, cx: &App) -> bool {
        let Some(books) = cx.try_global::<Notebooks>() else {
            return false;
        };
        let (Some(tab), Some(view)) = (
            books.tabs.get(key),
            books.views.get(&(key.clone(), self.this.entity_id())),
        ) else {
            return false;
        };
        let typed = |e: &Edit| e.input.read(cx).value().as_ref() != e.sent;
        view.opened && (tab.dirty || view.edit.as_ref().is_some_and(typed))
    }

    /// Whether an open file has edits that a close would lose: its buffer's, or for a notebook
    /// those of the host's document.
    pub(crate) fn file_unsaved(&self, project: ProjectId, file: &OpenFile, cx: &App) -> bool {
        file.dirty() || self.notebook_unsaved(&(project, file.path.clone()), cx)
    }

    /// Drop every unsaved edit of the notebook: the text in this window's editor, and the host's,
    /// which takes the file again.
    pub(crate) fn notebook_discard(&mut self, key: &Key, cx: &mut Context<Self>) {
        let window = cx.entity_id();
        if let Some(view) = notebooks(cx).views.get_mut(&(key.clone(), window)) {
            view.edit = None;
        }
        self.notebook_send(key, NotebookRequest::Reload);
        cx.notify();
    }

    /// The tab of a notebook closed in this window, with nothing unsaved ([`Self::file_unsaved`]
    /// asked first). The host is not told of it: the document and its kernel stay until the window
    /// closes, and a tab that opens again finds them.
    pub fn notebook_closed(&mut self, key: &Key, cx: &mut Context<Self>) {
        let window = cx.entity_id();
        if let Some(view) = notebooks(cx).views.get_mut(&(key.clone(), window)) {
            view.edit = None;
            view.menu = None;
        }
    }
}
