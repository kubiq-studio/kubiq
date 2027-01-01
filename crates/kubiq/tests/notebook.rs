//! The notebook viewer, driven through a real window: what the keys and the typed text send to the
//! host, and what an event from the host does to the cell being edited.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use chrono::Utc;
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext, WindowHandle};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::state::notebook::{Confirm, Key, View, notebooks};
use kubiq::state::workbench::FileDialog;
use kubiq::state::{RailMode, WindowRegistry};
use kubiq_proto::bus::{self, FromClient, To};
use kubiq_proto::files::{FileContents, FileVersion};
use kubiq_proto::ids::{NotebookRunId, ProjectId};
use kubiq_proto::messages::Message;
use kubiq_proto::notebook::{
    CellKind, CellOp, CellView, KernelState, NotebookEvent, NotebookRequest, Origin, Output,
    RunPolicy,
};
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot};

const PATIENCE: Duration = Duration::from_millis(150);
const PATH: &str = "a.ipynb";

fn cell(id: &str, kind: CellKind, source: &str) -> CellView {
    CellView {
        id: id.into(),
        kind,
        source: source.into(),
        execution_count: None,
        outputs: Vec::new(),
        stale: false,
    }
}

fn code(id: &str, source: &str) -> CellView {
    cell(id, CellKind::Code, source)
}

fn printed(text: &str) -> Output {
    Output::Stream {
        name: "stdout".into(),
        text: text.into(),
    }
}

struct Book {
    state: Entity<AppState>,
    window: WindowHandle<Root>,
    host: bus::HostEnd,
    key: Key,
    rev: u64,
    order: Vec<String>,
}

impl Book {
    fn open(cells: Vec<CellView>, language: &str, cx: &mut TestAppContext) -> Self {
        let snapshot = a_project();
        let project = snapshot.record.id;
        let (hub, host) = bus::hub();
        cx.update(|cx| {
            gpui_component::init(cx);
            kubiq::app::install_key_bindings(cx);
            kubiq::theme::set_mode(kubiq::app::boot_theme(), cx);
            BusHub::install(hub, cx);
            WindowRegistry::install(cx);
            cx.global_mut::<WindowRegistry>().apply(snapshot);
        });
        let held: Rc<RefCell<Option<Entity<AppState>>>> = Rc::default();
        let taken = held.clone();
        let window = cx.add_window(move |window, cx| {
            let state = cx.new(|cx| AppState::for_project(Some(project), 'A', window, cx));
            *taken.borrow_mut() = Some(state.clone());
            Root::new(state, window, cx)
        });
        cx.run_until_parked();
        let state = held
            .borrow_mut()
            .take()
            .expect("the window built its state");
        let mut book = Book {
            state,
            window,
            host,
            key: (project, PATH.into()),
            rev: 1,
            order: cells.iter().map(|c| c.id.clone()).collect(),
        };
        book.show(cx);
        book.event(
            NotebookEvent::Snapshot {
                rev: 1,
                cells,
                dirty: false,
                can_undo: false,
                can_redo: false,
                kernel: KernelState::Idle,
                kernel_label: None,
                language: Some(language.into()),
                policy: RunPolicy::Ask,
                bound: None,
                auto_notify: false,
                pending_notify: 0,
            },
            cx,
        );
        book.command(cx);
        book.sent();
        book
    }

    /// The list takes the keyboard.
    fn command(&mut self, cx: &mut TestAppContext) {
        let focus = self.view(cx, |v| v.focus.clone()).expect("the viewer drew");
        self.window
            .update(cx, |_, window, cx| window.focus(&focus, cx))
            .unwrap();
        cx.run_until_parked();
    }

    fn deliver(&self, message: Message, cx: &mut TestAppContext) {
        self.host.send(To::Everyone, message);
        cx.run_until_parked();
    }

    fn event(&self, event: NotebookEvent, cx: &mut TestAppContext) {
        self.deliver(
            Message::NotebookEvent {
                project_id: self.key.0,
                path: PATH.into(),
                event: Box::new(event),
            },
            cx,
        );
    }

    /// The host changed these cells.
    fn changed(&mut self, cells: Vec<CellView>, origin: Origin, cx: &mut TestAppContext) {
        self.rev += 1;
        self.event(
            NotebookEvent::Changed {
                rev: self.rev,
                order: self.order.clone(),
                cells,
                stale: Vec::new(),
                origin,
                dirty: true,
                can_undo: true,
                can_redo: false,
            },
            cx,
        );
    }

