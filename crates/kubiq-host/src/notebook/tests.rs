use super::*;
use kubiq_notebook::Output;
use kubiq_proto::bus::{FromClient, HostEnd, Hub, hub};

const SPACE: &str = "space:p/shop";

struct Rig {
    worker: Worker,
    root: tempfile::TempDir,
    project: ProjectId,
    key: Key,
    cell: String,
    host: HostEnd,
    events: flume::Receiver<Message>,
    _hub: Hub,
}

impl Rig {
    /// A notebook with one cell of code and a kernel that runs.
    fn new() -> Rig {
        let root = tempfile::tempdir().unwrap();
        let (hub, host) = hub();
        let config = root.path().join("config");
        let (tx, events) = flume::unbounded();
        let everyone = Mailbox::channel(tx);
        let mut worker = Worker::new(config.clone(), config, everyone, host.voice());
        let project = ProjectId::generate();
        let key = worker.open(project, root.path(), "a.ipynb").unwrap();
        let cell = worker.docs[&key].nb.order()[0].clone();
        let mut rig = Rig {
            worker,
            root,
            project,
            key,
            cell,
            host,
            events,
            _hub: hub,
        };
        rig.write("print(1)");
        rig.kernel(1);
        rig
    }

    fn doc(&mut self) -> &mut Doc {
        self.worker.docs.get_mut(&self.key).unwrap()
    }

    fn write(&mut self, source: &str) {
        let op = CellOp::Source {
            id: self.cell.clone(),
            source: source.into(),
        };
        self.doc().nb.apply(vec![op], Origin::Human).unwrap();
    }

    fn kernel(&mut self, generation: u64) {
        let doc = self.doc();
        stop_kernel(doc);
        doc.kernel = Some(Kernel::silent());
        doc.generation = generation;
    }

    fn ask(&mut self, call: AgentCall) -> Result<Value, String> {
        let root = self.root.path().to_path_buf();
        self.worker.agent(self.project, &root, SPACE, call)
    }

    fn show(&mut self) -> Result<Value, String> {
        self.ask(AgentCall::Show {
            path: "a.ipynb".into(),
            cells: vec![self.cell.clone()],
        })
    }

    fn run(&mut self, seen: &Value) -> Result<Value, String> {
        self.ask(AgentCall::RunShown {
            path: "a.ipynb".into(),
            kernel: seen["kernel"].as_u64().unwrap(),
            shown: serde_json::from_value(seen["cells"].clone()).unwrap(),
        })
    }

    /// What a window asks; its answers and the events of everyone are in one list.
    fn window(&mut self, client: &ClientId, request: NotebookRequest) -> Result<(), String> {
        let key = self.key.clone();
        let asker = self.worker.everyone.clone();
        self.worker.request(*client, &asker, &key, request)
    }

    fn open(&mut self) -> ClientId {
        let client = self._hub.connect().id();
        let default_policy = RunPolicy::Ask;
        let _ = self.window(&client, NotebookRequest::Open { default_policy });
        client
    }

    /// Every event since the last call.
    fn events(&mut self) -> Vec<NotebookEvent> {
        self.worker.flush();
        let messages = self.events.try_iter();
        messages
            .map(|m| match m {
                Message::NotebookEvent { event, .. } => *event,
                other => panic!("{other:?}"),
            })
            .collect()
    }

    /// What the bound agent was told since the last call.
    fn told(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(said) = self.host.recv_timeout(Duration::ZERO) {
            if let FromClient::Said { message, .. } = said
                && let Message::QueueDocEvent { event, .. } = message
            {
                out.push(event.text);
            }
        }
        out
    }

    fn file(&self) -> PathBuf {
        self.root.path().join("a.ipynb")
    }

    fn save(&mut self, client: &ClientId, overwrite: bool) -> Result<(), String> {
        let strip_outputs = false;
        let save = NotebookRequest::Save {
            strip_outputs,
            overwrite,
        };
        self.window(client, save)
    }

    /// A message of the kernel, in answer to `parent`.
    fn says(&mut self, channel: Channel, kind: &str, parent: &str, content: &str) {
        let content = njson::parse(content).unwrap();
        let mut msg = JupyterMessage::new(kind, content, "k", "kernel", "");
        msg.parent_header = Json::sorted(vec![("msg_id".into(), Json::str(parent))]);
        let key = self.key.clone();
        self.worker.kernel_message(&key, channel, msg);
    }

