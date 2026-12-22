//! The API family's host half: the files, the marks and secrets of this machine, and a send
//! through a transport that uses no network.

mod send;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kubiq_http::client::{ClientError, Incoming, Outgoing, Payload, Transport};
use kubiq_http::resolve::Layer;
use kubiq_proto::api::*;
use kubiq_proto::bus::{Client, HostEnd, Hub, To, hub, tape};
use kubiq_proto::ids::{ApiSendId, ApiSourceId, ProjectId};
use kubiq_proto::messages::{Message, Secret};
use tempfile::TempDir;

use super::{Api, Ctx, history};
use crate::db::secrets::MemoryKeys;
use crate::store::project_dir::{ProjectData, set_workspaces};

const WAIT: Duration = Duration::from_secs(30);

type Answer = Box<dyn Fn(&Outgoing) -> Result<Incoming, ClientError> + Send>;

/// Keeps each request, and answers what the test says. It waits for `gate` when there is one.
#[derive(Default)]
struct Fake {
    sent: Mutex<Vec<Outgoing>>,
    answer: Mutex<Option<Answer>>,
    gate: Mutex<Option<flume::Receiver<()>>>,
}

impl Transport for Fake {
    fn send(&self, request: &Outgoing, _: &AtomicBool) -> Result<Incoming, ClientError> {
        self.sent.lock().unwrap().push(request.clone());
        let gate = self.gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            let _ = gate.recv_timeout(WAIT);
        }
        match &*self.answer.lock().unwrap() {
            Some(answer) => answer(request),
            None => Ok(Incoming {
                status: 200,
                status_text: "OK".into(),
                url: request.url.clone(),
                ..Default::default()
            }),
        }
    }
}

struct Rig {
    api: Api,
    fake: Arc<Fake>,
    client: Client,
    host: HostEnd,
    _hub: Hub,
    dir: TempDir,
    project: ProjectId,
}

impl Rig {
    fn new() -> Self {
        Self::with_keys(MemoryKeys::new())
    }

    fn with_keys(keys: MemoryKeys) -> Self {
        Self::with(keys, None)
    }

    /// `transport` in place of the fake one.
    fn with(keys: MemoryKeys, transport: Option<Arc<dyn Transport>>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("project")).unwrap();
        let fake = Arc::new(Fake::default());
        let (hub, host) = hub();
        let client = hub.connect();
        Self {
            api: Api::with_parts(
                dir.path().join("config"),
                Arc::new(keys),
                transport.unwrap_or_else(|| fake.clone()),
                false,
            ),
            fake,
            client,
            host,
            _hub: hub,
            dir,
            project: ProjectId::generate(),
        }
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn data(&self) -> ProjectData {
        ProjectData::under_config(&self.dir.path().join("config"), self.project)
    }

    fn ask_as(&self, id: ProjectId, folder: PathBuf, request: ApiRequest) {
        self.api.handle(
            Ctx {
                asker: self.host.mailbox(To::Client(self.client.id())),
                everyone: self.host.mailbox(To::Everyone),
                project_id: id,
                project_path: folder,
                workspace: "main".into(),
                roots: vec![self.project],
            },
            request,
        );
    }

    fn ask(&self, request: ApiRequest) {
        self.ask_as(self.project, self.folder(), request);
    }

    fn next<T>(&self, mut pick: impl FnMut(ApiEvent) -> Option<T>) -> T {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let message = self.client.from_host().recv_timeout(left);
            let Message::ApiEvent { event, .. } = message.expect("the host answered in time")
            else {
                continue;
            };
            if let Some(found) = pick(*event) {
                return found;
            }
        }
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.folder().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn set_sources(&self, sources: Vec<ApiSource>) {
        self.ask(ApiRequest::SetSources(sources));
        self.next(|event| matches!(event, ApiEvent::Sources(_)).then_some(()));
    }