    fn keys(&self, keys: &str, cx: &mut TestAppContext) {
        cx.simulate_keystrokes(self.window.into(), keys);
        cx.run_until_parked();
    }

    fn type_text(&self, text: &str, cx: &mut TestAppContext) {
        cx.simulate_input(self.window.into(), text);
        cx.run_until_parked();
    }

    /// Open the notebook's tab, as a click in the explorer does.
    fn show(&self, cx: &mut TestAppContext) {
        self.window
            .update(cx, |_, window, cx| {
                window.activate_window();
                self.state.update(cx, |state, cx| {
                    state.set_rail_mode(RailMode::IDE, cx);
                    state.select_file(PATH.to_string(), cx)
                });
            })
            .unwrap();
        cx.run_until_parked();
        self.contents(cx);
    }

    /// The host gives the file that the tab asked for.
    fn contents(&self, cx: &mut TestAppContext) {
        self.deliver(
            Message::ProjectFileContents {
                project_id: self.key.0,
                rel_path: PATH.into(),
                contents: FileContents {
                    bytes: b"{}".to_vec(),
                    len: 2,
                    truncated: false,
                    is_binary: false,
                    version: Some(FileVersion {
                        len: 2,
                        modified: None,
                    }),
                },
            },
            cx,
        );
    }

    fn close_tab(&self, cx: &mut TestAppContext) {
        self.state.update(cx, |state, cx| {
            let at = state.open_project(cx).unwrap().editor.active;
            state.close_editor_tab(at, cx)
        });
        cx.run_until_parked();
    }

    fn tab_is_open(&self, cx: &mut TestAppContext) -> bool {
        cx.update(|cx| {
            let open = self.state.read(cx).open_project(cx).unwrap();
            open.editor.open.iter().any(|file| file.path == PATH)
        })
    }

    /// The question that the window shows about a file.
    fn question(&self, cx: &mut TestAppContext) -> Option<FileDialog> {
        cx.update(|cx| self.state.read(cx).workbench.file_dialog.clone())
    }

    /// Say yes to it.
    fn answer(&self, cx: &mut TestAppContext) {
        self.window
            .update(cx, |_, window, cx| {
                self.state
                    .update(cx, |state, cx| state.confirm_file_dialog(window, cx))
            })
            .unwrap();
        cx.run_until_parked();
    }

    /// Press the element with this selector.
    fn press(&self, selector: &'static str, cx: &mut TestAppContext) {
        let mut vcx = VisualTestContext::from_window(self.window.into(), cx);
        let bounds = vcx.debug_bounds(selector);
        let bounds = bounds.unwrap_or_else(|| panic!("{selector} is drawn"));
        vcx.simulate_click(bounds.center(), Default::default());
        vcx.run_until_parked();
    }

    /// Open the kernel list at the bottom of the window and press its last row.
    fn last_kernel_row(&self, cx: &mut TestAppContext) {
        let key = (self.key.clone(), self.state.entity_id());
        cx.update(|cx| {
            let view = notebooks(cx).views.get_mut(&key).unwrap();
            view.picker = Some((300., 9999.));
            cx.refresh_windows();
        });
        cx.run_until_parked();
        let mut vcx = VisualTestContext::from_window(self.window.into(), cx);
        let bottom = vcx.update(|window, _| window.viewport_size().height);
        // The list stands 8 pixels above the edge, and a row is 28 high.
        let at = gpui::point(gpui::px(330.), bottom - gpui::px(28.));
        vcx.simulate_click(at, Default::default());
        vcx.run_until_parked();
    }

    /// The notebook requests since the last call, in order.
    fn sent(&self) -> Vec<NotebookRequest> {
        let mut out = Vec::new();
        while let Ok(event) = self.host.recv_timeout(PATIENCE) {
            if let FromClient::Said {
                message: Message::Notebook { request, .. },
                ..
            } = event
            {
                out.push(request);
            }
        }
        out
    }

    fn view<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&View) -> R) -> R {
        let key = (self.key.clone(), self.state.entity_id());
        cx.update(|cx| f(notebooks(cx).views.get(&key).expect("the viewer drew")))
    }

    fn selected(&self, cx: &mut TestAppContext) -> String {
        self.view(cx, |v| v.selected.clone().unwrap_or_default())
    }

    fn field(&self, cx: &mut TestAppContext) -> Option<String> {
        let input = self.view(cx, |v| v.edit.as_ref().map(|e| e.input.clone()))?;
        Some(cx.update(|cx| input.read(cx).value().to_string()))
    }
}