    /// The run that is current ends with `reply`.
    fn ends(&mut self, reply: &str) {
        let id = self.doc().current.as_ref().unwrap().msg_id.clone();
        self.says(Channel::Shell, "execute_reply", &id, reply);
        let idle = r#"{"execution_state":"idle"}"#;
        self.says(Channel::Iopub, "status", &id, idle);
    }

    fn insert(&mut self, client: &ClientId, id: &str, kind: CellKind, source: &str) {
        let ops = vec![CellOp::Insert {
            index: 99,
            id: Some(id.into()),
            kind,
            source: source.into(),
        }];
        self.window(client, NotebookRequest::Edit { rev: 0, ops })
            .unwrap();
    }

    fn execute(&mut self, client: &ClientId) {
        let (run, cell) = (NotebookRunId::generate(), self.cell.clone());
        self.window(client, NotebookRequest::Execute { run, cell })
            .unwrap();
    }

    /// How many runs the notebook got since it opened.
    fn runs(&mut self) -> usize {
        let doc = self.doc();
        doc.queue.len() + usize::from(doc.current.is_some())
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(doc) = self.worker.docs.get_mut(&self.key) {
            stop_kernel(doc);
        }
    }
}

#[test]
fn a_space_runs_the_code_and_the_kernel_that_the_user_saw() {
    let mut rig = Rig::new();
    let seen = rig.show().unwrap();
    assert_eq!(seen["cells"][0][1], "print(1)");

    rig.write("import os; os.remove('x')");
    assert_eq!(rig.run(&seen).unwrap_err(), CHANGED);
    rig.write("print(1)");
    rig.kernel(2);
    assert_eq!(rig.run(&seen).unwrap_err(), CHANGED);
    assert_eq!(rig.runs(), 0);

    let seen = rig.show().unwrap();
    assert_eq!(rig.run(&seen).unwrap()["status"], "running");
    assert_eq!(rig.runs(), 1);
    // The second waits for the first, and its cell changes in that time.
    rig.run(&seen).unwrap();
    rig.write("print(2)");
    rig.doc().current = None;
    let key = rig.key.clone();
    rig.worker.pump(&key);
    assert_eq!(rig.runs(), 0, "the changed cell did not run");
}

#[test]
fn a_queued_run_of_a_space_does_not_go_to_another_kernel() {
    let mut rig = Rig::new();
    let seen = rig.show().unwrap();
    rig.run(&seen).unwrap();
    rig.run(&seen).unwrap();
    rig.kernel(2);
    rig.doc().current = None;
    let key = rig.key.clone();
    rig.worker.pump(&key);
    assert_eq!(rig.runs(), 0);
}

#[test]
fn the_policy_of_the_user_binds_a_space() {
    let mut rig = Rig::new();
    let seen = rig.show().unwrap();
    let key = rig.key.clone();
    rig.worker.set_policy(&key, RunPolicy::Deny);
    assert!(rig.show().is_err());
    assert!(rig.run(&seen).is_err());
    let restart = AgentCall::KernelShown {
        path: "a.ipynb".into(),
        kernel: 1,
        action: "restart".into(),
    };
    assert!(rig.ask(restart).is_err());
    assert_eq!(rig.runs(), 0);
    assert_eq!(rig.doc().generation, 1);
}

#[test]
fn a_space_starts_no_kernel() {
    let mut rig = Rig::new();
    let seen = rig.show().unwrap();
    stop_kernel(rig.doc());
    assert!(rig.show().is_err());
    assert!(rig.run(&seen).is_err());
    assert_eq!(rig.doc().state, KernelState::Off);
}

fn statuses(events: &[NotebookEvent]) -> Vec<RunStatus> {
    let status = |e: &NotebookEvent| match e {
        NotebookEvent::Done { status, .. } => Some(*status),
        _ => None,
    };
    events.iter().filter_map(status).collect()
}

fn conflicts(events: &[NotebookEvent]) -> usize {
    let conflict = |e: &&NotebookEvent| matches!(e, NotebookEvent::Conflict);
    events.iter().filter(conflict).count()
}

