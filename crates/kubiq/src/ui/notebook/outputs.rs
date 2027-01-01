//! One output of a notebook cell, drawn: text, an image, markdown, a table, a chart or a live
//! widget, else a placeholder that names its types.
//!
//! **Markup of a notebook never runs.** HTML is read for its table, for the data of a Plotly chart
//! or for its text, and the rest of it is not used.
//!
//! What an output needs between two frames is in one [`Store`], a `Global`: the table it was read
//! into with its order and filter, the figure, the fields and the sliders of its widgets. The list
//! of cells drops a row that scrolls away, and this outlives it.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, Global, InteractiveElement as _,
    IntoElement as _, KeyBinding, MouseButton, NoAction, ParentElement as _, Styled as _, div,
};
use kubiq_notebook::chart::{self, Figure};
use kubiq_notebook::table::Table;
use kubiq_notebook::{html, output as out};
use kubiq_proto::notebook::Output;

use super::body::{Facts, facts};
use super::chart as card;
use super::table::TableOutput;
use super::widgets::{self, Field, Track};
use crate::app::AppState;
use crate::state::notebook::{Key, notebooks};
use crate::theme;
use crate::ui::cells::output;

pub(super) const WIDGET: &str = "application/vnd.jupyter.widget-view+json";
pub(super) const RESOURCE: &str = "application/vnd.dataresource+json";

/// The key context of the parts of an output that take keys: a field, a slider, a grid.
const CONTEXT: &str = "CellsControl";

/// The list of cells has letters and arrows as commands while no editor has the keyboard. In an
/// output they belong to the field or the slider, so here they are not commands.
pub fn key_bindings() -> Vec<KeyBinding> {
    const KEYS: &[&str] = &[
        "a",
        "b",
        "c",
        "d",
        "f",
        "i",
        "j",
        "k",
        "m",
        "o",
        "r",
        "v",
        "x",
        "y",
        "z",
        "0",
        "enter",
        "up",
        "down",
        "left",
        "right",
        "shift-down",
        "shift-d",
        "shift-v",
        "shift-z",
    ];
    let bind = |key: &&'static str| KeyBinding::new(key, NoAction, Some(CONTEXT));
    KEYS.iter().map(bind).collect()
}