fn source(id: &str, text: &str) -> CellOp {
    CellOp::Source {
        id: id.into(),
        source: text.into(),
    }
}

fn ops(request: &NotebookRequest) -> &[CellOp] {
    match request {
        NotebookRequest::Edit { ops, .. } => ops,
        other => panic!("not an edit: {other:?}"),
    }
}

/// Typing goes to the host after a pause, and always before the run that needs it.
#[gpui::test]
fn typed_text_reaches_the_host_before_the_run(cx: &mut TestAppContext) {
    let book = Book::open(vec![code("a", ""), code("b", "2")], "python", cx);
    book.keys("enter", cx);
    assert_eq!(book.field(cx).as_deref(), Some(""));
    book.type_text("x = 1", cx);
    assert!(book.sent().is_empty(), "the person still types");
    cx.executor().advance_clock(Duration::from_millis(350));
    cx.run_until_parked();
    let sent = book.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(ops(&sent[0]), [source("a", "x = 1")]);

    // No pause this time: the run takes the text along.
    book.type_text("0", cx);
    book.keys("shift-enter", cx);
    let sent = book.sent();
    assert_eq!(ops(&sent[0]), [source("a", "x = 10")]);
    assert!(matches!(&sent[1], NotebookRequest::Execute { cell, .. } if cell == "a"));
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(book.selected(cx), "b");
    assert_eq!(book.field(cx), None, "the editor closed");
}

#[gpui::test]
fn the_keys_move_collapse_and_walk_the_results(cx: &mut TestAppContext) {
    let mut first = code("a", "1");
    first.outputs = vec![printed("one\n"), printed("two\n")];
    let book = Book::open(vec![first, code("b", "2"), code("c", "3")], "python", cx);
    assert_eq!(book.selected(cx), "a");
    book.keys("down j", cx);
    assert_eq!(book.selected(cx), "c");
    book.keys("up k", cx);
    assert_eq!(book.selected(cx), "a");
    book.keys("left", cx);
    assert!(book.view(cx, |v| v.is_shut("a")));
    book.keys("right", cx);
    assert!(!book.view(cx, |v| v.is_shut("a")));

    book.keys("shift-down", cx);
    assert_eq!(book.view(cx, |v| v.result), Some(0));
    book.keys("down left", cx);
    assert_eq!(book.view(cx, |v| v.result), Some(1));
    assert!(!book.view(cx, |v| v.result_open("a", 1)));
    assert!(book.view(cx, |v| v.result_open("a", 0)));
    book.keys("escape", cx);
    assert_eq!(book.view(cx, |v| v.result), None);
    assert_eq!(book.selected(cx), "a");
    assert!(book.sent().is_empty(), "looking sends nothing");
}

#[gpui::test]
fn the_cell_keys_send_their_requests(cx: &mut TestAppContext) {
    let book = Book::open(vec![code("a", "1"), code("b", "2")], "python", cx);
    book.keys("alt-down", cx);
    book.keys("alt-up", cx);
    book.keys("shift-d", cx);
    book.keys("c", cx);
    book.keys("v", cx);
    book.keys("shift-v", cx);
    book.keys("z", cx);
    book.keys("shift-z", cx);
    book.keys("m", cx);
    let sent = book.sent();
    let a = || "a".to_string();
    assert_eq!(ops(&sent[0]), [CellOp::Move { id: a(), to: 1 }]);
    // Already first: nothing for alt-up.
    assert_eq!(sent[1], NotebookRequest::Duplicate { cell: a() });
    assert_eq!(
        sent[2],
        NotebookRequest::Copy {
            cells: vec![a()],
            cut: false
        }
    );
    assert_eq!(sent[3], NotebookRequest::Paste { index: 1 });
    assert_eq!(sent[4], NotebookRequest::Paste { index: 0 });
    assert_eq!(sent[5], NotebookRequest::Undo);
    assert_eq!(sent[6], NotebookRequest::Redo);
    assert_eq!(
        ops(&sent[7]),
        [CellOp::Kind {
            id: a(),
            kind: CellKind::Markdown
        }]
    );
    assert_eq!(sent.len(), 8);

    // A chord needs both keys, one after the other.
    book.keys("d j k d", cx);
    assert!(book.sent().is_empty());
    book.keys("escape d d", cx);
    let sent = book.sent();
    assert_eq!(ops(&sent[0]), [CellOp::Delete { id: a() }]);
}

