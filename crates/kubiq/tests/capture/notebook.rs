//! The notebook viewer and a small runbook, in both themes: the two are one family, so they are
//! looked at side by side.

use base64::Engine as _;
use kubiq::state::notebook::{Menu, View, notebooks};
use kubiq_proto::bus::FromClient;
use kubiq_proto::files::{FileContents, FileVersion};
use kubiq_proto::ids::NotebookRunId;
use kubiq_proto::notebook::{
    Candidate, CellKind, CellView, Group, InterruptMode, KernelSpec, KernelState, NotebookEvent,
    Origin, Output, RunPolicy, ServerKernel,
};

use super::*;

const NB: &str = "sales.ipynb";
const RB: &str = "restart.runbook.md";

const RUNBOOK: &str = "---\nkubiq: runbook\ntitle: Restart the queue\n---\n\n# Restart the queue\n\nDrain the workers, then start them again. Each step checks the one before.\n\n| Step | Who |\n|---|---|\n| Drain | on call |\n| Start | on call |\n\n```bash {#drain}\nfor w in $(seq 1 3); do\n  echo \"worker $w drained\"\ndone\n```\n\n```output {cell=drain run=1 attempt=1 exit=0 lines=3}\nworker 1 drained\nworker 2 drained\nworker 3 drained\n```\n\n## Start\n\nThe workers come back **one by one**.\n\n```bash {#start needs=drain}\necho starting\nexit 1\n```\n\n```output {cell=start run=2 attempt=2 exit=1 lines=2}\nstarting\nworker 2: the port is in use\n```\n";

fn cell(id: &str, kind: CellKind, source: &str, outputs: Vec<Output>) -> CellView {
    CellView {
        id: id.into(),
        kind,
        source: source.into(),
        execution_count: None,
        outputs,
        stale: false,
    }
}

fn stream(name: &str, text: &str) -> Output {
    Output::Stream {
        name: name.into(),
        text: text.into(),
    }
}

/// A small chart, drawn here so the sample needs no file.
fn plot() -> String {
    let (w, h) = (420u32, 200u32);
    let img = image::RgbaImage::from_fn(w, h, |x, y| {
        let bar = x / 42;
        let top = [150, 120, 130, 90, 100, 60, 75, 50, 40, 20][bar as usize];
        if x % 42 > 6 && y > top && y < 190 {
            image::Rgba([76, 120, 200, 255])
        } else {
            image::Rgba([250, 250, 250, 255])
        }
    });
    let mut png = std::io::Cursor::new(Vec::new());
    img.write_to(&mut png, image::ImageFormat::Png).unwrap();
    base64::engine::general_purpose::STANDARD.encode(png.into_inner())
}

fn cells() -> Vec<CellView> {
    let mut load = cell(
        "load",
        CellKind::Code,
        "import csv\n\n\ndef load(path):\n    \"\"\"Read the sales of a year.\"\"\"\n    with open(path) as f:\n        return list(csv.DictReader(f))\n\n\nrows = load(\"sales.csv\")\nprint(len(rows), \"rows\")",
        vec![stream("stdout", "1204 rows\nfirst: 2026-01-02\n")],
    );
    load.execution_count = Some(1);
    let mut total = cell(
        "total",
        CellKind::Code,
        "sum(float(r[\"amount\"]) for r in rows)",
        vec![Output::Data {
            execute_result: true,
            execution_count: Some(2),
            bundle: vec![("text/plain".into(), "482193.5".into())],
        }],
    );
    total.execution_count = Some(2);
    let mut plot_cell = cell(
        "plot",
        CellKind::Code,
        "plt.bar(months, totals)\nplt.show()",
        vec![Output::Data {
            execute_result: false,
            execution_count: None,
            bundle: vec![
                ("image/png".into(), plot()),
                (
                    "text/plain".into(),
                    "<Figure size 420x200 with 1 Axes>".into(),
                ),
            ],
        }],
    );
    plot_cell.execution_count = Some(3);
    plot_cell.stale = true;
    let mut fail = cell(
        "fail",
        CellKind::Code,
        "rows[0][\"region\"]",
        vec![
            stream("stderr", "warning: the column is optional\n"),
            Output::Error {
                ename: "KeyError".into(),
                evalue: "'region'".into(),
                traceback: vec![
                    "Traceback (most recent call last):".into(),
                    "  Cell In[4], line 1".into(),
                    "    rows[0][\"region\"]".into(),
                    "KeyError: 'region'".into(),
                ],
            },
        ],
    );
    fail.execution_count = Some(4);
    vec![
        cell(
            "intro",
            CellKind::Markdown,
            "# Sales of 2026\n\nThe yearly numbers, by **month**. Read the file, then draw the bars.\n\n| Column | Meaning |\n|---|---|\n| `amount` | the sale, in euro |\n| `region` | where it was made |",
            Vec::new(),
        ),
        load,
        total,
        cell(
            "h2",
            CellKind::Markdown,
            "## By month\n\nA bar for each month.",
            Vec::new(),
        ),
        plot_cell,
        fail,
        cell(
            "shut",
            CellKind::Code,
            "def helper():\n    return 1",
            vec![stream("stdout", "x\n")],
        ),
        cell("raw", CellKind::Raw, "raw text, kept as it is", Vec::new()),
        cell(
            "h3",
            CellKind::Markdown,
            "## Next steps\n\n- compare with last year\n- send the report",
            Vec::new(),
        ),
        cell("last", CellKind::Code, "", Vec::new()),
    ]
}

