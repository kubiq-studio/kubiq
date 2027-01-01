//! The body: one list row per cell, virtualised (`cells::list`), with the row that adds a cell at
//! the end.
//!
//! **Laid out once.** The rows are made from the mirror when it changed (`Tab::generation`) or when
//! what is collapsed changed (`View::serial`), and kept until then. A row whose cell changed is
//! measured again in its place, so the page does not move under the reader while outputs arrive
//! above or below.

use std::hash::{Hash, Hasher};

use kubiq_md::Document;

use super::*;
use crate::ui::cells::list::{self, RowKey, Tones};
use crate::ui::mdview::{self, blocks::Metrics};

/// One row of the body.
pub(super) enum Row {
    Cell {
        cell: Rc<Held>,
        /// A markdown cell's parsed text.
        doc: Option<Rc<Document>>,
    },
    /// `+ Code` and `+ Markdown`, after the last cell.
    Add,
}

pub(super) struct Layout {
    of: Stamp,
    pub(super) serial: u64,
    pub(super) rows: Vec<Row>,
    keys: Vec<RowKey>,
    /// Cell ids and heading slugs → row.
    pub(super) anchors: HashMap<String, usize>,
    /// Row, level and text of each heading, in order.
    pub(super) headings: Vec<(usize, u8, String)>,
    /// The documents with a diagram, which a frame publishes before the rows draw.
    diagrams: Vec<Rc<Document>>,
}

/// What a layout was made from.
#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    generation: u64,
    serial: u64,
    editing: Option<String>,
}

/// A parsed markdown cell, by the cell revision it was parsed from.
type Docs = HashMap<String, (u64, Rc<Document>)>;
/// What each output of a cell shows, by the cell revision.
type Shown = HashMap<String, (u64, Rc<Vec<Facts>>)>;

#[derive(Default)]
struct Kept {
    layout: Option<Rc<Layout>>,
    docs: Docs,
    shown: Shown,
}

#[derive(Default)]
struct Bodies(HashMap<(Key, gpui::EntityId), Kept>);

impl gpui::Global for Bodies {}

fn kept<'a>(cx: &'a mut Context<AppState>, key: &Key) -> &'a mut Kept {
    let window = cx.entity_id();
    cx.default_global::<Bodies>()
        .0
        .entry((key.clone(), window))
        .or_default()
}

/// The rows drawn last.
pub(super) fn layout(cx: &mut Context<AppState>, key: &Key) -> Option<Rc<Layout>> {
    kept(cx, key).layout.clone()
}

/// The rows drawn last, for a caller that only reads.
pub(super) fn layout_of(cx: &gpui::App, key: &Key, window: gpui::EntityId) -> Option<Rc<Layout>> {
    cx.try_global::<Bodies>()?
        .0
        .get(&(key.clone(), window))?
        .layout
        .clone()
}