/// A new cell is selected when it comes, and its editor opens.
#[gpui::test]
fn an_added_cell_opens_when_the_host_has_it(cx: &mut TestAppContext) {
    let mut book = Book::open(vec![code("a", "1")], "python", cx);
    book.keys("shift-enter", cx);
    let sent = book.sent();
    let CellOp::Insert {
        index,
        id: Some(id),
        ..
    } = &ops(&sent[1])[0]
    else {
        panic!("{sent:?}");
    };
    assert_eq!(*index, 1);
    assert_eq!(book.field(cx), None);
    book.order = vec!["a".into(), id.clone()];
    book.changed(vec![code(id, "")], Origin::Human, cx);
    assert_eq!(&book.selected(cx), id);
    assert_eq!(book.field(cx).as_deref(), Some(""));
    book.type_text("y", cx);
    assert_eq!(book.field(cx).as_deref(), Some("y"));
}

#[gpui::test]
fn an_outside_edit_does_not_take_the_typed_text(cx: &mut TestAppContext) {
    let mut book = Book::open(vec![code("a", "old"), code("b", "2")], "python", cx);
    let agent = || Origin::Agent("ag".into());
    book.keys("enter", cx);
    // Nothing typed yet: the field shows the new text.
    book.changed(vec![code("a", "agent")], agent(), cx);
    assert_eq!(book.field(cx).as_deref(), Some("agent"));
    assert!(book.view(cx, |v| v.edit.as_ref().unwrap().note.is_none()));

    book.keys("cmd-a", cx);
    book.keys("ctrl-a", cx);
    book.type_text("mine", cx);
    let typed = book.field(cx).unwrap();
    assert!(typed.contains("mine"));
    // Another cell changed: nothing for this one.
    book.changed(vec![code("b", "22")], agent(), cx);
    assert!(book.view(cx, |v| v.edit.as_ref().unwrap().note.is_none()));
    book.changed(vec![code("a", "agent again")], agent(), cx);
    assert_eq!(book.field(cx).as_deref(), Some(typed.as_str()));
    assert_eq!(
        book.view(cx, |v| v.edit.as_ref().unwrap().note.clone())
            .as_deref(),
        Some("agent again")
    );
    // The note is open: the text does not go by itself.
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    assert!(book.sent().is_empty());
    // Leaving the cell is the person's step.
    book.keys("escape", cx);
    let sent = book.sent();
    assert_eq!(ops(&sent[0]), [source("a", &typed)]);
}

/// A long notebook costs what is on screen.
#[gpui::test]
fn a_long_notebook_measures_only_what_shows(cx: &mut TestAppContext) {
    let cells = (0..2000)
        .map(|n| {
            let mut c = code(&format!("c{n}"), &format!("print({n})\n{n}"));
            c.outputs = vec![printed("line\n")];
            c
        })
        .collect();
    let mut book = Book::open(cells, "python", cx);
    let list = |cx: &mut TestAppContext| {
        let key = book.key.clone();
        book.state.update(cx, |_, cx| {
            kubiq::ui::cells::page::page(cx, &key).list.clone().unwrap()
        })
    };
    let list = list(cx);
    assert_eq!(list.item_count(), 2001);
    let measured = (0..2001)
        .filter(|i| list.bounds_for_item(*i).is_some())
        .count();
    assert!((1..100).contains(&measured), "{measured} rows measured");

    // Somewhere in the middle, an output that grows far above does not move the page.
    list.scroll_to(gpui::ListOffset {
        item_ix: 1000,
        offset_in_item: gpui::px(7.),
    });
    let mut vcx = VisualTestContext::from_window(book.window.into(), cx);
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
    let mut grown = code("c3", "print(3)");
    grown.outputs = vec![printed(&"more\n".repeat(20))];
    book.changed(vec![grown], Origin::Human, cx);
    let top = list.logical_scroll_top();
    assert_eq!(top.item_ix, 1000);
    assert_eq!(top.offset_in_item, gpui::px(7.));
}

#[gpui::test]
fn a_bash_kernel_is_not_python(cx: &mut TestAppContext) {
    let book = Book::open(vec![code("a", "echo 1")], "bash", cx);
    book.keys("enter", cx);
    let input = book
        .view(cx, |v| v.edit.as_ref().map(|e| e.input.clone()))
        .unwrap();
    let language = cx.update(|cx| input.read(cx).language_name().to_string());
    assert_eq!(language, "bash");
}