fn open_file(fx: &mut Fx, rel: &str, text: &str) {
    let state = fx.state.clone();
    let path = rel.to_string();
    state.update(&mut fx.cx, |s, cx| s.select_file(path, cx));
    fx.cx.run_until_parked();
    let len = text.len() as u64;
    let project_id = fx.project;
    fx.send(Message::ProjectFileContents {
        project_id,
        rel_path: rel.to_string(),
        contents: FileContents {
            bytes: text.as_bytes().to_vec(),
            len,
            truncated: false,
            is_binary: false,
            version: Some(FileVersion {
                len,
                modified: None,
            }),
        },
    });
}

fn event(fx: &mut Fx, event: NotebookEvent) {
    let project_id = fx.project;
    fx.send(Message::NotebookEvent {
        project_id,
        path: NB.to_string(),
        event: Box::new(event),
    });
}

fn view(fx: &mut Fx, f: impl FnOnce(&mut View)) {
    let key = ((fx.project, NB.to_string()), fx.state.entity_id());
    fx.cx.update(|cx| {
        let v = notebooks(cx).views.get_mut(&key).expect("the viewer drew");
        f(v);
        v.serial += 1;
        cx.refresh_windows();
    });
    fx.cx.run_until_parked();
}

fn keys(fx: &mut Fx, keys: &'static str) {
    let window = fx.window;
    for key in keys.split(' ') {
        let key = gpui::Keystroke::parse(key).unwrap();
        fx.cx
            .update_window(window, |_, w, cx| {
                w.dispatch_keystroke(key, cx);
            })
            .unwrap();
        fx.cx.run_until_parked();
    }
}

fn candidate(id: &str, label: &str, group: Group, ipykernel: Option<bool>) -> Candidate {
    Candidate {
        id: id.into(),
        label: label.into(),
        group,
        spec: KernelSpec {
            display_name: label.into(),
            language: "python".into(),
            argv: Vec::new(),
            env: Vec::new(),
            resource_dir: String::new(),
            interrupt_mode: InterruptMode::Signal,
        },
        python: Some(format!("/p/{id}")),
        ipykernel,
    }
}