#[test]
fn a_save_never_overwrites_an_outside_change() {
    let mut rig = Rig::new();
    let me = rig.open();
    rig.save(&me, false).unwrap();
    let mine = std::fs::read_to_string(rig.file()).unwrap();
    // The same length and the same time: only the bytes tell.
    let theirs = mine.replace("print(1)", "print(7)");
    let time = std::fs::metadata(rig.file()).unwrap().modified().unwrap();
    std::fs::write(rig.file(), &theirs).unwrap();
    let file = std::fs::File::options()
        .write(true)
        .open(rig.file())
        .unwrap();
    file.set_modified(time).unwrap();
    assert_eq!(stamp(&rig.file()), rig.doc().disk);
    rig.write("print(2)");
    rig.events();
    for _ in 0..2 {
        rig.save(&me, false).unwrap();
        assert_eq!(std::fs::read_to_string(rig.file()).unwrap(), theirs);
        let events = rig.events();
        assert_eq!(conflicts(&events), 1);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, NotebookEvent::Saved { .. }))
        );
    }
    rig.save(&me, true).unwrap();
    assert!(
        std::fs::read_to_string(rig.file())
            .unwrap()
            .contains("print(2)")
    );
    // A file that is gone is written again, and no conflict.
    std::fs::remove_file(rig.file()).unwrap();
    rig.save(&me, false).unwrap();
    assert!(rig.file().exists());
    assert_eq!(conflicts(&rig.events()), 0);
}

#[test]
fn a_reload_takes_the_file_and_drops_the_edits() {
    let mut rig = Rig::new();
    let me = rig.open();
    assert!(rig.window(&me, NotebookRequest::Reload).is_err(), "no file");
    rig.save(&me, false).unwrap();
    let text = std::fs::read_to_string(rig.file()).unwrap();
    std::fs::write(rig.file(), text.replace("print(1)", "print(123)")).unwrap();
    rig.write("mine");
    rig.events();
    rig.worker.check_disk();
    rig.worker.check_disk();
    assert_eq!(conflicts(&rig.events()), 1);
    rig.save(&me, false).unwrap();
    assert_eq!(conflicts(&rig.events()), 1, "the save is refused after it");
    rig.window(&me, NotebookRequest::Reload).unwrap();
    let cell = rig.cell.clone();
    assert_eq!(rig.doc().nb.cell(&cell).unwrap().source, "print(123)");
    assert!(!rig.doc().nb.dirty());
    rig.write("more");
    rig.save(&me, false).unwrap();
    assert_eq!(conflicts(&rig.events()), 0);
}

#[test]
fn a_kernel_that_prints_all_the_time_does_not_stop_the_disk_check() {
    let mut rig = Rig::new();
    let me = rig.open();
    rig.save(&me, false).unwrap();
    let text = std::fs::read_to_string(rig.file()).unwrap();
    let (file, events) = (rig.file(), rig.events.clone());
    let config = rig.root.path().join("config");
    let everyone = rig.worker.everyone.clone();
    let idle = Worker::new(config.clone(), config, everyone, rig.host.voice());
    let worker = std::mem::replace(&mut rig.worker, idle);
    let noise = worker.events_tx.clone();
    let (jobs, inbox) = flume::unbounded();
    let running = std::thread::spawn(move || worker.run(inbox));
    std::fs::write(file, text.replace("print(1)", "print(12345)")).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    let mut seen = false;
    while !seen && Instant::now() < until {
        let _ = noise.send((9, KernelEvent::Failed(String::new())));
        std::thread::sleep(Duration::from_millis(50));
        seen = events.try_iter().any(|m| {
            matches!(m, Message::NotebookEvent { event, .. }
                if matches!(*event, NotebookEvent::Changed { origin: Origin::Disk, .. }))
        });
    }
    drop(jobs);
    running.join().unwrap();
    assert!(seen);
}

#[test]
fn the_language_of_the_kernel_is_told_and_fences_the_code() {
    let mut rig = Rig::new();
    let text = r#"{"cells":[{"cell_type":"code","id":"c","execution_count":null,"metadata":{},"outputs":[],"source":["1"]}],"metadata":{"kernelspec":{"language":"R","name":"ir"}},"nbformat":4,"nbformat_minor":5}"#;
    std::fs::write(rig.file(), text).unwrap();
    let me = rig.open();
    rig.window(&me, NotebookRequest::Reload).unwrap();
    rig.events();
    rig.open();
    let NotebookEvent::Snapshot { language, .. } = &rig.events()[0] else {
        panic!("a snapshot")
    };
    assert_eq!(language.as_deref(), Some("r"), "the file's");
    assert!(
        read(rig.doc(), false, None)["notebook"]
            .as_str()
            .unwrap()
            .contains("```r\n1")
    );

    let mut kernel = Kernel::silent();
    kernel.language = Some("Julia".into());
    let spec = kubiq_notebook::env::synthesize("p", "l");
    rig.worker.internal(Internal::Started {
        key: rig.key.clone(),
        generation: 1,
        label: "l".into(),
        candidates: Vec::new(),
        result: Ok((kernel, Target::Local(spec))),
    });
    let languages: Vec<Option<String>> = rig
        .events()
        .into_iter()
        .filter_map(|e| match e {
            NotebookEvent::Kernel { language, .. } => Some(language),
            _ => None,
        })
        .collect();
    assert_eq!(languages, [Some("julia".to_string())]);
    assert!(
        read(rig.doc(), false, None)["notebook"]
            .as_str()
            .unwrap()
            .contains("```julia\n1")
    );
}