    /// A folder source at `api/`, with an environment `dev` that has a base URL and a secret.
    fn collection(&self) -> ApiSourceId {
        self.write(
            "api/opencollection.yml",
            "opencollection: 1.0.0\ninfo:\n  name: Shop\n",
        );
        self.write(
            "api/environments/dev.yml",
            "name: dev\nvariables:\n  - name: base_url\n    value: https://one.test\n  \
             - secret: true\n    name: token\n",
        );
        let source = source("Shop", folder("api"));
        self.set_sources(vec![source.clone()]);
        source.id
    }

    fn secret(&self, source: ApiSourceId, environment: &str, name: &str, value: Option<&str>) {
        self.ask(ApiRequest::SetSecret {
            source,
            environment: environment.into(),
            name: name.into(),
            value: value.map(Secret::new),
        });
        self.changed();
    }

    fn changed(&self) {
        self.next(|event| match event {
            ApiEvent::ValuesChanged { .. } => Some(()),
            ApiEvent::Refused { reason } => panic!("refused: {reason}"),
            _ => None,
        });
    }

    fn send(&self, spec: &SendSpec, confirmed: bool) -> Result<Box<Exchange>, SendFailure> {
        let id = ApiSendId::generate();
        self.ask(ApiRequest::Send {
            id,
            spec: spec.clone(),
            confirmed,
        });
        self.next(|event| match event {
            ApiEvent::Done { id: done, result } if done == id => Some(result),
            _ => None,
        })
    }

    fn allow(&self, source: ApiSourceId, failure: SendFailure) {
        let SendFailure::NeedsOrigin { origin, secrets } = failure else {
            panic!("not an origin question: {failure:?}");
        };
        self.ask(ApiRequest::AllowOrigin {
            source,
            environment: "dev".into(),
            origin,
            secrets,
        });
        self.changed();
    }

    fn refused(&self, request: ApiRequest) -> String {
        self.ask(request);
        self.next(|event| match event {
            ApiEvent::Refused { reason } => Some(reason),
            _ => None,
        })
    }

    fn tree(&self, source: ApiSourceId) -> ApiTree {
        self.ask(ApiRequest::Tree(source));
        self.next(|event| match event {
            ApiEvent::Tree(tree) => Some(tree),
            _ => None,
        })
    }

    fn open(&self, source: ApiSourceId, path: &str) -> Result<OpenedFile, String> {
        self.ask(ApiRequest::Open(file(source, path)));
        self.next(|event| match event {
            ApiEvent::Opened { result, .. } => Some(result),
            _ => None,
        })
    }

    fn create(&self, source: ApiSourceId, folder: &str, item: NewItem, name: &str) -> String {
        self.ask(ApiRequest::Create {
            source,
            folder: folder.into(),
            item,
            name: name.into(),
            text: None,
        });
        self.next(|event| match event {
            ApiEvent::Created { result, .. } => Some(result),
            _ => None,
        })
        .unwrap()
        .path
    }

    fn history(&self, file: ApiFile) -> Vec<HistoryRow> {
        self.ask(ApiRequest::History(file));
        self.next(|event| match event {
            ApiEvent::History { rows, .. } => Some(rows),
            _ => None,
        })
    }
}

fn source(name: &str, collection: CollectionPlace) -> ApiSource {
    ApiSource {
        id: ApiSourceId::generate(),
        name: name.into(),
        collection,
    }
}

fn folder(path: &str) -> CollectionPlace {
    CollectionPlace::Folder { path: path.into() }
}

fn file(source: ApiSourceId, path: &str) -> ApiFile {
    ApiFile {
        source,
        path: path.into(),
    }
}

fn request(method: &str, url: &str, rest: &str) -> String {
    format!(
        "info:\n  name: Call\n  type: http\nhttp:\n  method: {method}\n  url: \"{url}\"\n{rest}"
    )
}

fn spec(source: ApiSourceId, text: String) -> SendSpec {
    SendSpec {
        file: file(source, "call.yml"),
        text: Some(text),
        example: None,
        environment: Some("dev".into()),
    }
}