/// The box around a control. A press in it does not reach the cell, which would take the keyboard.
pub(super) fn control_frame() -> Div {
    div()
        .key_context(CONTEXT)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// The place of an output or of a widget in it.
type Place = (Key, String);

#[derive(Default)]
struct Store {
    read: HashMap<Place, Read>,
    /// The facts of the outputs of `Output` widgets, and the number they are from.
    facts: HashMap<Place, (u64, Rc<Vec<Facts>>)>,
    fields: HashMap<Place, Entity<Field>>,
    tracks: HashMap<Place, Entity<Track>>,
    /// The dropdowns that are open.
    open: HashSet<Place>,
}

impl Global for Store {}

/// What an output was read into.
struct Read {
    /// The number of the content it was read at last. A frame compares only this.
    rev: u64,
    /// The hash of what it was read from. A cell gets a new number also when only its source
    /// changed, and then the table keeps its order and filter.
    hash: u64,
    what: What,
}

#[derive(Clone)]
enum What {
    Table(Entity<TableOutput>),
    /// The figure, and the plain text of the output.
    Chart(Arc<Figure>, Option<String>),
    /// The text of HTML that has no other form.
    Text(Arc<str>),
    Other,
}

impl Store {
    /// Drop what belongs to a notebook that is closed or to a cell that is gone. Run before the
    /// store grows.
    fn sweep(cx: &mut App) {
        let store = cx.default_global::<Store>();
        let held = store.read.len() + store.facts.len() + store.fields.len() + store.tracks.len();
        if held < 64 || !held.is_power_of_two() {
            return;
        }
        let live: HashMap<Key, HashSet<String>> = notebooks(cx)
            .tabs
            .iter()
            .map(|(key, tab)| {
                let cells = tab.cells.iter().map(|cell| cell.id.clone());
                (key.clone(), cells.collect())
            })
            .collect();
        let stays = |(key, place): &Place| {
            let cells = live.get(key);
            cells.is_some_and(|cells| {
                // A place is the cell, a `#`, and the way in it.
                place
                    .split('#')
                    .next()
                    .is_some_and(|cell| cells.contains(cell))
            })
        };
        let store = cx.default_global::<Store>();
        store.read.retain(|place, _| stays(place));
        store.facts.retain(|place, _| stays(place));
        store.fields.retain(|place, _| stays(place));
        store.tracks.retain(|place, _| stays(place));
        store.open.retain(stays);
    }
}

pub(super) fn field(
    cx: &mut Context<AppState>,
    key: &Key,
    place: &str,
    make: impl FnOnce() -> Field,
) -> Entity<Field> {
    let at = (key.clone(), place.to_string());
    if let Some(field) = cx.default_global::<Store>().fields.get(&at) {
        return field.clone();
    }
    Store::sweep(cx);
    let field = cx.new(|_| make());
    let store = cx.default_global::<Store>();
    store.fields.insert(at, field.clone());
    field
}

pub(super) fn track(
    cx: &mut Context<AppState>,
    key: &Key,
    place: &str,
    make: impl FnOnce() -> Track,
) -> Entity<Track> {
    let at = (key.clone(), place.to_string());
    if let Some(track) = cx.default_global::<Store>().tracks.get(&at) {
        return track.clone();
    }
    Store::sweep(cx);
    let track = cx.new(|_| make());
    let store = cx.default_global::<Store>();
    store.tracks.insert(at, track.clone());
    track
}

pub(super) fn is_open(cx: &mut App, key: &Key, place: &str) -> bool {
    let store = cx.default_global::<Store>();
    store.open.contains(&(key.clone(), place.to_string()))
}

pub(super) fn set_open(cx: &mut App, key: &Key, place: &str, on: bool) {
    let at = (key.clone(), place.to_string());
    let open = &mut cx.default_global::<Store>().open;
    match on {
        true => open.insert(at),
        false => open.remove(&at),
    };
}

/// What was read from the outputs of an `Output` widget, kept by [`Model::outputs_rev`]. A cell
/// has its own (`body::facts_of`).
///
/// [`Model::outputs_rev`]: crate::state::notebook_widgets::Model::outputs_rev
pub(super) fn facts_of(
    key: &Key,
    place: &str,
    rev: u64,
    outputs: &[Output],
    cx: &mut App,
) -> Rc<Vec<Facts>> {
    let at = (key.clone(), place.to_string());
    if let Some((held, facts)) = cx.default_global::<Store>().facts.get(&at)
        && *held == rev
    {
        return facts.clone();
    }
    Store::sweep(cx);
    let made = Rc::new(outputs.iter().map(facts).collect::<Vec<_>>());
    let store = cx.default_global::<Store>();
    store.facts.insert(at, (rev, made.clone()));
    made
}

/// A hash of the parts of a bundle that are read into something. They can be large, so it takes
/// eight bytes at a time.
fn fingerprint(bundle: &[(String, String)]) -> u64 {
    const MIX: u64 = 0x517c_c1b7_2722_0a95;
    let mut hash = 0u64;
    let mut eat = |word: u64| hash = (hash.rotate_left(5) ^ word).wrapping_mul(MIX);
    for (mime, text) in bundle.iter().filter(|(mime, _)| is_read(mime)) {
        for part in [mime, text] {
            let (words, rest) = part.as_bytes().as_chunks::<8>();
            for word in words {
                eat(u64::from_le_bytes(*word));
            }
            let mut last = [0u8; 8];
            last[..rest.len()].copy_from_slice(rest);
            eat(u64::from_le_bytes(last));
            eat(part.len() as u64);
        }
    }
    hash
}

fn is_read(mime: &str) -> bool {
    matches!(mime, "text/html" | RESOURCE | chart::MIME)
}

fn find<'a>(bundle: &'a [(String, String)], mime: &str) -> Option<&'a str> {
    let found = bundle.iter().find(|(m, _)| m == mime);
    found.map(|(_, text)| text.as_str())
}