/// A tab with edits that are not in the file asks before it closes, as a text file's does, and
/// the yes drops them in the host too.
#[gpui::test]
fn closing_a_changed_notebook_asks_first(cx: &mut TestAppContext) {
    let mut book = Book::open(vec![code("a", "")], "python", cx);
    let discard = FileDialog::DiscardChanges {
        key: PATH.to_string(),
    };
    // Text that is still in its pause is an edit.
    book.keys("enter", cx);
    book.type_text("typed", cx);
    book.close_tab(cx);
    assert_eq!(book.question(cx), Some(discard.clone()));
    assert!(book.tab_is_open(cx), "no answer yet");
    book.answer(cx);
    assert!(!book.tab_is_open(cx));
    let sent = book.sent();
    assert_eq!(sent, [NotebookRequest::Reload], "nothing of it is kept");

    // So is a change that the host holds. This time the panel goes first, as with a tab's ×.
    book.show(cx);
    book.changed(vec![code("a", "theirs")], Origin::Agent("ag".into()), cx);
    let project = book.key.0;
    let holds = cx.update(|cx| book.state.read(cx).project_holds(project, cx).files);
    assert_eq!(holds, 1, "the window's own close counts it");
    book.sent();
    book.state
        .update(cx, |state, cx| state.closed_file_panel(PATH, cx));
    cx.run_until_parked();
    assert_eq!(book.question(cx), Some(discard));
    assert!(book.tab_is_open(cx) && book.sent().is_empty());
    book.state
        .update(cx, |state, cx| state.close_file_dialog(cx));

    // A saved notebook closes at once, and the host is not told: the kernel stays.
    book.event(NotebookEvent::Saved { rev: book.rev }, cx);
    book.close_tab(cx);
    assert_eq!(book.question(cx), None);
    assert!(!book.tab_is_open(cx));
    book.show(cx);
    let sent = book.sent();
    assert!(sent.is_empty(), "the document is still there: {sent:?}");
}

/// Each window is a client of the host, so each one opens the notebook. Without that, the host
/// drops the document when the first window goes.
#[gpui::test]
fn a_second_window_opens_the_notebook_too(cx: &mut TestAppContext) {
    let book = Book::open(vec![code("a", "1")], "python", cx);
    let project = book.key.0;
    let held: Rc<RefCell<Option<Entity<AppState>>>> = Rc::default();
    let taken = held.clone();
    let window = cx.add_window(move |window, cx| {
        let state = cx.new(|cx| AppState::for_project(Some(project), 'B', window, cx));
        *taken.borrow_mut() = Some(state.clone());
        Root::new(state, window, cx)
    });
    cx.run_until_parked();
    let second = held.borrow_mut().take().unwrap();
    assert!(book.sent().is_empty(), "no tab in it yet");
    let second = Book {
        state: second,
        window,
        ..book
    };
    second.show(cx);
    let sent = second.sent();
    let opens = |r: &NotebookRequest| matches!(r, NotebookRequest::Open { .. });
    assert_eq!(sent.iter().filter(|r| opens(r)).count(), 1, "{sent:?}");
}

/// The last row of the kernel list ends the kernel: at once when nothing runs, else after a yes.
#[gpui::test]
fn the_kernel_list_shuts_the_kernel_down(cx: &mut TestAppContext) {
    let book = Book::open(vec![code("a", "1")], "python", cx);
    let shut = [NotebookRequest::Shutdown];
    book.last_kernel_row(cx);
    assert_eq!(book.sent(), shut);

    book.event(
        NotebookEvent::Running {
            run: NotebookRunId::generate(),
            cell: "a".into(),
            origin: Origin::Human,
        },
        cx,
    );
    book.last_kernel_row(cx);
    assert!(book.sent().is_empty(), "a cell runs: no kernel ends yet");
    assert_eq!(
        book.view(cx, |v| v.confirm.clone()),
        Some(Confirm::Shutdown)
    );
    book.press("nb-confirm-confirm", cx);
    assert_eq!(book.sent(), shut);

    // No kernel, no such row: the last one is the server's.
    book.event(
        NotebookEvent::Kernel {
            state: KernelState::Off,
            label: None,
            language: None,
        },
        cx,
    );
    book.last_kernel_row(cx);
    assert!(book.sent().is_empty());
    assert!(book.view(cx, |v| v.server.is_some()));
}