/// Each file under `dir`, as text.
fn texts(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.path().is_dir() {
            out.extend(texts(&entry.path()));
        } else {
            out.push(String::from_utf8_lossy(&std::fs::read(entry.path()).unwrap()).into_owned());
        }
    }
    out
}

#[test]
fn the_source_list_round_trips_and_keeps_what_it_does_not_know() {
    let rig = Rig::new();
    let inside = rig
        .folder()
        .join("api/orders")
        .to_string_lossy()
        .into_owned();
    let one = source("Orders", folder(&inside));
    let two = source("Billing", CollectionPlace::Internal);
    rig.set_sources(vec![one.clone(), two.clone()]);

    let list = rig.data().api_sources();
    let raw = std::fs::read_to_string(&list).unwrap();
    assert!(raw.starts_with("version = 1"), "{raw}");
    assert!(raw.contains("path = \"api/orders\""), "relative: {raw}");
    // The internal collection is there, and nothing was made in the project's folder.
    let made = rig.data().api_collection(two.id).join("opencollection.yml");
    assert!(std::fs::read_to_string(made).unwrap().contains("Billing"));
    assert!(!rig.folder().join("api").exists());

    // A key of a later phase lives through a save.
    let marked = raw.replacen(
        "name = \"Billing\"",
        "name = \"Billing\"\nlater = \"kept\"",
        1,
    );
    std::fs::write(&list, marked).unwrap();
    rig.set_sources(vec![two.clone()]);
    let raw = std::fs::read_to_string(&list).unwrap();
    assert!(
        raw.contains("later = \"kept\"") && !raw.contains("Orders"),
        "{raw}"
    );
    rig.ask(ApiRequest::Sources);
    let held = rig.next(|event| match event {
        ApiEvent::Sources(list) => Some(list),
        _ => None,
    });
    assert_eq!(held, vec![two]);
}

#[test]
fn a_list_from_a_newer_kubiq_or_one_that_does_not_parse_is_not_overwritten() {
    let rig = Rig::new();
    let list = rig.data().api_sources();
    std::fs::create_dir_all(list.parent().unwrap()).unwrap();
    for held in ["version = 9\n", "<<<<<<< ours\n"] {
        std::fs::write(&list, held).unwrap();
        rig.refused(ApiRequest::Sources);
        let more = vec![source("New", folder("api"))];
        rig.refused(ApiRequest::SetSources(more));
        assert_eq!(std::fs::read_to_string(&list).unwrap(), held);
    }
}

#[test]
fn a_path_that_leaves_the_collection_is_refused() {
    let rig = Rig::new();
    let id = rig.collection();
    rig.write("outside.yml", "info:\n  name: Outside\n");
    let outside = rig.folder().join("outside.yml");
    let mut paths = vec![
        "../outside.yml".to_string(),
        outside.to_string_lossy().into(),
    ];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, rig.folder().join("api/link.yml")).unwrap();
        std::os::unix::fs::symlink(rig.folder(), rig.folder().join("api/up")).unwrap();
        paths.extend(["link.yml".to_string(), "up/outside.yml".to_string()]);
    }
    for path in &paths {
        assert!(rig.open(id, path).is_err(), "{path}");
        rig.ask(ApiRequest::Save {
            file: file(id, path),
            text: "changed: true\n".into(),
            base: String::new(),
        });
        let saved = rig.next(|event| match event {
            ApiEvent::Saved { result, .. } => Some(result),
            _ => None,
        });
        assert!(
            matches!(saved, Err(SaveRefusal::Failed(_))),
            "{path}: {saved:?}"
        );
        rig.refused(ApiRequest::Delete(file(id, path)));
        // A body file has the same rule.
        let body = format!(
            "  body:\n    type: file\n    data:\n      - filePath: \"{path}\"\n        contentType: text/plain\n        selected: true\n"
        );
        let answer = rig.send(&spec(id, request("POST", "https://x.test", &body)), false);
        assert!(
            matches!(answer, Err(SendFailure::Failed(_))),
            "{path}: {answer:?}"
        );
    }
    assert!(rig.fake.sent.lock().unwrap().is_empty());
    assert!(
        std::fs::read_to_string(&outside)
            .unwrap()
            .contains("Outside")
    );

    // The collection itself and its metadata are not items.
    for path in ["", ".", "./", "opencollection.yml", "environments"] {
        rig.refused(ApiRequest::Delete(file(id, path)));
    }
    assert!(rig.folder().join("api/environments/dev.yml").is_file());
}