/// What the HTML, the data resource or the figure of an output is, read once for each content.
fn read(
    key: &Key,
    cell: &str,
    i: usize,
    title: &str,
    bundle: &[(String, String)],
    rev: u64,
    cx: &mut Context<AppState>,
) -> What {
    if !bundle.iter().any(|(mime, _)| is_read(mime)) {
        return What::Other;
    }
    let at = (key.clone(), format!("{cell}#{i}"));
    let held = cx.default_global::<Store>().read.get_mut(&at);
    if let Some(read) = &held
        && read.rev == rev
    {
        return read.what.clone();
    }
    let hash = fingerprint(bundle);
    let before = match held {
        Some(read) if read.hash == hash => {
            read.rev = rev;
            return read.what.clone();
        }
        Some(read) => Some(read.what.clone()),
        None => None,
    };
    let what = if let Some(figure) = Figure::of(bundle) {
        let figure = Arc::new(figure);
        // An open tab of this chart gets the new figure. The window is being drawn now, so this
        // waits for the end of the frame.
        let (view, key, cell, next) = (cx.entity(), key.clone(), cell.to_string(), figure.clone());
        cx.defer(move |cx| view.update(cx, |app, cx| card::follow(app, &key, &cell, i, &next, cx)));
        What::Chart(figure, find(bundle, "text/plain").map(out::terminal_text))
    } else if let Some(table) = Table::of(bundle) {
        What::Table(match before {
            Some(What::Table(held)) => {
                held.update(cx, |held, cx| held.set_table(table, cx));
                held
            }
            _ => {
                let id = format!("nb-table-{cell}-{i}");
                let title = title.to_string();
                cx.new(|_| TableOutput::new(id, title, table))
            }
        })
    } else if out::richest(bundle).is_none()
        && let Some(source) = find(bundle, "text/html")
    {
        What::Text(html::text(source).into())
    } else {
        What::Other
    };
    Store::sweep(cx);
    let read = Read {
        rev,
        hash,
        what: what.clone(),
    };
    cx.default_global::<Store>().read.insert(at, read);
    what
}

/// The picture of an output, when it has one.
fn picture(
    id: &str,
    title: &str,
    bundle: &[(String, String)],
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let (mime, data) = out::richest(bundle).filter(|(mime, _)| mime.starts_with("image/"))?;
    let image = output::image(cx, mime, data)?;
    Some(output::image_block(
        id.to_string(),
        title.to_string(),
        image,
        480.,
    ))
}

/// Draw output `i` of `cell`. `facts` is what was read from it once ([`super::body::facts`]), and
/// `rev` is the number of the content that it is from: a frame reads no output again.
pub(super) fn output_view(
    key: &Key,
    cell: &str,
    i: usize,
    o: &Output,
    facts: &Facts,
    rev: u64,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let id = format!("nb-out-{cell}-{i}");
    let title = format!("Cell {cell} \u{b7} output {}", i + 1);
    match o {
        Output::Stream { .. } | Output::Error { .. } => output::text_block(
            id,
            title,
            format!("{} \u{b7} {}", facts.label, facts.facts),
            facts.text.clone().unwrap_or_default(),
            facts.tone.ink(),
        ),
        Output::Data { bundle, .. } => data_view(key, cell, i, id, title, bundle, facts, rev, cx),
    }
}

#[allow(clippy::too_many_arguments)]
fn data_view(
    key: &Key,
    cell: &str,
    i: usize,
    id: String,
    title: String,
    bundle: &[(String, String)],
    facts: &Facts,
    rev: u64,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let plain = find(bundle, "text/plain");
    if let Some(model) = find(bundle, WIDGET).and_then(widgets::model_of) {
        return widgets::output(key, &format!("{cell}#{i}"), &model, plain, cx);
    }
    match read(key, cell, i, &title, bundle, rev, cx) {
        What::Chart(figure, plain) => {
            let picture = picture(&id, &title, bundle, cx);
            return card::card(key, cell, i, figure, plain, picture, cx);
        }
        // A picture of a table is the table as its author styled it.
        What::Table(table) => {
            return picture(&id, &title, bundle, cx)
                .unwrap_or_else(|| control_frame().w_full().child(table).into_any_element());
        }
        What::Text(text) if !text.trim().is_empty() => {
            return output::text_block(
                id,
                title,
                "text/html".into(),
                text.to_string(),
                theme::text(),
            );
        }
        What::Text(_) | What::Other => {}
    }
    match out::richest(bundle) {
        Some((mime, _)) if mime.starts_with("image/") => picture(&id, &title, bundle, cx)
            .unwrap_or_else(|| output::placeholder(id, &[mime], None)),
        Some(("text/markdown", md)) => output::markdown_block(id, md.to_string()),
        Some((mime, text)) => {
            let text = facts.text.clone().unwrap_or_else(|| text.to_string());
            output::text_block(id, title, mime.to_string(), text, theme::text())
        }
        None => {
            let mimes: Vec<&str> = bundle.iter().map(|(m, _)| m.as_str()).collect();
            output::placeholder(id, &mimes, plain)
        }
    }
}