/// The token goes to the host once and leaves the field; a kernel of the server starts only after
/// the person agreed to run code there.
#[gpui::test]
fn the_server_token_leaves_the_form(cx: &mut TestAppContext) {
    let book = Book::open(vec![code("a", "1")], "python", cx);
    let key = (book.key.clone(), book.state.entity_id());
    // Open the kernel list and press down its rows until one of them did what `done` looks for.
    let pick = |cx: &mut TestAppContext, done: &dyn Fn(&View) -> bool| {
        for y in (304..600).step_by(12) {
            cx.update(|cx| {
                let view = notebooks(cx).views.get_mut(&key).unwrap();
                view.picker = Some((300., 300.));
                cx.refresh_windows();
            });
            cx.run_until_parked();
            let mut vcx = VisualTestContext::from_window(book.window.into(), cx);
            vcx.simulate_click(
                gpui::point(gpui::px(330.), gpui::px(y as f32)),
                Default::default(),
            );
            vcx.run_until_parked();
            if book.view(cx, |v| done(v)) {
                return;
            }
        }
        panic!("no row did it");
    };
    pick(cx, &|v| v.server.is_some());
    let token = book
        .view(cx, |v| v.server.as_ref().map(|s| s.token.clone()))
        .expect("the form opened");
    book.type_text("http://box:8888", cx);
    book.window
        .update(cx, |_, window, cx| {
            token.update(cx, |s, cx| s.focus(window, cx))
        })
        .unwrap();
    cx.run_until_parked();
    book.type_text("s3cret", cx);
    book.keys("enter", cx);
    let sent = book.sent();
    let Some(NotebookRequest::ListServer {
        url,
        token: Some(_),
    }) = sent.last()
    else {
        panic!("{sent:?}");
    };
    assert_eq!(url, "http://box:8888");
    assert_eq!(cx.update(|cx| token.read(cx).value().to_string()), "");

    book.event(
        NotebookEvent::ServerKernels {
            url: "http://box:8888".into(),
            kernels: vec![kubiq_proto::notebook::ServerKernel {
                name: "python3".into(),
                display_name: "Python 3".into(),
                language: "python".into(),
            }],
        },
        cx,
    );
    pick(cx, &|v| v.confirm.is_some());
    assert!(book.sent().is_empty(), "nothing starts before the yes");
}

/// An agent's question names the run, and a person's answer goes back with it.
#[gpui::test]
fn an_agents_run_waits_in_the_header(cx: &mut TestAppContext) {
    let book = Book::open(vec![code("a", "1")], "python", cx);
    let run = NotebookRunId::generate();
    book.event(
        NotebookEvent::RunRequested {
            run,
            agent: "ag".into(),
            cells: vec![("a".into(), "1".into())],
        },
        cx,
    );
    let waiting = cx.update(|cx| {
        let tab = &notebooks(cx).tabs[&book.key];
        (tab.questions.len(), tab.run_state(&tab.cells[0]))
    });
    assert_eq!(waiting, (1, kubiq_proto::notebook::RunState::Waiting));
    book.event(NotebookEvent::RunDecided { run }, cx);
    assert!(cx.update(|cx| notebooks(cx).tabs[&book.key].questions.is_empty()));
}

fn a_project() -> ProjectSnapshot {
    ProjectSnapshot {
        record: ProjectRecord {
            id: ProjectId::generate(),
            name: "kubiq".to_string(),
            path: "/tmp/kubiq".to_string(),
            colour: 0,
            custom_colour: None,
            storage: Default::default(),
            temporary: false,
            system: false,
            created_at: Utc::now(),
            last_opened_at: None,
            search_excludes: Vec::new(),
            hidden: Vec::new(),
            index: None,
            mission_term: None,
            tools: Vec::new(),
            managed_repos: Vec::new(),
            lanes: Vec::new(),
            runs_on: None,
            initials: String::new(),
            definitions_use_global: true,
            tools_terminal_env: true,
            tools_shell: None,
            definitions_allowed: Vec::new(),
            harness_agents: Default::default(),
            workspaces: Vec::new(),
        },
        health: ProjectHealth::Ok,
        open_panes: 0,
        ephemeral: false,
        workarea: "/tmp/kubiq-workarea".to_string(),
    }
}
