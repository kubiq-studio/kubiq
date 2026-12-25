//! **The block toolbar and the full-window dialog it opens** for the blocks that are more than
//! text: a code fence, a table, a diagram fence and a standalone image.
//!
//! A row of small buttons sits in the block's top-right corner and shows on hover ([`toolbar`]).
//! Which buttons a block gets is the block renderer's choice (`blocks.rs`): Expand on every one of
//! them, a Source toggle on a table and a diagram, a width mode on a table, Copy image on a
//! picture. The view keeps what the reader set per block — [`BlockUi`], keyed by the block's
//! source offset — and forgets it when the document is edited.
//!
//! Expand on a code fence, a table or a scene hands the view a [`Zoom`] — a copy of what the block
//! draws — and the view paints [`overlay`] over everything until Esc, the × or a press on the scrim
//! closes it. The dialog's body scrolls both ways and its text is selectable like the page's; its
//! header carries a Copy button for the whole content. A drawn Mermaid diagram and an image open
//! the picture zoom instead (`ui/viewer/zoom_modal.rs`), which pans, zooms and copies the picture.
//!
//! The dialog is the view's own rather than a layer in `app/shell.rs`'s Escape ladder: the view
//! holds the keyboard focus while it is up (`MdView::open_zoom`), and handles its own Esc.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Div, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::{Icon, IconName};
use kubiq_md::{Block, BlockKind, Cell, ColumnAlign, Document};

use super::fences::{self, Format};
use super::inline::{self, Base};
use crate::theme::{self, Family, Role};
use crate::ui::kit;

/// How a table shares the row with its columns. The reader picks it from the table's toolbar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TableWidth {
    /// Columns share the row and the table fills it; a table that wants more than the row
    /// scrolls sideways.
    #[default]
    Full,
    /// The table never exceeds the row: columns shrink and every cell wraps.
    Constrained,
    /// Every column takes the width its text wants and the table does not stretch; it scrolls
    /// sideways only when it is wider than the row.
    Fit,
}

impl TableWidth {
    /// The mode the toolbar button moves to.
    pub fn next(self) -> TableWidth {
        match self {
            TableWidth::Full => TableWidth::Constrained,
            TableWidth::Constrained => TableWidth::Fit,
            TableWidth::Fit => TableWidth::Full,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TableWidth::Full => "Full",
            TableWidth::Constrained => "Constrained",
            TableWidth::Fit => "Fit content",
        }
    }
}

/// What the reader set on one block from its toolbar. The default is what every block opens with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BlockUi {
    /// The block shows its markdown source instead of its rendered form.
    pub source: bool,
    /// A table's width mode.
    pub width: TableWidth,
}

/// Every block's [`BlockUi`], by source offset — the view's, handed to the rows each frame.
pub type BlockUiMap = Rc<HashMap<usize, BlockUi>>;

/// A toolbar action the view answers, because it needs the view's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Open the dialog on the block, in the form it shows now.
    Expand,
    /// Switch between the rendered form and the source.
    Source,
    /// Move a table to its next width mode.
    Width,
}

/// What a click on one of a block's [`Action`] buttons does. The view supplies it.
///
/// It is given the block's source offset, not a copy of the block: the view finds the block in its
/// document on the click, so nothing is cloned per frame.
pub type ToolHandler = Rc<dyn Fn(usize, Action, &mut Window, &mut App)>;

/// What the dialog shows: a copy of one block, enough to draw it again.
#[derive(Clone)]
pub enum Zoom {
    Code {
        language: Option<String>,
        body: String,
    },
    Table {
        alignments: Vec<ColumnAlign>,
        head: Vec<Cell>,
        rows: Vec<Vec<Cell>>,
        width: TableWidth,
    },
    /// An Excalidraw scene, keyed as the diagram cache keys it. The source is what Copy takes.
    Scene { source: String },
}

/// A block's markdown source: its exact slice of the document, less the trailing line ending, with
/// a CRLF document's line endings as `\n` — what the code view draws.
pub fn source_of(src: &str, block: &Block) -> String {
    src.get(block.range.clone())
        .unwrap_or_default()
        .trim_end()
        .replace("\r\n", "\n")
}

impl Zoom {
    /// The dialog's content for the block at source offset `at`, searching nested blocks too. `ui`
    /// says which form the block shows, and the dialog shows the same one.
    pub fn find(doc: &Document, at: usize, ui: &HashMap<usize, BlockUi>) -> Option<Zoom> {
        let state = ui.get(&at).copied().unwrap_or_default();
        find_in(&doc.blocks, &doc.source, at, state)
    }

