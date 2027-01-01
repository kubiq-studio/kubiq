//! What a data notebook prints: a data frame, a Plotly chart, and live controls.

use kubiq_notebook::{CellKind, CellView, Output};
use kubiq_proto::messages::Message;
use kubiq_proto::notebook::{KernelState, NotebookEvent, RunPolicy, WidgetChange};
use serde_json::Value;

use super::scrollbar_shots::contents;
use super::*;

const FRAME: &str = include_str!("../../../kubiq-notebook/fixtures/truncated.html");
const MULTI: &str = include_str!("../../../kubiq-notebook/fixtures/multi.html");
const FIGURE: &str = include_str!("../../../kubiq-notebook/fixtures/figure.json");
const WIDGETS: &str = include_str!("../assets/notebook_widgets.json");
const PATH: &str = "data.ipynb";

fn cell(id: &str, source: &str, outputs: Vec<Vec<(&str, String)>>) -> CellView {
    let data = |bundle: Vec<(&str, String)>| Output::Data {
        bundle: bundle
            .into_iter()
            .map(|(m, t)| (m.to_string(), t))
            .collect(),
        execute_result: false,
        execution_count: None,
    };
    CellView {
        id: id.into(),
        kind: CellKind::Code,
        source: source.into(),
        execution_count: Some(1),
        outputs: outputs.into_iter().map(data).collect(),
        stale: false,
    }
}

fn say(fx: &mut Fx, event: NotebookEvent) {
    fx.send(Message::NotebookEvent {
        project_id: fx.project,
        path: PATH.into(),
        event: Box::new(event),
    });
}

fn show(fx: &mut Fx, cells: Vec<CellView>) {
    say(
        fx,
        NotebookEvent::Snapshot {
            rev: 1,
            cells,
            dirty: false,
            can_undo: false,
            can_redo: false,
            kernel: KernelState::Idle,
            kernel_label: Some("Python 3".into()),
            language: Some("python".into()),
            policy: RunPolicy::Ask,
            bound: None,
            auto_notify: false,
            pending_notify: 0,
        },
    );
}

/// The live models, which the host sends after each snapshot.
fn models(fx: &mut Fx, all: &Value) {
    for (id, state) in all["models"].as_object().unwrap() {
        say(
            fx,
            NotebookEvent::Widget {
                widget: id.clone(),
                change: WidgetChange::Open {
                    state: state.to_string(),
                },
            },
        );
    }
    say(
        fx,
        NotebookEvent::Widget {
            widget: all["output"].as_str().unwrap().into(),
            change: WidgetChange::Outputs {
                outputs: vec![Output::Stream {
                    name: "stdout".into(),
                    text: "printed in an Output widget\n".into(),
                }],
            },
        },
    );
}

fn view(id: &str) -> Vec<(&'static str, String)> {
    let view = serde_json::json!({ "version_major": 2, "version_minor": 0, "model_id": id });
    vec![
        ("application/vnd.jupyter.widget-view+json", view.to_string()),
        (
            "text/plain",
            " 62%|######    | 62/100 [00:01<00:00, 61.9it/s]".into(),
        ),
    ]
}

#[test]
#[ignore]
fn notebook_outputs_capture() {
    let mut fx = open_sized(1200., 1000.);
    fx.send(Message::ProjectTreeListing {
        project_id: fx.project,
        rel_path: String::new(),
        listings: vec![listing("", vec![entry("", PATH, EntryKind::File)])],
    });
    fx.mode(RailMode::IDE);
    contents(&mut fx, PATH, "{}");
    fx.shot("nb-warmup");

    let all: Value = serde_json::from_str(WIDGETS).unwrap();
    let root = |name: &str| all["roots"][name].as_str().unwrap().to_string();

    let html = |text: &str| vec![("text/html", text.to_string()), ("text/plain", "df".into())];
    let scenes = [
        (
            "nb-tables",
            vec![
                cell("t1", "df", vec![html(FRAME)]),
                cell(
                    "t2",
                    "df.groupby(['shop', 'day']).agg(['min', 'max'])",
                    vec![html(MULTI)],
                ),
            ],
        ),
        (
            "nb-chart",
            vec![
                cell(
                    "p1",
                    "fig.show()",
                    vec![vec![("application/vnd.plotly.v1+json", FIGURE.to_string())]],
                ),
                cell(
                    "w1",
                    "for _ in tqdm(range(100)): ...",
                    vec![view(&root("tqdm")), view(&root("done")), view(&root("bad"))],
                ),
                cell("w0", "slider", vec![view("gone")]),
                cell(
                    "h1",
                    "HTML('<p>…')",
                    vec![vec![(
                        "text/html",
                        "<h3>Report</h3><p>Only <b>text</b> here.</p><script>alert(1)</script>"
                            .into(),
                    )]],
                ),
            ],
        ),
        (
            "nb-controls",
            vec![cell("w2", "controls", vec![view(&root("controls"))])],
        ),
        (
            "nb-lists",
            vec![cell("w3", "lists", vec![view(&root("lists"))])],
        ),
    ];
    let themes = [("dark", ThemeId::DARK), ("light", ThemeId::LIGHT)];
    for (name, cells) in scenes {
        show(&mut fx, cells);
        models(&mut fx, &all);
        for (tag, theme) in themes {
            fx.theme(theme);
            fx.shot(&format!("{name}-{tag}"));
        }
        if name == "nb-tables" {
            // The full-size view of the first table, sorted by its second column.
            fx.click(1169., 336.);
            fx.shot("nb-table-zoom-warmup");
            fx.click(165., 187.);
            fx.shot("nb-table-zoom");
            fx.click(5., 995.);
        }
    }
}
