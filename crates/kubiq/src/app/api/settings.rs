//! The APIs section of the project settings: the list of sources, and the page of one.

use super::*;
use crate::state::api::{SourceForm, source_from};
use crate::state::file_picker::PickerRequest;
use kubiq_proto::api::{ApiFound, ApiSource, CollectionPlace};

impl AppState {
    fn set_api_sources(&mut self, sources: Vec<ApiSource>, cx: &mut Context<Self>) {
        if let Some(project) = self.project(cx) {
            self.ask_api(project, ApiRequest::SetSources(sources));
        }
        cx.notify();
    }

    /// Add a collection that the host found.
    pub fn add_found_api(&mut self, found: ApiFound, cx: &mut Context<Self>) {
        let Some(api) = self.api(cx).filter(|api| api.loaded) else {
            return;
        };
        if self.api_source_of_folder(&found.path, cx).is_some() {
            return;
        }
        let mut sources = api.sources.clone();
        sources.push(ApiSource {
            id: ApiSourceId::generate(),
            name: found.name,
            collection: CollectionPlace::Folder { path: found.path },
        });
        self.set_api_sources(sources, cx);
    }

    /// Open the page of a source, or of a new one.
    pub fn open_api_form(
        &mut self,
        source: Option<ApiSourceId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = source.and_then(|id| self.api(cx)?.source(id).cloned());
        let (name, internal, path) = match &saved {
            Some(source) => match &source.collection {
                CollectionPlace::Folder { path } => (source.name.as_str(), false, path.as_str()),
                CollectionPlace::Internal => (source.name.as_str(), true, ""),
            },
            None => ("", false, ""),
        };
        let form = SourceForm {
            id: saved
                .as_ref()
                .map_or_else(ApiSourceId::generate, |source| source.id),
            is_new: saved.is_none(),
            internal,
            name: text_input(window, cx, "Name", name),
            path: text_input(window, cx, "Folder with an opencollection.yml", path),
        };
        for input in [&form.name, &form.path] {
            // Save follows what is typed.
            cx.subscribe(input, |_, _, _: &InputEvent, cx| cx.notify())
                .detach();
        }
        self.workbench.open_menu = None;
        if let Some(api) = self.api_mut(cx) {
            api.form = Some(form);
        }
        let values = self.api_form_values(cx);
        self.detail_begin(values);
        cx.notify();
    }

    pub fn close_api_form(&mut self, cx: &mut Context<Self>) {
        if let Some(api) = self.api_mut(cx) {
            api.form = None;
        }
        self.detail_keep(cx);
    }

    /// What the form holds now (the leave guard).
    pub fn api_form_values(&self, cx: &App) -> Vec<String> {
        self.api(cx)
            .and_then(|api| api.form.as_ref())
            .map(|form| {
                vec![
                    form.internal.to_string(),
                    form.name.read(cx).value().to_string(),
                    form.path.read(cx).value().to_string(),
                ]
            })
            .unwrap_or_default()
    }

    pub fn set_api_form_internal(&mut self, internal: bool, cx: &mut Context<Self>) {
        if let Some(form) = self.api_mut(cx).and_then(|api| api.form.as_mut()) {
            form.internal = internal;
        }
        cx.notify();
    }

    /// The source the form makes, or what it still needs.
    pub fn api_form_source(&self, cx: &App) -> Result<ApiSource, &'static str> {
        let Some(form) = self.api(cx).and_then(|api| api.form.as_ref()) else {
            return Err("");
        };
        source_from(
            form.id,
            &form.name.read(cx).value(),
            form.internal,
            &form.path.read(cx).value(),
        )
    }

    pub fn save_api_form(&mut self, cx: &mut Context<Self>) {
        let (Ok(source), Some(api)) = (self.api_form_source(cx), self.api(cx)) else {
            return;
        };
        let mut sources = api.sources.clone();
        match sources.iter_mut().find(|held| held.id == source.id) {
            Some(held) => *held = source,
            None => sources.push(source),
        }
        self.close_api_form(cx);
        self.set_api_sources(sources, cx);
    }

    /// The page's Delete, confirmed. The files stay.
    pub fn delete_api_source(&mut self, id: ApiSourceId, cx: &mut Context<Self>) {
        let Some(api) = self.api(cx) else {
            return;
        };
        let sources = api
            .sources
            .iter()
            .filter(|source| source.id != id)
            .cloned()
            .collect();
        self.close_api_form(cx);
        self.set_api_sources(sources, cx);
    }

    /// Choose the source's folder on the host's machine, from the project's own folder.
    pub fn browse_api_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.editing_project() else {
            return;
        };
        let host = self.bus.host_of_project(project);
        let label = match host {
            HostRef::Local => "this machine".to_string(),
            HostRef::Remote(id) => self
                .remote_hosts()
                .into_iter()
                .find(|(remote, _)| *remote == id)
                .map(|(_, label)| label)
                .unwrap_or_else(|| "the host".to_string()),
        };
        let start = WindowRegistry::read(cx)
            .project(project)
            .map(|snap| snap.record.path.clone());
        self.begin_host_browse(host, label.clone(), start);
        let request = PickerRequest::new(
            PickerOwner::ApiFolder,
            format!("Choose a folder on {label}"),
        )
        .kind(PickKind::Folders)
        .count(PickerCount::Single)
        .commit(Commit::OnButton);
        self.open_file_picker(request, Vec::new(), PickerView::Tree, window, cx);
    }

    /// Take the picker's folder into the form. A folder in the project is kept relative to it, so
    /// the source works on another machine. An empty name takes the folder's.
    pub fn accept_api_folder(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let root = self
            .editing_project()
            .and_then(|project| WindowRegistry::read(cx).project(project))
            .map(|snap| snap.record.path.clone());
        let path = root
            .and_then(|root| crate::state::kb::relative_in(&root, &path))
            .map(|relative| match relative.is_empty() {
                true => ".".to_string(),
                false => relative,
            })
            .unwrap_or(path);
        let Some(form) = self.api(cx).and_then(|api| api.form.clone()) else {
            return;
        };
        if form.name.read(cx).value().trim().is_empty() {
            let name = path
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or_default()
                .to_string();
            form.name
                .update(cx, |state, cx| state.set_value(name, window, cx));
        }
        form.path
            .update(cx, |state, cx| state.set_value(path, window, cx));
        cx.notify();
    }
}
