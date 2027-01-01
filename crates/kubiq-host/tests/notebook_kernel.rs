//! A real Jupyter kernel through the host's own wire protocol: start, run, outputs, interrupt,
//! shutdown; then the whole worker over one, its widgets, and a real Jupyter Server. Ignored by default — it needs a Python with `ipykernel`:
//!
//! ```text
//! KUBIQ_TEST_PYTHON=/path/to/venv/bin/python cargo test -p kubiq-host --test notebook_kernel -- --ignored
//! ```

use std::time::{Duration, Instant};

use kubiq_host::notebook::kernel::{self, Channel, KernelEvent, Launch};
use kubiq_notebook::doc::Notebook;
use kubiq_notebook::json::Json;
use kubiq_notebook::nbformat::{Output, output_from_message};
use kubiq_notebook::output;

fn python() -> Option<String> {
    std::env::var("KUBIQ_TEST_PYTHON")
        .ok()
        .filter(|p| !p.is_empty())
}

/// Run `code` and collect its outputs into a notebook cell until the run's idle and reply.
fn run(
    k: &mut kernel::Kernel,
    events: &flume::Receiver<kernel::Tagged>,
    nb: &mut Notebook,
    cell: &str,
    code: &str,
) -> (String, Option<i64>) {
    let msg_id = k.execute(code).unwrap();
    nb.run_started(cell, code);
    let (mut idle, mut status, mut count) = (false, None, None);
    let until = Instant::now() + Duration::from_secs(60);
    while (!idle || status.is_none()) && Instant::now() < until {
        let Ok((_, KernelEvent::Message(channel, msg))) =
            events.recv_timeout(Duration::from_secs(5))
        else {
            continue;
        };
        if msg.parent_id() != msg_id {
            continue;
        }
        match (channel, msg.msg_type()) {
            (Channel::Iopub, "status") => {
                idle = msg.content.get("execution_state").and_then(Json::as_str) == Some("idle")
            }
            (Channel::Shell, "execute_reply") => {
                status = msg
                    .content
                    .get("status")
                    .and_then(Json::as_str)
                    .map(str::to_string);
                count = msg.content.get("execution_count").and_then(Json::as_i64);
            }
            (Channel::Iopub, kind) => {
                if let Some(out) = output_from_message(kind, &msg.content) {
                    nb.push_output(cell, out);
                }
            }
            _ => {}
        }
    }
    (status.unwrap_or_default(), count)
}