/// What an output's header line says, and its text for the find and the zoom.
pub(super) struct Facts {
    pub(super) label: &'static str,
    pub(super) facts: String,
    /// The text the output shows; `None` for an image, a table or a widget.
    pub(super) text: Option<String>,
    pub(super) tone: Tone,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tone {
    Plain,
    Warning,
    Error,
}

impl Tone {
    /// The colour of the output's text. Its edge has the same one.
    pub(super) fn ink(self) -> gpui::Rgba {
        match self {
            Tone::Plain => theme::text(),
            Tone::Warning => theme::warning(),
            Tone::Error => theme::danger(),
        }
    }
}

/// Reads one output: the same text its view draws (`outputs::output_view`).
pub(super) fn facts(output: &Output) -> Facts {
    let lines = |text: &str| match text.lines().count() {
        1 => "1 line".to_string(),
        n => format!("{n} lines"),
    };
    match output {
        Output::Stream { name, text } => {
            let text = out::terminal_text(text);
            let (label, tone) = if name == "stderr" {
                ("stderr", Tone::Warning)
            } else {
                ("stdout", Tone::Plain)
            };
            Facts {
                label,
                facts: lines(&text),
                text: Some(text),
                tone,
            }
        }
        Output::Error {
            ename,
            evalue,
            traceback,
        } => {
            let text = out::terminal_text(&traceback.join("\n"));
            let text = if text.trim().is_empty() {
                format!("{ename}: {evalue}")
            } else {
                text
            };
            Facts {
                label: "error",
                facts: format!("{ename}: {evalue}"),
                text: Some(text),
                tone: Tone::Error,
            }
        }
        Output::Data {
            bundle,
            execute_result,
            ..
        } => {
            let label = if *execute_result { "result" } else { "display" };
            let plain = bundle
                .iter()
                .find(|(mime, _)| mime == "text/plain")
                .map(|(_, text)| text.as_str());
            let (facts, text) = match out::richest(bundle) {
                Some(("text/plain", text)) => {
                    let text = out::terminal_text(text);
                    (lines(&text), Some(text))
                }
                Some((mime, _)) => {
                    let first = plain.and_then(|t| t.lines().next()).unwrap_or_default();
                    let facts = if first.is_empty() {
                        mime.to_string()
                    } else {
                        format!("{mime} \u{b7} {first}")
                    };
                    (facts, None)
                }
                None => {
                    let mimes: Vec<&str> = bundle.iter().map(|(m, _)| m.as_str()).collect();
                    (mimes.join(", "), None)
                }
            };
            // A rich form has its own size line, or none: the line count is of its plain text.
            let has = |mime: &str| bundle.iter().find(|(m, _)| m == mime);
            let facts = if has(super::outputs::WIDGET).is_some() {
                "control".to_string()
            } else if has(kubiq_notebook::chart::MIME).is_some() {
                "chart".to_string()
            } else if has(super::outputs::RESOURCE).is_some()
                || has("text/html").is_some_and(|(_, html)| html.contains("<table"))
            {
                "table".to_string()
            } else {
                facts
            };
            Facts {
                label,
                facts,
                text,
                tone: Tone::Plain,
            }
        }
    }
}

/// [`facts`] of every output of a cell, kept while the cell does not change.
pub(super) fn facts_of(key: &Key, cell: &Held, cx: &mut Context<AppState>) -> Rc<Vec<Facts>> {
    let shown = &mut kept(cx, key).shown;
    if let Some((rev, facts)) = shown.get(&cell.id)
        && *rev == cell.rev
    {
        return facts.clone();
    }
    let made = Rc::new(cell.outputs.iter().map(facts).collect::<Vec<_>>());
    shown.insert(cell.id.clone(), (cell.rev, made.clone()));
    made
}

/// Make the rows of the mirror.
fn build(of: Stamp, tab: &Tab, view: &View, docs: &mut Docs) -> Layout {
    let mut rows = Vec::with_capacity(tab.cells.len() + 1);
    let mut keys = Vec::with_capacity(tab.cells.len() + 1);
    let mut anchors = HashMap::new();
    let mut slugs: Vec<(String, usize)> = Vec::new();
    let mut headings = Vec::new();
    let mut diagrams = Vec::new();
    let ids: std::collections::HashSet<&str> = tab.cells.iter().map(|c| c.id.as_str()).collect();
    docs.retain(|id, _| ids.contains(id.as_str()));
    for (row, cell) in tab.cells.iter().enumerate() {
        anchors.insert(cell.id.clone(), row);
        let doc = (cell.kind == CellKind::Markdown).then(|| {
            let held = docs.get(&cell.id).filter(|(rev, _)| *rev == cell.rev);
            match held {
                Some((_, doc)) => doc.clone(),
                None => {
                    let doc = Rc::new(kubiq_md::parse(&cell.source));
                    docs.insert(cell.id.clone(), (cell.rev, doc.clone()));
                    doc
                }
            }
        });
        if let Some(doc) = &doc {
            if !mdview::fences::fences(doc).is_empty() {
                diagrams.push(doc.clone());
            }
            headings.extend(
                doc.outline()
                    .into_iter()
                    .map(|(_, level, text)| (row, level, text)),
            );
            for block in &doc.blocks {
                if let kubiq_md::BlockKind::Heading { slug, .. } = &block.kind {
                    slugs.push((slug.clone(), row));
                }
            }
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        cell.rev.hash(&mut h);
        view.shut.contains(&cell.id).hash(&mut h);
        view.outputs_shut.contains(&cell.id).hash(&mut h);
        (of.editing.as_ref() == Some(&cell.id)).hash(&mut h);
        for i in 0..cell.outputs.len() {
            view.result_open(&cell.id, i).hash(&mut h);
        }
        keys.push(RowKey {
            id: section_of(&cell.id),
            content: h.finish(),
        });
        rows.push(Row::Cell {
            cell: cell.clone(),
            doc,
        });
    }
    rows.push(Row::Add);
    keys.push(RowKey { id: 0, content: 0 });
    for (slug, row) in slugs {
        anchors.entry(slug).or_insert(row);
    }
    Layout {
        of,
        serial: list::serial(),
        rows,
        keys,
        anchors,
        headings,
        diagrams,
    }
}

/// What a row needs to draw itself after the frame's own draw has ended.
struct RowCtx {
    key: Key,
    layout: Rc<Layout>,
    metrics: Metrics,
}

pub(super) fn body(
    key: &Key,
    file_key: &str,
    app: &AppState,
    metrics: &Metrics,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let state = list::list_state(page(cx, key));
    let of = with_both(cx, key, |tab, view| Stamp {
        generation: tab.generation,
        serial: view.serial,
        editing: view.edit.as_ref().map(|e| e.cell.clone()),
    });
    let Some(of) = of else {
        return div().into_any_element();
    };
    let old = layout(cx, key);
    let layout = match old {
        Some(layout) if layout.of == of => layout,
        old => {
            let mut docs = std::mem::take(&mut kept(cx, key).docs);
            let made = with_both(cx, key, |tab, view| build(of, tab, view, &mut docs));
            let Some(made) = made else {
                return div().into_any_element();
            };
            let made = Rc::new(made);
            list::splice_keyed(&state, old.as_ref().map(|o| o.keys.as_slice()), &made.keys);
            let kept = kept(cx, key);
            kept.docs = docs;
            kept.shown
                .retain(|id, _| made.anchors.contains_key(id.as_str()));
            kept.layout = Some(made.clone());
            made
        }
    };
    for doc in &layout.diagrams {
        mdview::fences::publish(app, doc, Some(metrics.column));
    }
    // A link's or the running indicator's jump, answered from the rows.
    if let Some(target) = page(cx, key).jump.take() {
        match layout.anchors.get(&target) {
            Some(row) => {
                state.scroll_to_reveal_item(*row);
                if let Some(Row::Cell { cell, .. }) = layout.rows.get(*row) {
                    let id = cell.id.clone();
                    view(cx, key).select(&id);
                }
            }
            None => {
                with_tab(cx, key, |t| {
                    t.notice = Some((format!("Go to: no heading named `{target}`"), true))
                });
            }
        }
    }
    find::refresh(key, &layout, cx);
    let tones = {
        let states: Vec<Option<RunState>> =
            with_tab(cx, key, |tab| minimap::states(&layout, tab)).unwrap_or_default();
        Tones {
            stamp: layout.of.generation,
            tones: move || minimap::tones(&states),
        }
    };
    let serial = layout.serial;
    let rows = RowCtx {
        key: key.clone(),
        layout,
        metrics: metrics.clone(),
    };
    list::body(
        key,
        file_key,
        serial,
        tones,
        move |this, ix, window, cx| row(this, &rows, ix, window, cx),
        cx,
    )
}

/// The one row the list asked for.
fn row(
    app: &AppState,
    r: &RowCtx,
    ix: usize,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    Some(match r.layout.rows.get(ix)? {
        Row::Cell { cell, doc } => {
            cell::cell_row(app, &r.key, ix, cell, doc.clone(), &r.metrics, window, cx)
        }
        Row::Add => add_row(&r.key, cx),
    })
}

/// `+ Code` and `+ Markdown`, which add a cell at the end and open its editor.
fn add_row(key: &Key, cx: &mut Context<AppState>) -> AnyElement {
    let add = |label: &'static str, kind: CellKind, cx: &mut Context<AppState>| {
        let (entity, k) = (cx.entity(), key.clone());
        kit::ghost_button(
            eid2("nb-add", &key.1, label),
            Some(IconName::Plus),
            label,
            move |_, window, cx| {
                let k = k.clone();
                handler(&entity, move |this, _w, cx| {
                    let end = notebooks(cx).tabs.get(&k).map_or(0, |t| t.cells.len());
                    this.notebook_insert(&k, end, kind, true, cx)
                })(window, cx)
            },
        )
    };
    let code = add("Code", CellKind::Code, cx);
    let markdown = add("Markdown", CellKind::Markdown, cx);
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(code)
        .child(markdown)
        .into_any_element()
}

/// Scrolls the body so `cell`'s row is on screen.
pub(super) fn reveal(key: &Key, cell: &str, cx: &mut Context<AppState>) {
    let row = layout(cx, key).and_then(|l| l.anchors.get(cell).copied());
    if let (Some(list), Some(row)) = (page(cx, key).list.clone(), row) {
        list.scroll_to_reveal_item(row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_output_says_what_it_is_and_how_long() {
        let f = facts(&Output::Stream {
            name: "stderr".into(),
            text: "a\nb\n".into(),
        });
        assert_eq!((f.label, f.facts.as_str()), ("stderr", "2 lines"));
        assert_eq!(f.tone.ink(), theme::warning(), "the text is not an error's");
        let f = facts(&Output::Data {
            execute_result: true,
            execution_count: Some(1),
            bundle: vec![
                ("text/plain".into(), "<Figure>".into()),
                ("image/png".into(), "AAAA".into()),
            ],
        });
        assert_eq!(f.label, "result");
        assert_eq!(f.facts, "image/png \u{b7} <Figure>");
        assert!(f.text.is_none());
    }

    #[test]
    fn a_rich_output_is_named_by_its_form() {
        let of = |mime: &str, text: &str| {
            facts(&Output::Data {
                execute_result: true,
                execution_count: None,
                bundle: vec![
                    (mime.into(), text.into()),
                    ("text/plain".into(), "x".into()),
                ],
            })
            .facts
        };
        assert_eq!(of("text/html", "<table></table>"), "table");
        assert_eq!(of("text/html", "<p>x</p>"), "1 line");
        assert_eq!(of(kubiq_notebook::chart::MIME, "{}"), "chart");
        assert_eq!(of(super::super::outputs::WIDGET, "{}"), "control");
    }
}