#[test]
fn a_file_that_changed_is_not_written() {
    let rig = Rig::new();
    let id = rig.collection();
    let text = request("GET", "https://x.test", "");
    rig.write("api/call.yml", &text);
    let opened = rig.open(id, "call.yml").unwrap();
    let save = |text: &str, base: &str| {
        rig.ask(ApiRequest::Save {
            file: file(id, "call.yml"),
            text: text.into(),
            base: base.into(),
        });
        rig.next(|event| match event {
            ApiEvent::Saved { result, .. } => Some(result),
            _ => None,
        })
    };
    let revision = save("info:\n  name: Mine\n", &opened.revision).unwrap();
    assert_eq!(rig.open(id, "call.yml").unwrap().revision, revision);

    rig.write("api/call.yml", "info:\n  name: Theirs\n");
    let Err(SaveRefusal::Changed(held)) = save("info:\n  name: Again\n", &revision) else {
        panic!("a conflict");
    };
    assert!(held.text.contains("Theirs"));
    assert_eq!(rig.open(id, "call.yml").unwrap(), held);
}

#[test]
fn items_are_made_renamed_and_deleted_without_a_name_being_taken_over() {
    let rig = Rig::new();
    let id = rig.collection();
    assert_eq!(
        rig.create(id, "", NewItem::Folder, "My Orders"),
        "my-orders"
    );
    let first = rig.create(id, "my-orders", NewItem::Request, "Get / order");
    let second = rig.create(id, "my-orders", NewItem::Request, "Get order");
    assert_eq!(first, "my-orders/get-order.yml");
    assert_eq!(second, "my-orders/get-order-2.yml");
    assert_eq!(
        rig.create(id, "", NewItem::Folder, "environments"),
        "environments-folder"
    );

    let tree = rig.tree(id);
    let folder = tree.items.iter().find(|n| n.path == "my-orders").unwrap();
    assert_eq!(
        (folder.name.as_str(), folder.kind),
        ("My Orders", ItemKind::Folder)
    );
    let names: Vec<&str> = folder.children.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(
        names,
        ["Get / order", "Get order"],
        "in the order they were made"
    );
    assert_eq!(folder.children[0].method.as_deref(), Some("GET"));

    // A history follows the request, and the folder above it.
    let mut sent = spec(id, request("GET", "https://x.test", ""));
    sent.file.path = first.clone();
    rig.send(&sent, false).unwrap();
    let rename = |path: &str, name: &str| {
        rig.ask(ApiRequest::Rename {
            file: file(id, path),
            name: name.into(),
        });
        rig.next(|event| match event {
            ApiEvent::Moved { to, .. } => Some(to.path),
            ApiEvent::Refused { reason } => panic!("refused: {reason}"),
            _ => None,
        })
    };
    assert_eq!(rename(&first, "Read order"), "my-orders/read-order.yml");
    assert_eq!(rename("my-orders", "Orders"), "orders");
    let now = file(id, "orders/read-order.yml");
    assert!(rig.open(id, &now.path).unwrap().text.contains("Read order"));
    assert_eq!(rig.history(now.clone()).len(), 1);

    rig.ask(ApiRequest::Delete(file(id, "orders")));
    rig.next(|event| matches!(event, ApiEvent::Removed(_)).then_some(()));
    assert!(!rig.folder().join("api/orders").exists());
    assert!(rig.history(now).is_empty());
}