#[test]
#[ignore = "needs KUBIQ_TEST_PYTHON pointing at a Python with ipykernel"]
fn a_real_kernel_runs_cells() {
    let _alone = alone();
    let Some(python) = python() else {
        eprintln!("KUBIQ_TEST_PYTHON is not set; skipped");
        return;
    };
    let dir = std::env::temp_dir().join(format!("kubiq-nb-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (tx, events) = flume::unbounded();
    let spec = kubiq_notebook::env::synthesize(&python, "test");
    let mut k = kernel::start(
        Launch {
            spec,
            cwd: dir.clone(),
            runtime_dir: dir.join("runtime"),
        },
        1,
        tx,
    )
    .expect("the kernel starts");
    assert_eq!(k.language.as_deref(), Some("python"));

    let mut nb = Notebook::new_empty(1);
    let cell = nb.order()[0].clone();

    let (status, count) = run(&mut k, &events, &mut nb, &cell, "print(1+1)\n40 + 2");
    assert_eq!(status, "ok");
    assert_eq!(count, Some(1));
    let view = nb.view(&cell).unwrap();
    assert_eq!(
        view.outputs[0],
        Output::Stream {
            name: "stdout".into(),
            text: "2\n".into()
        }
    );
    let Output::Data {
        execute_result: true,
        bundle,
        ..
    } = &view.outputs[1]
    else {
        panic!("an execute_result: {:?}", view.outputs)
    };
    assert_eq!(bundle[0], ("text/plain".to_string(), "42".to_string()));

    // A PNG display, no matplotlib: a 1x1 image from bytes.
    let png = "import base64\nfrom IPython.display import Image, display\ndisplay(Image(data=base64.b64decode('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYGBgAAAABQABpfZFQAAAAABJRU5ErkJggg==')))";
    let (status, _) = run(&mut k, &events, &mut nb, &cell, png);
    assert_eq!(status, "ok");
    let view = nb.view(&cell).unwrap();
    let Output::Data { bundle, .. } = &view.outputs[0] else {
        panic!("display data")
    };
    let (mime, b64) = output::richest(bundle).unwrap();
    assert_eq!(mime, "image/png");
    assert!(output::base64_decode(b64).unwrap().starts_with(b"\x89PNG"));

    // An error.
    let (status, _) = run(&mut k, &events, &mut nb, &cell, "1/0");
    assert_eq!(status, "error");
    assert!(
        matches!(nb.view(&cell).unwrap().outputs[0], Output::Error { ref ename, .. } if ename == "ZeroDivisionError")
    );

    // Interrupt a sleeping cell.
    let msg_id = k.execute("import time\ntime.sleep(30)").unwrap();
    std::thread::sleep(Duration::from_millis(500));
    k.interrupt().unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    let mut interrupted = false;
    while Instant::now() < until && !interrupted {
        if let Ok((_, KernelEvent::Message(Channel::Shell, msg))) =
            events.recv_timeout(Duration::from_secs(1))
            && msg.parent_id() == msg_id
        {
            interrupted = msg.content.get("status").and_then(Json::as_str) == Some("error");
        }
    }
    assert!(interrupted, "the interrupt ended the run");

    // The serialized notebook carries the outputs in nbformat's shape.
    assert!(
        nb.serialize().contains("\"ename\": \"KeyboardInterrupt\"")
            || nb.serialize().contains("ZeroDivisionError")
    );

    k.shutdown();
    assert!(
        std::fs::read_dir(dir.join("runtime"))
            .unwrap()
            .next()
            .is_none(),
        "the connection file is gone"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ── the worker, as a window drives it ───────────────────────────────────────────────────────────

use kubiq_host::notebook::{Job, Notebooks};
use kubiq_notebook::CellOp;
use kubiq_proto::bus::{Client, HostEnd, Hub, To, hub};
use kubiq_proto::ids::{NotebookRunId, ProjectId};
use kubiq_proto::messages::{Message, Secret};
use kubiq_proto::notebook::{
    KernelChoice, KernelState, NotebookEvent, NotebookRequest, RunPolicy, RunStatus, WidgetChange,
};
use serde_json::{Value, json};
use std::collections::HashMap;

/// A window on one notebook: what it asks, and the widgets as it draws them.
struct Window {
    notebooks: Notebooks,
    client: Client,
    host: HostEnd,
    _hub: Hub,
    project: ProjectId,
    dir: tempfile::TempDir,
    cell: String,
    widgets: HashMap<String, Value>,
    outputs: HashMap<String, Vec<Output>>,
}

impl Window {
    fn open() -> Window {
        let dir = tempfile::tempdir().unwrap();
        let (hub, host) = hub();
        let client = hub.connect();
        let config = dir.path().join("config");
        let notebooks = Notebooks::start(config, host.mailbox(To::Everyone), host.voice());
        let mut window = Window {
            notebooks,
            client,
            host,
            _hub: hub,
            project: ProjectId::generate(),
            dir,
            cell: String::new(),
            widgets: HashMap::new(),
            outputs: HashMap::new(),
        };
        let default_policy = RunPolicy::Ask;
        window.ask(NotebookRequest::Open { default_policy });
        window.cell = window.wait("a snapshot", |e| match e {
            NotebookEvent::Snapshot { cells, .. } => Some(cells[0].id.clone()),
            _ => None,
        });
        window
    }

    fn ask(&self, request: NotebookRequest) {
        self.notebooks.submit(Job::Request {
            client: self.client.id(),
            asker: self.host.mailbox(To::Client(self.client.id())),
            project_id: self.project,
            root: self.dir.path().to_path_buf(),
            path: "a.ipynb".into(),
            request,
        });
    }

    /// The first event `want` answers for; the widgets are kept on the way.
    fn wait<T>(&mut self, what: &str, want: impl Fn(&NotebookEvent) -> Option<T>) -> T {
        self.until(what, |_, e| want(e))
    }

    fn until<T>(&mut self, what: &str, want: impl Fn(&Window, &NotebookEvent) -> Option<T>) -> T {
        let until = Instant::now() + Duration::from_secs(60);
        while Instant::now() < until {
            let Ok(message) = self.client.from_host().recv_timeout(Duration::from_secs(1)) else {
                continue;
            };
            let Message::NotebookEvent { event, .. } = message else {
                continue;
            };
            if let NotebookEvent::Widget { widget, change } = &*event {
                let parse = |s: &str| serde_json::from_str::<Value>(s).unwrap();
                match change {
                    WidgetChange::Open { state } => {
                        self.widgets.insert(widget.clone(), parse(state));
                    }
                    WidgetChange::Update { state } => {
                        let Value::Object(props) = parse(state) else {
                            panic!("an object: {state}")
                        };
                        let model = self.widgets.get_mut(widget).unwrap();
                        for (key, value) in props {
                            model[key] = value;
                        }
                    }
                    WidgetChange::Close => {
                        self.widgets.remove(widget);
                    }
                    WidgetChange::Outputs { outputs } => {
                        self.outputs.insert(widget.clone(), outputs.clone());
                    }
                }
            }
            if let Some(found) = want(self, &event) {
                return found;
            }
            if let NotebookEvent::Failed { error } = &*event {
                panic!("{error}");
            }
        }
        panic!("no {what}");
    }

    fn start(&mut self, choice: KernelChoice) -> String {
        self.ask(NotebookRequest::StartKernel { choice });
        self.wait("kernel", |e| match e {
            NotebookEvent::Kernel {
                state: KernelState::Idle,
                language,
                ..
            } => Some(language.clone().unwrap_or_default()),
            NotebookEvent::Kernel {
                state: KernelState::Dead { tail, .. },
                ..
            } => panic!("{tail}"),
            _ => None,
        })
    }

    fn execute(&mut self, source: &str) {
        let ops = vec![CellOp::Source {
            id: self.cell.clone(),
            source: source.into(),
        }];
        self.ask(NotebookRequest::Edit { rev: 0, ops });
        let (run, cell) = (NotebookRunId::generate(), self.cell.clone());
        self.ask(NotebookRequest::Execute { run, cell });
    }

    fn done(&mut self) -> RunStatus {
        self.wait("end of the run", |e| match e {
            NotebookEvent::Done { status, .. } => Some(*status),
            _ => None,
        })
    }

    /// The cell's outputs as text, from a second look at the document.
    fn cell_text(&mut self) -> String {
        let default_policy = RunPolicy::Ask;
        self.ask(NotebookRequest::Open { default_policy });
        let cells = self.wait("a snapshot", |e| match e {
            NotebookEvent::Snapshot { cells, .. } => Some(cells.clone()),
            _ => None,
        });
        let texts = cells[0].outputs.iter().map(output::agent_text);
        texts.collect::<Vec<_>>().join("\n")
    }

    fn model(&self, name: &str) -> String {
        let found = self.widgets.iter().find(|(_, s)| s["_model_name"] == name);
        found.unwrap_or_else(|| panic!("a {name}")).0.clone()
    }

    /// A local run, an interrupt and `interact`, on whatever kernel runs.
    fn exercise(&mut self) {
        self.execute("print(6 * 7)\n'é' * 3");
        assert_eq!(self.done(), RunStatus::Ok);
        let text = self.cell_text();
        assert!(text.contains("42") && text.contains("ééé"), "{text}");

        self.execute("import time\nprint('on')\ntime.sleep(60)");
        // Of this run: the edit's event still shows the outputs of the run before.
        self.wait("the first output", |e| match e {
            NotebookEvent::Changed { cells, .. } => {
                let mut texts = cells
                    .iter()
                    .flat_map(|c| &c.outputs)
                    .map(output::agent_text);
                texts.any(|t| t == "[stdout]\non\n").then_some(())
            }
            _ => None,
        });
        self.ask(NotebookRequest::Interrupt);
        assert_eq!(self.done(), RunStatus::Aborted);

        self.execute(
            "from ipywidgets import interact, IntSlider\n\
             def f(x):\n    print('square', x * x)\n\
             interact(f, x=IntSlider(value=3, min=0, max=10));",
        );
        assert_eq!(self.done(), RunStatus::Ok);
        let (slider, out) = (self.model("IntSliderModel"), self.model("OutputModel"));
        let shown = |w: &Window, want: &str| {
            let text = w.outputs.get(&out)?.iter().map(output::agent_text);
            (text.collect::<String>() == format!("[stdout]\n{want}\n")).then_some(())
        };
        assert!(shown(self, "square 9").is_some(), "{:?}", self.outputs);
        assert!(!self.cell_text().contains("square"), "the widget holds it");
        // No cell runs now: the slider moves, and the output follows.
        self.ask(NotebookRequest::WidgetUpdate {
            widget: slider.clone(),
            state: json!({"value": 7}).to_string(),
        });
        self.until("the new output", |w, _| shown(w, "square 49"));
        assert_eq!(self.widgets[&slider]["value"], 7);

        // A progress bar is many updates and few events.
        self.execute(
            "from tqdm.notebook import tqdm\nfor _ in tqdm(range(300), mininterval=0): pass",
        );
        assert_eq!(self.done(), RunStatus::Ok);
        let bar = self.model("FloatProgressModel");
        assert_eq!(self.widgets[&bar]["value"], 300.0);
    }
}

#[test]
#[ignore = "needs KUBIQ_TEST_PYTHON with ipykernel, ipywidgets and tqdm"]
fn a_window_runs_interrupts_and_moves_widgets_on_a_local_kernel() {
    let _alone = alone();
    let python = python().expect("KUBIQ_TEST_PYTHON names a Python with ipykernel");
    let mut window = Window::open();
    assert_eq!(window.start(KernelChoice::Interpreter(python)), "python");
    window.exercise();
}

/// A Jupyter Server of this test, killed with it.
struct Server {
    child: std::process::Child,
    url: String,
    _dir: tempfile::TempDir,
}

const TOKEN: &str = "s3cret-test-token";

/// One kernel test at a time: a kernel takes free ports, and one can be the port that the server
/// of another test is about to bind.
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn alone() -> std::sync::MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

impl Server {
    fn start(python: &str, token: &str) -> Server {
        let dir = tempfile::tempdir().unwrap();
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let child = std::process::Command::new(python)
            .args(["-m", "jupyter_server", "--no-browser", "--allow-root"])
            .args(["--ServerApp.ip=127.0.0.1", "--ServerApp.base_url=/lab/"])
            .args([
                format!("--ServerApp.port={port}"),
                format!("--IdentityProvider.token={token}"),
                format!("--ServerApp.root_dir={}", dir.path().display()),
            ])
            .current_dir(dir.path())
            .env("JUPYTER_CONFIG_DIR", dir.path())
            .env("JUPYTER_RUNTIME_DIR", dir.path().join("run"))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let server = Server {
            child,
            url: format!("http://127.0.0.1:{port}/lab"),
            _dir: dir,
        };
        let until = Instant::now() + Duration::from_secs(60);
        while server.try_call("GET").as_deref() != Some("[]") {
            assert!(Instant::now() < until, "the server answers");
            std::thread::sleep(Duration::from_millis(200));
        }
        server
    }

    /// The ids of the kernels that run on the server.
    fn kernels(&self) -> Vec<String> {
        let body = self.call("GET");
        let list: Value = serde_json::from_str(&body).unwrap();
        let ids = list.as_array().unwrap().iter();
        ids.map(|k| k["id"].as_str().unwrap().to_string()).collect()
    }

    fn call(&self, method: &str) -> String {
        self.try_call(method).expect("an answer of the server")
    }

    fn try_call(&self, method: &str) -> Option<String> {
        use std::io::{Read, Write};
        let at = self.url.trim_start_matches("http://");
        let (host, base) = at.split_once('/').unwrap();
        let mut stream = std::net::TcpStream::connect(host).ok()?;
        write!(
            stream,
            "{method} /{base}/api/kernels HTTP/1.0\r\nHost: {host}\r\nAuthorization: token {TOKEN}\r\nContent-Length: 0\r\n\r\n"
        )
        .ok()?;
        let mut text = String::new();
        stream.read_to_string(&mut text).ok()?;
        Some(text.split_once("\r\n\r\n")?.1.trim().to_string())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Such a server refuses a start, an interrupt and a delete without the values of its XSRF check.
#[test]
#[ignore = "needs KUBIQ_TEST_PYTHON with jupyter-server and ipykernel"]
fn a_notebook_runs_on_a_jupyter_server_without_a_token() {
    let _alone = alone();
    let python = python().expect("KUBIQ_TEST_PYTHON names a Python with jupyter-server");
    let server = Server::start(&python, "");
    let mut window = Window::open();
    window.ask(NotebookRequest::ListServer {
        url: server.url.clone(),
        token: None,
    });
    let (url, name) = window.wait("list", |e| match e {
        NotebookEvent::ServerKernels { url, kernels } => {
            Some((url.clone(), kernels[0].name.clone()))
        }
        _ => None,
    });
    window.start(KernelChoice::Server { url, name });
    assert_eq!(server.kernels().len(), 1);
    window.exercise();
    window.ask(NotebookRequest::Shutdown);
    let until = Instant::now() + Duration::from_secs(20);
    while !server.kernels().is_empty() {
        assert!(Instant::now() < until, "the kernel is deleted");
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
#[ignore = "needs KUBIQ_TEST_PYTHON with jupyter-server, ipykernel, ipywidgets and tqdm"]
fn a_notebook_runs_on_a_jupyter_server_with_a_token() {
    let _alone = alone();
    let python = python().expect("KUBIQ_TEST_PYTHON names a Python with jupyter-server");
    let server = Server::start(&python, TOKEN);
    server.call("POST");
    let theirs = server.kernels();
    assert_eq!(theirs.len(), 1, "a kernel of somebody else");

    let mut window = Window::open();
    let list = |token: Option<&str>| NotebookRequest::ListServer {
        url: server.url.clone(),
        token: token.map(Secret::new),
    };
    for wrong in [None, Some("wrong")] {
        window.ask(list(wrong));
        let error = window.wait("refusal", |e| match e {
            NotebookEvent::Failed { error } => Some(error.clone()),
            NotebookEvent::ServerKernels { .. } => panic!("listed without the token"),
            _ => None,
        });
        let want = match wrong {
            Some(_) => "refused the token (403)",
            None => "requires a token (403)",
        };
        assert!(error.contains(want), "{error}");
        assert!(!error.contains("wrong"), "{error}");
    }
    let listed = |e: &NotebookEvent| match e {
        NotebookEvent::ServerKernels { url, kernels } => Some((url.clone(), kernels.clone())),
        _ => None,
    };
    window.ask(list(Some(TOKEN)));
    let (url, kernels) = window.wait("list", listed);
    assert_eq!(url, format!("{}/", server.url));
    window.ask(list(None));
    window.wait("list with the token that is held", listed);

    let kernel = kernels.iter().find(|k| k.language == "python").unwrap();
    let name = kernel.name.clone();
    let language = window.start(KernelChoice::Server { url, name });
    assert_eq!(language, "python");
    assert_eq!(server.kernels().len(), 2);
    window.exercise();

    // `input()` over the same connection.
    window.execute("print('hello', input('name? '))");
    let run = window.wait("question", |e| match e {
        NotebookEvent::InputRequest { run, prompt, .. } => {
            assert_eq!(prompt, "name? ");
            Some(*run)
        }
        _ => None,
    });
    let value = "Ada".to_string();
    window.ask(NotebookRequest::InputReply { run, value });
    assert_eq!(window.done(), RunStatus::Ok);
    assert!(window.cell_text().contains("hello Ada"));

    // Only the kernel of this notebook goes.
    window.ask(NotebookRequest::Shutdown);
    let until = Instant::now() + Duration::from_secs(20);
    while server.kernels() != theirs {
        assert!(Instant::now() < until, "the kernel is deleted");
        std::thread::sleep(Duration::from_millis(200));
    }

    // The server goes away under a kernel: dead, with the reason.
    window.ask(NotebookRequest::Restart { run_all: false });
    window.wait("kernel", |e| {
        let idle = KernelState::Idle;
        matches!(e, NotebookEvent::Kernel { state, .. } if *state == idle).then_some(())
    });
    drop(server);
    let tail = window.wait("the end of the kernel", |e| match e {
        NotebookEvent::Kernel {
            state: KernelState::Dead { tail, .. },
            ..
        } => Some(tail.clone()),
        _ => None,
    });
    assert!(tail.starts_with("Jupyter Server 127.0.0.1:"), "{tail}");
    assert!(!tail.contains(TOKEN));
    // Nothing of the token is on the disk of the host.
    for entry in ignore::WalkBuilder::new(window.dir.path())
        .standard_filters(false)
        .build()
        .flatten()
    {
        if let Ok(bytes) = std::fs::read(entry.path()) {
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains(TOKEN), "{}", entry.path().display());
        }
    }
}