#[test]
#[ignore]
fn notebook_capture() {
    for (theme, tag) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
        let mut fx = open_sized(1440., 900.);
        seed(&mut fx);
        fx.cx.update(kubiq::app::install_key_bindings);
        fx.theme(theme);
        let p = fx.project;
        fx.send(Message::ProjectTreeListing {
            project_id: p,
            rel_path: String::new(),
            listings: vec![listing(
                "",
                vec![
                    entry("", RB, EntryKind::File),
                    entry("", NB, EntryKind::File),
                ],
            )],
        });
        fx.mode(RailMode::IDE);
        let agent = fx
            .state
            .clone()
            .update(&mut fx.cx, |s, cx| {
                s.open_project(cx)
                    .and_then(|o| o.work.agents.first().map(|a| a.id))
            })
            .expect("the seed has an agent");

        open_file(&mut fx, RB, RUNBOOK);
        fx.shot("nb-warmup");
        fx.send(Message::RunbookEvent {
            project_id: p,
            rel: RB.to_string(),
            event: Box::new(kubiq_proto::runbook::RunbookEvent::State {
                snapshot: runbook_snapshot(RUNBOOK),
                bound: Some(agent),
            }),
        });
        fx.shot(&format!("nb-{tag}-0-runbook"));

        open_file(&mut fx, NB, "{}");
        fx.shot("nb-warmup");
        event(
            &mut fx,
            NotebookEvent::Snapshot {
                rev: 1,
                cells: cells(),
                dirty: true,
                can_undo: true,
                can_redo: false,
                kernel: KernelState::Idle,
                kernel_label: Some("Python 3.13 (.venv)".into()),
                language: Some("python".into()),
                policy: RunPolicy::Ask,
                bound: Some(agent),
                auto_notify: false,
                pending_notify: 2,
            },
        );
        view(&mut fx, |v| {
            v.shut.insert("shut".into());
            v.select("load");
        });
        fx.shot(&format!("nb-{tag}-1-top"));
        scroll(&mut fx, -560.);
        fx.shot(&format!("nb-{tag}-2-later"));
        scroll(&mut fx, -2000.);
        fx.shot(&format!("nb-{tag}-3-end"));
        scroll(&mut fx, 4000.);

        // The editor open on the code cell, then on the markdown one.
        let focus = {
            let key = ((fx.project, NB.to_string()), fx.state.entity_id());
            fx.cx
                .update(|cx| notebooks(cx).views[&key].focus.clone().unwrap())
        };
        let window = fx.window;
        fx.cx
            .update_window(window, |_, w, cx| {
                w.activate_window();
                w.focus(&focus, cx)
            })
            .unwrap();
        keys(&mut fx, "enter");
        fx.shot(&format!("nb-{tag}-4-edit"));
        keys(&mut fx, "escape up enter");
        fx.shot(&format!("nb-{tag}-5-edit-markdown"));
        keys(&mut fx, "escape down shift-down");
        fx.shot(&format!("nb-{tag}-6-results"));
        keys(&mut fx, "escape");

        view(&mut fx, |v| {
            v.menu = Some((Menu::Cell("total".into()), (760., 260.)))
        });
        fx.shot(&format!("nb-{tag}-7-menu"));
        view(&mut fx, |v| v.menu = None);

        let run = NotebookRunId::generate();
        event(
            &mut fx,
            NotebookEvent::Running {
                run,
                cell: "load".into(),
                origin: Origin::Human,
            },
        );
        event(
            &mut fx,
            NotebookEvent::Running {
                run: NotebookRunId::generate(),
                cell: "total".into(),
                origin: Origin::Agent(agent.to_string()),
            },
        );
        event(
            &mut fx,
            NotebookEvent::RunRequested {
                run: NotebookRunId::generate(),
                agent: agent.to_string(),
                cells: vec![
                    ("plot".into(), "plt.bar(months, totals)\nplt.show()".into()),
                    ("fail".into(), "rows[0][\"region\"]".into()),
                ],
            },
        );
        event(
            &mut fx,
            NotebookEvent::InputRequest {
                run,
                cell: "load".into(),
                prompt: "Year: ".into(),
                password: false,
            },
        );
        event(&mut fx, NotebookEvent::Conflict);
        event(
            &mut fx,
            NotebookEvent::Failed {
                error: "Start the kernel: no interpreter at /p/.venv/bin/python".into(),
            },
        );
        fx.shot(&format!("nb-{tag}-8-bands"));
        scroll(&mut fx, -420.);
        fx.shot(&format!("nb-{tag}-8b-input"));
        scroll(&mut fx, 2000.);

        event(
            &mut fx,
            NotebookEvent::Kernels {
                candidates: vec![
                    candidate(
                        "venv",
                        "Python 3.13 (.venv)",
                        Group::Environment,
                        Some(true),
                    ),
                    candidate("other", "Python 3.11 (tools)", Group::Environment, None),
                    candidate("sys", "Python 3.12", Group::Machine, Some(false)),
                ],
            },
        );
        event(
            &mut fx,
            NotebookEvent::ServerKernels {
                url: "http://gpu-box:8888".into(),
                kernels: vec![ServerKernel {
                    name: "python3".into(),
                    display_name: "Python 3 (CUDA)".into(),
                    language: "python".into(),
                }],
            },
        );
        view(&mut fx, |v| v.picker = Some((380., 140.)));
        fx.shot(&format!("nb-{tag}-9-picker"));
        view(&mut fx, |v| v.picker = None);

        keys(
            &mut fx,
            if cfg!(target_os = "macos") {
                "cmd-f"
            } else {
                "ctrl-f"
            },
        );
        keys(&mut fx, "r o w s");
        fx.shot(&format!("nb-{tag}-10-find"));
        keys(&mut fx, "escape");
        keys(
            &mut fx,
            if cfg!(target_os = "macos") {
                "cmd-shift-n"
            } else {
                "ctrl-shift-n"
            },
        );
        fx.shot(&format!("nb-{tag}-11-navigator"));
        while let Ok(event) = fx.host.recv_timeout(std::time::Duration::from_millis(1)) {
            let FromClient::Said { .. } = event else {
                continue;
            };
        }
    }
}