#[test]
fn a_pasted_curl_command_makes_a_request() {
    let rig = Rig::new();
    let id = rig.collection();
    rig.ask(ApiRequest::Create {
        source: id,
        folder: String::new(),
        item: NewItem::Request,
        name: "Pasted".into(),
        text: Some("curl -X PUT https://x.test/a -H 'X-One: 1'".into()),
    });
    let made = rig.next(|event| match event {
        ApiEvent::Created { result, .. } => Some(result.unwrap()),
        _ => None,
    });
    let text = rig.open(id, &made.path).unwrap().text;
    assert_eq!(made.path, "pasted.yml");
    assert!(
        text.contains("PUT") && text.contains("X-One") && text.contains("Pasted"),
        "{text}"
    );
}

#[test]
fn the_nearest_value_wins_through_the_files() {
    let rig = Rig::new();
    let id = rig.collection();
    let var = |name: &str, value: &str| format!("  - name: {name}\n    value: {value}\n");
    let group = |name: &str, vars: &str| {
        format!(
            "info:\n  name: {name}\nrequest:\n  headers:\n    - name: X-{name}\n      value: \"{{{{a}}}}\"\n  variables:\n{}",
            vars.replace("  -", "    -").replace("\n    v", "\n      v")
        )
    };
    let all = ["a", "b", "c", "d"]
        .map(|name| var(name, "collection"))
        .concat();
    rig.write("api/opencollection.yml", &group("Shop", &all));
    rig.write(
        "api/sub/folder.yml",
        &group(
            "Sub",
            &(var("a", "folder") + &var("b", "folder") + &var("c", "folder")),
        ),
    );
    // `base` extends `dev` and `dev` extends `base`: the cycle ends.
    rig.write(
        "api/environments/base.yml",
        &format!(
            "name: base\nextends: dev\nvariables:\n{}{}",
            var("a", "base"),
            var("b", "base")
        ),
    );
    rig.write(
        "api/environments/dev.yml",
        &format!("name: dev\nextends: base\nvariables:\n{}", var("a", "dev")),
    );
    rig.ask(ApiRequest::SetValue {
        source: id,
        environment: "base".into(),
        name: "a".into(),
        value: Some("base-machine".into()),
    });
    rig.changed();

    let mut sent = spec(
        id,
        request("GET", "https://x.test/{{a}}/{{b}}/{{c}}/{{d}}", ""),
    );
    sent.file.path = "sub/call.yml".into();
    let done = rig.send(&sent, false).unwrap();
    assert_eq!(done.sent.url, "https://x.test/dev/base/folder/collection");
    let has = |name: &str| {
        done.sent
            .headers
            .iter()
            .any(|h| h.name == name && h.value == "dev")
    };
    assert!(has("X-Shop") && has("X-Sub"), "{:?}", done.sent.headers);

    rig.ask(ApiRequest::SetValue {
        source: id,
        environment: "dev".into(),
        name: "a".into(),
        value: Some("mine".into()),
    });
    rig.changed();
    rig.ask(ApiRequest::Variables(sent));
    let views = rig.next(|event| match event {
        ApiEvent::Variables { result, .. } => Some(result.unwrap()),
        _ => None,
    });
    let of = |name: &str| views.iter().find(|view| view.name == name).unwrap();
    assert_eq!(of("a").layer, Some(Layer::Machine));
    assert_eq!(of("a").value.as_deref(), Some("mine"));
    assert_eq!(of("c").layer, Some(Layer::Folder));
    assert_eq!(of("d").layer, Some(Layer::Collection));
}

#[test]
fn a_collection_that_no_source_names_is_found() {
    let rig = Rig::new();
    rig.collection();
    rig.write(".gitignore", "ignored/\n");
    std::fs::create_dir_all(rig.folder().join(".git")).unwrap();
    for dir in ["other/deep", "ignored", "node_modules/x"] {
        rig.write(
            &format!("{dir}/opencollection.yml"),
            "info:\n  name: Other\n",
        );
    }
    rig.ask(ApiRequest::Find);
    let found = rig.next(|event| match event {
        ApiEvent::Found(found) => Some(found),
        _ => None,
    });
    assert_eq!(
        found,
        vec![ApiFound {
            name: "Other".into(),
            path: "other/deep".into(),
        }]
    );
}