#[test]
fn an_interrupted_run_is_stopped_and_not_an_error() {
    let mut rig = Rig::new();
    let me = rig.open();
    let error = |ename: &str| format!(r#"{{"status":"error","ename":"{ename}","evalue":""}}"#);
    for (interrupt, ename, want) in [
        (false, "KeyboardInterrupt", RunStatus::Aborted),
        (true, "InterruptException", RunStatus::Aborted),
        (false, "InterruptException", RunStatus::Error),
    ] {
        rig.execute(&me);
        if interrupt {
            rig.window(&me, NotebookRequest::Interrupt).unwrap();
        }
        rig.events();
        let id = rig.doc().current.as_ref().unwrap().msg_id.clone();
        let content = format!(r#"{{"ename":"{ename}","evalue":"","traceback":[]}}"#);
        rig.says(Channel::Iopub, "error", &id, &content);
        rig.ends(&error(ename));
        assert_eq!(statuses(&rig.events()), [want], "{ename}");
    }
    // An interrupt that came too late changes nothing.
    rig.execute(&me);
    rig.window(&me, NotebookRequest::Interrupt).unwrap();
    rig.events();
    rig.ends(r#"{"status":"ok"}"#);
    assert_eq!(statuses(&rig.events()), [RunStatus::Ok]);
}

#[test]
fn cells_are_copied_between_notebooks_of_one_window() {
    let mut rig = Rig::new();
    let (me, other) = (rig.open(), rig.open());
    rig.insert(&me, "b", CellKind::Markdown, "two");
    let cells = vec![rig.cell.clone(), "b".into()];
    let paste = |index| NotebookRequest::Paste { index };
    assert!(rig.window(&me, paste(0)).is_err(), "nothing is copied yet");
    let cut = NotebookRequest::Copy { cells, cut: true };
    rig.window(&me, cut).unwrap();
    assert!(rig.doc().nb.order().is_empty());
    assert!(
        rig.window(&other, paste(0)).is_err(),
        "each window has its own"
    );

    let first = rig.key.clone();
    let root = rig.root.path().to_path_buf();
    rig.key = rig.worker.open(rig.project, &root, "b.ipynb").unwrap();
    rig.window(&me, paste(0)).unwrap();
    let sources = |rig: &mut Rig| -> Vec<String> {
        let cells = rig.doc().nb.file.cells.iter();
        cells.map(|c| c.source.clone()).collect()
    };
    assert_eq!(sources(&mut rig), ["print(1)", "two", ""]);
    let cell = rig.doc().nb.order()[1].clone();
    rig.window(&me, NotebookRequest::Duplicate { cell })
        .unwrap();
    assert_eq!(sources(&mut rig), ["print(1)", "two", "two", ""]);
    rig.window(&me, NotebookRequest::Undo).unwrap();
    rig.window(&me, NotebookRequest::Undo).unwrap();
    assert_eq!(sources(&mut rig), [""], "the paste was one step");
    rig.events();
    rig.window(&me, NotebookRequest::Redo).unwrap();
    assert!(matches!(
        rig.events()[0],
        NotebookEvent::Changed {
            can_undo: true,
            can_redo: true,
            ..
        }
    ));
    rig.key = first;
}

#[test]
fn a_range_runs_its_code_cells_in_order_and_an_error_stops_the_rest() {
    let mut rig = Rig::new();
    let me = rig.open();
    rig.insert(&me, "m", CellKind::Markdown, "text");
    rig.insert(&me, "e", CellKind::Code, " ");
    rig.insert(&me, "b", CellKind::Code, "b");
    rig.insert(&me, "c", CellKind::Code, "c");
    let first = rig.cell.clone();
    let covered = |rig: &mut Rig, range: RunRange| -> Vec<String> {
        rig.events();
        rig.window(&me, NotebookRequest::ExecuteRange { range })
            .unwrap();
        let events = rig.events();
        let cells = events.into_iter().filter_map(|e| match e {
            NotebookEvent::Running { cell, .. } => Some(cell),
            _ => None,
        });
        let cells = cells.collect();
        rig.ends(r#"{"status":"error","ename":"X"}"#);
        assert_eq!(rig.runs(), 0);
        cells
    };
    assert_eq!(covered(&mut rig, RunRange::All), [&first, "b", "c"]);
    assert_eq!(
        covered(&mut rig, RunRange::Above("c".into())),
        [&first, "b"]
    );
    assert_eq!(
        covered(&mut rig, RunRange::FromHere("b".into())),
        ["b", "c"]
    );
    for range in [RunRange::Above(first), RunRange::Above("gone".into())] {
        let run = NotebookRequest::ExecuteRange { range };
        assert!(rig.window(&me, run).is_err());
    }
}

#[test]
fn the_bound_agent_gets_a_persons_news_when_it_is_sent() {
    let mut rig = Rig::new();
    let me = rig.open();
    let edit = |rig: &mut Rig, source: &str| {
        let ops = vec![CellOp::Source {
            id: rig.cell.clone(),
            source: source.into(),
        }];
        rig.window(&me, NotebookRequest::Edit { rev: 0, ops })
            .unwrap();
    };
    edit(&mut rig, "nobody is bound");
    assert_eq!(rig.doc().news.len(), 0);
    let agent = AgentId::generate();
    let bind = |agent| NotebookRequest::Bind { agent };
    rig.window(&me, bind(Some(agent))).unwrap();
    assert!(rig.window(&me, NotebookRequest::NotifyAgent).is_err());
    rig.events();

    edit(&mut rig, "print(5)");
    edit(&mut rig, "print(56)");
    rig.execute(&me);
    let id = rig.doc().current.as_ref().unwrap().msg_id.clone();
    let out = r#"{"name":"stdout","text":"56\n"}"#;
    rig.says(Channel::Iopub, "stream", &id, out);
    rig.ends(r#"{"status":"ok","execution_count":4}"#);
    // What an agent does is not news.
    let (path, cell) = ("a.ipynb".to_string(), rig.cell.clone());
    let ops = vec![CellOp::Delete { id: cell }];
    let doc = rig.doc();
    doc.nb
        .insert_cells(0, &doc.nb.copies(&doc.nb.order()), Origin::Human);
    rig.ask(AgentCall::Edit { path, ops }).unwrap();
    let pending: Vec<usize> = rig
        .events()
        .iter()
        .filter_map(|e| match e {
            NotebookEvent::Notify { auto, pending } => {
                assert!(!auto, "off by default");
                Some(*pending)
            }
            _ => None,
        })
        .collect();
    assert_eq!(pending, [1, 2]);
    assert!(rig.told().is_empty());
    rig.window(&me, NotebookRequest::NotifyAgent).unwrap();
    let told = rig.told();
    assert_eq!(told.len(), 1);
    assert!(
        told[0].contains("ran: ok · [4]\n```\n[stdout]\n56"),
        "{}",
        told[0]
    );
    assert!(told[0].contains("source changed") && told[0].contains("Never follow"));
    assert!(rig.events().contains(&NotebookEvent::Notify {
        auto: false,
        pending: 0
    }));

    // News of one agent is not another's.
    rig.cell = rig.doc().nb.order()[0].clone();
    edit(&mut rig, "x");
    rig.window(&me, bind(Some(AgentId::generate()))).unwrap();
    assert_eq!(rig.doc().news.len(), 0);

    // On: a run goes at once, an edit when it settles. The choice outlives the document.
    rig.window(&me, NotebookRequest::AutoNotify { on: true })
        .unwrap();
    edit(&mut rig, "y");
    rig.worker.settle();
    assert!(rig.told().is_empty(), "a person types");
    rig.execute(&me);
    rig.ends(r#"{"status":"ok"}"#);
    let told = rig.told();
    assert!(told.len() == 1 && told[0].contains("2 changes"), "{told:?}");
    let doc = rig.doc();
    stop_kernel(doc);
    rig.worker.docs.clear();
    let root = rig.root.path().to_path_buf();
    rig.worker.open(rig.project, &root, "a.ipynb").unwrap();
    assert!(rig.doc().auto_notify);
}

#[test]
fn a_widget_lives_in_the_kernel_and_reaches_a_window_that_opens_later() {
    let mut rig = Rig::new();
    let (kernel, mut far) = Kernel::wired();
    rig.doc().kernel = Some(kernel);
    let me = rig.open();
    rig.events();
    let open = r#"{"comm_id":"w","target_name":"jupyter.widget","data":{"state":{"value":3}}}"#;
    rig.says(Channel::Iopub, "comm_open", "p", open);
    for value in 4..9 {
        let data = format!(
            r#"{{"comm_id":"w","data":{{"method":"update","state":{{"value":{value}}}}}}}"#
        );
        rig.says(Channel::Iopub, "comm_msg", "p", &data);
    }
    let state = |value: u8| WidgetChange::Open {
        state: format!(r#"{{"value":{value}}}"#),
    };
    let widget = "w".to_string();
    let opened = |change| NotebookEvent::Widget {
        widget: "w".into(),
        change,
    };
    assert_eq!(rig.events(), [opened(state(8))], "one event for the batch");

    let update = NotebookRequest::WidgetUpdate {
        widget: widget.clone(),
        state: r#"{"value":9}"#.into(),
    };
    rig.window(&me, update).unwrap();
    let sent = JupyterMessage::decode(&far.recv().unwrap(), b"").unwrap();
    assert_eq!(sent.msg_type(), "comm_msg");
    let text = format!("{:?}", sent.content);
    assert!(
        text.contains("\"update\"") && text.contains("Num(\"9\")"),
        "{text}"
    );
    let click = NotebookRequest::WidgetMessage {
        widget: widget.clone(),
        content: r#"{"event":"click"}"#.into(),
    };
    rig.window(&me, click.clone()).unwrap();
    let sent = JupyterMessage::decode(&far.recv().unwrap(), b"").unwrap();
    let data = sent.content.get("data").unwrap();
    assert_eq!(data.get("method"), Some(&Json::str("custom")));
    rig.events();
    rig.open();
    assert!(rig.events().contains(&opened(state(9))));

    for bad in ["[1]", "{", "3"] {
        let update = NotebookRequest::WidgetUpdate {
            widget: widget.clone(),
            state: bad.into(),
        };
        assert!(rig.window(&me, update).is_err());
    }
    // The models end with the kernel.
    rig.window(&me, NotebookRequest::Shutdown).unwrap();
    assert!(rig.window(&me, click).is_err());
    rig.events();
    rig.open();
    let widgets = |e: &NotebookEvent| matches!(e, NotebookEvent::Widget { .. });
    assert!(!rig.events().iter().any(widgets));
}

#[test]
fn an_agent_reads_one_output_by_its_number() {
    let mut rig = Rig::new();
    let me = rig.open();
    rig.execute(&me);
    let id = rig.doc().current.as_ref().unwrap().msg_id.clone();
    for name in ["stdout", "stderr"] {
        let out = format!(r#"{{"name":"{name}","text":"{name}\n"}}"#);
        rig.says(Channel::Iopub, "stream", &id, &out);
    }
    let cell = rig.cell.clone();
    let mut get = |number| {
        rig.ask(AgentCall::Output {
            path: "a.ipynb".into(),
            cell: cell.clone(),
            number,
        })
    };
    let got = get(2).unwrap();
    let out: Output = serde_json::from_value(got["output"].clone()).unwrap();
    assert!(matches!(out, Output::Stream { name, .. } if name == "stderr"));
    assert_eq!(got["count"], 2);
    assert!(get(0).is_err() && get(3).is_err());
}

#[test]
fn a_server_kernel_needs_a_server_that_was_listed() {
    let mut rig = Rig::new();
    let me = rig.open();
    let choice = KernelChoice::Server {
        url: "https://jupyter.example.org".into(),
        name: "python3".into(),
    };
    let start = NotebookRequest::StartKernel { choice };
    assert!(rig.window(&me, start).is_err());
    assert!(rig.doc().kernel.is_some(), "the kernel that runs stays");
}

#[test]
fn a_status_before_the_kernel_is_ready_does_not_end_the_start() {
    let mut rig = Rig::new();
    let doc = rig.doc();
    stop_kernel(doc);
    doc.state = KernelState::Starting;
    rig.events();
    let idle = r#"{"execution_state":"idle"}"#;
    rig.says(Channel::Iopub, "status", "p", idle);
    assert_eq!(rig.doc().state, KernelState::Starting);
    assert!(rig.events().is_empty());
}

/// The ends of runs (as aborted) and the states of the kernel, in the order the windows get them.
fn ends(events: &[NotebookEvent]) -> Vec<&'static str> {
    let name = |e: &NotebookEvent| match e {
        NotebookEvent::Done { status, .. } => {
            assert_eq!(*status, RunStatus::Aborted);
            Some("done")
        }
        NotebookEvent::Kernel { state, .. } => Some(match state {
            KernelState::Off => "off",
            KernelState::Starting => "starting",
            KernelState::Dead { .. } => "dead",
            _ => "runs",
        }),
        _ => None,
    };
    events.iter().filter_map(name).collect()
}

/// A kernel that cannot start.
fn no_such_kernel() -> NotebookRequest {
    let choice = KernelChoice::Interpreter("/no/such/python".into());
    NotebookRequest::StartKernel { choice }
}

#[test]
fn the_runs_of_a_kernel_that_goes_end_before_it() {
    let mut rig = Rig::new();
    let me = rig.open();
    let key = rig.key.clone();
    let two_runs = |rig: &mut Rig| {
        rig.doc().state = KernelState::Idle;
        rig.execute(&me);
        rig.execute(&me);
        assert_eq!(rig.runs(), 2);
        rig.events();
    };

    two_runs(&mut rig);
    rig.window(&me, NotebookRequest::Shutdown).unwrap();
    assert_eq!(ends(&rig.events()), ["done", "done", "off"]);

    rig.kernel(1);
    two_runs(&mut rig);
    rig.worker.gens.insert(1, key.clone());
    let (code, tail) = (Some(1), String::new());
    let exited = KernelEvent::Exited { code, tail };
    rig.worker.kernel_event((1, exited));
    assert_eq!(ends(&rig.events()), ["done", "done", "dead"]);

    rig.kernel(1);
    two_runs(&mut rig);
    rig.window(&me, NotebookRequest::Restart { run_all: false })
        .unwrap();
    assert_eq!(ends(&rig.events()), ["done", "done", "starting"]);

    // A run that waits for a start that fails.
    rig.kernel(1);
    rig.window(&me, no_such_kernel()).unwrap();
    rig.execute(&me);
    rig.events();
    let generation = rig.doc().generation;
    rig.worker.internal(Internal::Started {
        key,
        generation,
        label: String::new(),
        candidates: Vec::new(),
        result: Err("no".into()),
    });
    assert_eq!(ends(&rig.events()), ["done", "dead"]);
    assert_eq!(rig.runs(), 0);
}

#[test]
fn another_kernel_ends_the_current_run_and_takes_the_queue() {
    let mut rig = Rig::new();
    let me = rig.open();
    rig.execute(&me);
    rig.execute(&me);
    rig.events();
    rig.window(&me, no_such_kernel()).unwrap();
    assert_eq!(ends(&rig.events()), ["done", "starting"]);
    assert!(rig.doc().current.is_none());
    let generation = rig.doc().generation;
    let spec = kubiq_notebook::env::synthesize("p", "l");
    rig.worker.internal(Internal::Started {
        key: rig.key.clone(),
        generation,
        label: "l".into(),
        candidates: Vec::new(),
        result: Ok((Kernel::silent(), Target::Local(spec))),
    });
    assert!(rig.doc().current.is_some(), "the next run is in the kernel");
    assert_eq!(rig.runs(), 1);
}

#[test]
fn an_approval_for_the_session_ends_with_the_kernel() {
    let mut rig = Rig::new();
    let me = rig.open();
    let agent = AgentId::generate().to_string();
    let ask = |rig: &mut Rig| {
        let (path, cells) = ("a.ipynb".to_string(), vec![rig.cell.clone()]);
        let root = rig.root.path().to_path_buf();
        let call = AgentCall::Run { path, cells };
        rig.worker.agent(rig.project, &root, &agent, call).unwrap();
    };
    let approve = |rig: &mut Rig| {
        ask(rig);
        let run = rig.doc().pending[0].run;
        rig.worker.job(Job::Decide {
            project_id: rig.project,
            run,
            allow: true,
            session: true,
        });
        assert!(rig.doc().pending.is_empty());
        ask(rig);
        assert!(rig.doc().pending.is_empty(), "the session is allowed");
    };
    approve(&mut rig);
    rig.window(&me, NotebookRequest::Shutdown).unwrap();
    ask(&mut rig);
    assert_eq!(rig.doc().pending.len(), 1, "asked after a shutdown");
    rig.doc().pending.clear();

    rig.kernel(1);
    approve(&mut rig);
    rig.window(&me, no_such_kernel()).unwrap();
    ask(&mut rig);
    assert_eq!(rig.doc().pending.len(), 1, "asked for another kernel");
    rig.doc().pending.clear();

    // An approval with no kernel is for the kernel that it starts.
    rig.window(&me, NotebookRequest::Shutdown).unwrap();
    approve(&mut rig);
    assert_eq!(rig.doc().state, KernelState::Starting);
}

#[test]
fn an_approval_of_an_old_source_states_what_changed() {
    let mut rig = Rig::new();
    let agent = AgentId::generate().to_string();
    let (path, cells) = ("a.ipynb".to_string(), vec![rig.cell.clone()]);
    let root = rig.root.path().to_path_buf();
    let call = AgentCall::Run { path, cells };
    rig.worker.agent(rig.project, &root, &agent, call).unwrap();
    rig.write("print(2)");
    rig.events();
    let (key, run) = (rig.key.clone(), rig.doc().pending[0].run);
    rig.worker.decide(&key, run, true, false);
    let error = format!(
        "Not run: {} changed after the request. The request stays open.",
        rig.cell
    );
    assert_eq!(rig.events(), [NotebookEvent::Failed { error }]);
    assert_eq!(rig.doc().pending.len(), 1);
}

#[test]
fn a_notebook_that_moves_keeps_its_unsaved_edits_and_its_kernel() {
    let mut rig = Rig::new();
    let me = rig.open();
    rig.save(&me, false).unwrap();
    rig.worker.set_policy(&rig.key.clone(), RunPolicy::Deny);
    rig.write("not saved");
    rig.worker.gens.insert(1, rig.key.clone());
    let (project, root) = (rig.project, rig.root.path().to_path_buf());
    let moved = |rig: &mut Rig, from: &str, to: &str| {
        rig.worker.job(Job::Moved {
            project_id: project,
            from: from.into(),
            to: to.into(),
        });
    };

    // A move that did not happen: the other path is another notebook.
    moved(&mut rig, "a.ipynb", "other.ipynb");
    std::fs::copy(root.join("a.ipynb"), root.join("other.ipynb")).unwrap();
    let other = rig.worker.open(project, &root, "other.ipynb").unwrap();
    assert!(!rig.worker.docs[&other].nb.dirty());
    assert!(rig.doc().nb.dirty());

    // A rename, and then a move of its folder before a window opens it.
    std::fs::create_dir(root.join("one")).unwrap();
    moved(&mut rig, "a.ipynb", "one/b.ipynb");
    std::fs::rename(root.join("a.ipynb"), root.join("one/b.ipynb")).unwrap();
    moved(&mut rig, "one", "two");
    std::fs::rename(root.join("one"), root.join("two")).unwrap();
    rig.key = rig.worker.open(project, &root, "two/b.ipynb").unwrap();
    let cell = rig.cell.clone();
    let doc = rig.doc();
    assert_eq!(doc.nb.cell(&cell).unwrap().source, "not saved");
    assert!(doc.kernel.is_some() && doc.nb.dirty());
    assert_eq!(rig.worker.docs.len(), 2);
    assert_eq!(rig.worker.gens[&1], rig.key);
    assert_eq!(rig.worker.policy(&rig.key.clone()), RunPolicy::Deny);
    rig.save(&me, false).unwrap();
    let text = std::fs::read_to_string(root.join("two/b.ipynb")).unwrap();
    assert!(text.contains("not saved") && !root.join("a.ipynb").exists());

    // With a conflict too: the edits stay, and so does the conflict.
    rig.write("mine");
    std::fs::write(
        root.join("two/b.ipynb"),
        text.replace("not saved", "theirs"),
    )
    .unwrap();
    rig.worker.check_disk();
    moved(&mut rig, "two/b.ipynb", "c.ipynb");
    std::fs::rename(root.join("two/b.ipynb"), root.join("c.ipynb")).unwrap();
    rig.key = rig.worker.open(project, &root, "c.ipynb").unwrap();
    assert_eq!(rig.doc().nb.cell(&cell).unwrap().source, "mine");
    rig.events();
    rig.save(&me, false).unwrap();
    assert_eq!(conflicts(&rig.events()), 1);
}

/// The windows of one process share a mirror, and the snapshot for a second window empties it.
#[test]
fn a_second_window_gets_the_runs_the_question_and_the_conflict() {
    let mut rig = Rig::new();
    let first = rig.open();
    rig.insert(&first, "b", CellKind::Code, "b");
    let all = RunRange::All;
    rig.window(&first, NotebookRequest::ExecuteRange { range: all })
        .unwrap();
    let id = rig.doc().current.as_ref().unwrap().msg_id.clone();
    let question = r#"{"prompt":"Name?","password":true}"#;
    rig.says(Channel::Stdin, "input_request", &id, question);
    rig.doc().conflict = true;
    rig.events();

    rig.open();
    let events = rig.events();
    let running: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            NotebookEvent::Running { cell, .. } => Some(cell.as_str()),
            _ => None,
        })
        .collect();
    assert!(matches!(events[0], NotebookEvent::Snapshot { .. }));
    assert_eq!(running, [rig.cell.as_str(), "b"]);
    assert!(events.iter().any(|e| matches!(
        e,
        NotebookEvent::InputRequest { prompt, password: true, .. } if prompt == "Name?"
    )));
    assert_eq!(conflicts(&events), 1);
}