    /// The dialog's title.
    pub fn title(&self) -> String {
        match self {
            Zoom::Code {
                language: Some(language),
                ..
            } => format!("Code \u{b7} {language}"),
            Zoom::Code { .. } => "Code".to_string(),
            Zoom::Table { .. } => "Table".to_string(),
            Zoom::Scene { .. } => "Diagram".to_string(),
        }
    }

    /// The whole content as plain text — what Copy puts on the clipboard. A table is tab- and
    /// newline-separated, which is what a spreadsheet pastes as a grid.
    pub fn plain(&self) -> String {
        match self {
            Zoom::Code { body, .. } => body.trim_end_matches('\n').to_string(),
            Zoom::Scene { source } => source.clone(),
            Zoom::Table { head, rows, .. } => {
                let line = |cells: &Vec<Cell>| {
                    cells
                        .iter()
                        .map(|cell| {
                            inline::runs(&cell.spans, &Base::body())
                                .0
                                .replace(['\n', '\t'], " ")
                        })
                        .collect::<Vec<_>>()
                        .join("\t")
                };
                std::iter::once(line(head))
                    .chain(rows.iter().map(line))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
    }
}

fn find_in(blocks: &[Block], src: &str, at: usize, ui: BlockUi) -> Option<Zoom> {
    for block in blocks {
        if block.range.start == at
            && let Some(zoom) = zoom_of(block, src, ui)
        {
            return Some(zoom);
        }
        let nested: Vec<&[Block]> = match &block.kind {
            BlockKind::Quote { blocks, .. } | BlockKind::FootnoteDefinition { blocks, .. } => {
                vec![blocks]
            }
            BlockKind::List { items, .. } => {
                items.iter().map(|item| item.blocks.as_slice()).collect()
            }
            _ => Vec::new(),
        };
        if let Some(found) = nested
            .into_iter()
            .find_map(|inner| find_in(inner, src, at, ui))
        {
            return Some(found);
        }
    }
    None
}

fn zoom_of(block: &Block, src: &str, ui: BlockUi) -> Option<Zoom> {
    match &block.kind {
        BlockKind::Code { language, body, .. } => {
            match (Format::of(language.as_deref()), ui.source) {
                (Some(Format::Excalidraw), false) => Some(Zoom::Scene {
                    source: fences::fence_key(body, fences::is_crlf(src)),
                }),
                _ => Some(Zoom::Code {
                    language: language.clone(),
                    body: body.clone(),
                }),
            }
        }
        BlockKind::Table { .. } if ui.source => Some(Zoom::Code {
            language: Some("markdown".to_string()),
            body: source_of(src, block),
        }),
        BlockKind::Table {
            alignments,
            head,
            rows,
        } => Some(Zoom::Table {
            alignments: alignments.clone(),
            head: head.clone(),
            rows: rows.clone(),
            width: ui.width,
        }),
        _ => None,
    }
}

/// One button of a block's toolbar.
#[allow(clippy::type_complexity)]
pub struct Tool {
    id: &'static str,
    icon: Icon,
    tip: SharedString,
    active: bool,
    on_click: Rc<dyn Fn(&mut Window, &mut App)>,
}

impl Tool {
    /// A button. `id` is unique within one toolbar; the block's offset makes it unique on the page.
    pub fn new(
        id: &'static str,
        icon: impl Into<Icon>,
        tip: impl Into<SharedString>,
        on_click: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Tool {
        Tool {
            id,
            icon: icon.into(),
            tip: tip.into(),
            active: false,
            on_click: Rc::new(on_click),
        }
    }

    /// Drawn in the accent while `active` — a toggle that is on.
    pub fn active(mut self, active: bool) -> Tool {
        self.active = active;
        self
    }

    /// The Expand button, which every block with a toolbar carries.
    pub fn expand(on_click: impl Fn(&mut Window, &mut App) + 'static) -> Tool {
        Tool::new("md-tool-expand", IconName::Maximize, "Expand", on_click)
    }
}

/// `container` with `tools` in a row in its top-right corner, shown while the pointer is over the
/// block. Unchanged when there are no tools.
///
/// `at` is the block's source offset, which keys the buttons' element ids and the hover group.
///
/// `content` is the block's own children, taken here rather than added by the caller afterwards:
/// siblings paint in order, so the toolbar has to be the last child or the block's own backgrounds
/// (a table's header row) are drawn over it.
pub fn toolbar(
    container: Div,
    at: usize,
    tools: Vec<Tool>,
    content: impl IntoIterator<Item = AnyElement>,
) -> Div {
    let container = container.children(content);
    if tools.is_empty() {
        return container;
    }
    let group = format!("md-tools-{at}");

    let buttons = tools.into_iter().map(|tool| {
        let on_click = tool.on_click;
        let tip = tool.tip;
        kit::icon_button(
            (tool.id, at),
            tool.icon,
            tip.clone(),
            tool.active,
            move |_, window, cx| on_click(window, cx),
        )
        .size(px(24.))
        .when(!tool.active, |this| this.bg(theme::surface_raised()))
        .border_1()
        .border_color(theme::border())
    });

    let bar = div()
        .absolute()
        .top_1()
        .right_1()
        .flex()
        .gap_1()
        .opacity(0.)
        .group_hover(group.clone(), |this| this.opacity(1.))
        // A press on the toolbar is the toolbar's: it must not start a text selection under it or
        // select the row.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .children(buttons);

    container.relative().group(group).child(bar)
}

/// The dialog: near the window's size, `body` scrolling both ways inside it.
pub fn overlay(
    zoom: &Zoom,
    body: AnyElement,
    on_copy: impl Fn(&mut Window, &mut App) + 'static,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
    window: &Window,
) -> AnyElement {
    let viewport = window.viewport_size();
    let scroller = kit::scroll_area(
        "md-zoom-bar",
        div()
            .id("md-zoom-scroll")
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .overflow_scroll()
            .bg(theme::markdown().code_bg)
            .border_1()
            .border_color(theme::border())
            .child(body),
    )
    .both()
    .into_any_element();
    let copy = kit::icon_button_if(
        "md-zoom-copy",
        IconName::Copy,
        "Copy all",
        true,
        move |_, window, cx| on_copy(window, cx),
    );
    let hint = div()
        .text_size(theme::font(Family::Chrome, Role::Label))
        .text_color(theme::text_faint())
        .child("Select text and press Cmd+C to copy a part \u{b7} Esc closes")
        .into_any_element();

    kit::modal_sized(
        "md-zoom-dialog",
        theme::accent(),
        f32::from(viewport.width) * 0.94,
        Some(f32::from(viewport.height) * theme::MODAL_MAX_HEIGHT),
        &zoom.title(),
        Some(copy.into_any_element()),
        scroller,
        hint,
        on_close,
        window,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "# T\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```mermaid\ngraph TD;\n```\n";

    fn at(doc: &Document, pick: impl Fn(&BlockKind) -> bool) -> usize {
        doc.blocks
            .iter()
            .find(|block| pick(&block.kind))
            .expect("block")
            .range
            .start
    }

    #[test]
    fn the_width_modes_cycle() {
        let first = TableWidth::default();
        assert_eq!(first, TableWidth::Full);
        assert_eq!(first.next().next().next(), first);
    }

    /// The dialog shows the form the block shows: the grid, or the block's exact source slice.
    #[test]
    fn a_table_zooms_in_the_form_it_shows() {
        let doc = kubiq_md::parse(DOC);
        let table = at(&doc, |kind| matches!(kind, BlockKind::Table { .. }));
        let mut ui = HashMap::new();
        assert!(matches!(
            Zoom::find(&doc, table, &ui),
            Some(Zoom::Table {
                width: TableWidth::Full,
                ..
            })
        ));
        ui.insert(
            table,
            BlockUi {
                source: true,
                ..BlockUi::default()
            },
        );
        match Zoom::find(&doc, table, &ui) {
            Some(Zoom::Code { body, .. }) => assert_eq!(body, "| a | b |\n|---|---|\n| 1 | 2 |"),
            _ => panic!("expected the source"),
        }
    }

    #[test]
    fn a_diagram_in_source_zooms_as_code() {
        let doc = kubiq_md::parse(DOC);
        let fence = at(&doc, |kind| matches!(kind, BlockKind::Code { .. }));
        let ui = HashMap::from([(
            fence,
            BlockUi {
                source: true,
                ..BlockUi::default()
            },
        )]);
        assert!(matches!(
            Zoom::find(&doc, fence, &ui),
            Some(Zoom::Code { .. })
        ));
    }
}
