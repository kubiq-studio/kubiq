//! Prose sections, drawn by the Markdown view's own renderer, and the tab's rows.

use super::*;

/// What a window keeps of a runbook beside the shared page (`cells::page`).
#[derive(Default)]
pub(super) struct MdTab {
    /// The body's rows, for the parse and the editor they were built for.
    pub(super) layout: Option<Rc<Layout>>,
}

/// Keyed by the runbook and the window (its `AppState` entity), as the shared page is.
#[derive(Default)]
pub(super) struct MdTabs(pub(super) HashMap<(Key, gpui::EntityId), MdTab>);

impl gpui::Global for MdTabs {}

pub(super) fn md_tab<'a>(cx: &'a mut Context<AppState>, key: &Key) -> &'a mut MdTab {
    let window = cx.entity_id();
    cx.default_global::<MdTabs>()
        .0
        .entry((key.clone(), window))
        .or_default()
}

/// A prose section parsed by the Markdown engine, its heading slugs recorded as anchors at `row`.
/// Once per parse of the buffer: the body asks for its diagrams each frame.
pub(super) fn prose_doc(
    piece: &str,
    anchors: &mut HashMap<String, usize>,
    row: usize,
) -> Rc<Document> {
    let doc = kubiq_md::parse(piece);
    for block in &doc.blocks {
        if let kubiq_md::BlockKind::Heading { slug, .. } = &block.kind {
            anchors.entry(slug.clone()).or_insert(row);
        }
    }
    Rc::new(doc)
}

/// A prose block (or an example fence) drawn as markdown, with the section toolbar at its right:
/// Edit and `⋯`, shown while the pointer is on the section or its menu is open. Edit swaps the
/// block for an editor of its text.
pub(super) fn prose_row(
    key: &Key,
    i: usize,
    doc: Rc<Document>,
    metrics: &Metrics,
    can_edit: bool,
    buffer: &Entity<EditorState>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let rendered = cells::page::section(key, i as u64, doc, metrics, cx);
    if !can_edit {
        return rendered;
    }
    let section = Section::Prose(i);
    let menu_open = runbooks(cx)
        .tabs
        .get(key)
        .is_some_and(|t| t.menu.as_ref().is_some_and(|(s, _)| *s == section));
    let (k, b) = (key.clone(), buffer.clone());
    let edit = button(
        eid2("rb-prose-edit", &key.1, i),
        kit::KubiqIcon::ActionEdit,
        "Edit this section",
        true,
        cx,
        move |_this, window, cx| open_block_edit(&k, &b, i, window, cx),
    );
    let more = more_button(key, section, eid2("rb-prose-more", &key.1, i), cx);
    cells::frame::prose_row(
        eid2("rb-prose", &key.1, i),
        None,
        menu_open,
        rendered,
        vec![edit, more],
    )
    .into_any_element()
}

/// `+ Markdown` and `+ Code` for a document with no section yet.
pub(super) fn first_section(
    key: &Key,
    buffer: &Entity<EditorState>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let add = |what: &'static str, code: bool, cx: &mut Context<AppState>| {
        let (entity, k, b) = (cx.entity(), key.clone(), buffer.clone());
        kit::ghost_button(
            eid2("rb-add", &key.1, what),
            Some(IconName::Plus),
            what,
            move |_, window, cx| {
                let (k, b) = (k.clone(), b.clone());
                handler(&entity, move |_this, window, cx| {
                    open_new(&k, &b, None, code, window, cx)
                })(window, cx)
            },
        )
        .into_any_element()
    };
    let md = add("Markdown", false, cx);
    let code = add("Code", true, cx);
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(md)
        .child(code)
        .into_any_element()
}
