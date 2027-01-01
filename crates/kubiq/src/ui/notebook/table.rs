//! A data frame of a notebook as a grid: sort by a click on a header, filter, copy as
//! tab-separated text, and a full-size view.
//!
//! The grid is an entity of its own, because its field and its table need a `Window`. It lives in
//! the store of `outputs.rs`, so the order, the filter and the scroll position stay when the list
//! of cells drops its row. Its height depends on the number of rows that the cell printed, and not
//! on the filter, so a row of the list keeps its height.

use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::table::{Column, DataTable, TableDelegate, TableState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, Sizable as _, Size};
use kubiq_notebook::table::{Table, View, missing};

use crate::theme::{self, Family, Role};
use crate::ui::cells::keys::CommandMode;
use crate::ui::db::table::grid::{CELL_ROLE, GRID_SIZE};
use crate::ui::kit;

/// Rows drawn under the cell. The rest scrolls.
const INLINE_ROWS: usize = 12;
/// Rows that give a column its width.
const SAMPLE_ROWS: usize = 50;
/// The width of a character as a part of the font size, as the database grid has it.
const CHAR_WIDTH_EM: f32 = 0.58;
const MIN_WIDTH: f32 = 60.0;
const MAX_WIDTH: f32 = 420.0;
/// The longest text drawn in a cell. Copy gives the whole text.
const MAX_CHARS: usize = 300;

pub(super) struct Rows {
    table: Arc<Table>,
    view: View,
    shown: Vec<usize>,
    widths: Vec<Pixels>,
}

impl Rows {
    fn new(table: Arc<Table>, view: View) -> Self {
        let shown = table.view(&view);
        let em = f32::from(theme::font(Family::Content, CELL_ROLE));
        let sample = || table.rows.iter().take(SAMPLE_ROWS);
        let widths = table.columns.iter().enumerate().map(|(at, column)| {
            let cells = sample().map(|row| row.cells[at].chars().take(MAX_CHARS).count());
            let chars = cells
                .chain([column.name.chars().count()])
                .max()
                .unwrap_or(0);
            // The header has the mark of the order beside its name.
            px((chars as f32 * em * CHAR_WIDTH_EM + theme::scaled(36.0))
                .clamp(theme::scaled(MIN_WIDTH), theme::scaled(MAX_WIDTH)))
        });
        let widths = widths.collect();
        Self {
            table,
            view,
            shown,
            widths,
        }
    }

    /// Ascending, then descending, then the order of the notebook.
    fn turn(&mut self, column: usize) {
        self.view.sort = match self.view.sort {
            Some((at, false)) if at == column => Some((column, true)),
            Some((at, true)) if at == column => None,
            _ => Some((column, false)),
        };
        self.shown = self.table.view(&self.view);
    }

    fn filter(&mut self, text: String) {
        self.view.filter = text;
        self.shown = self.table.view(&self.view);
    }

    fn facts(&self) -> String {
        let facts = self.table.facts();
        match self.view.filter.trim().is_empty() {
            true => facts,
            false => format!("{facts} \u{b7} {} match", self.shown.len()),
        }
    }
}

impl TableDelegate for Rows {
    fn columns_count(&self, _: &App) -> usize {
        self.table.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.shown.len()
    }

    fn column(&self, at: usize, _: &App) -> Column {
        let of = &self.table.columns[at];
        let column = Column::new(at.to_string(), of.name.clone())
            .width(self.widths[at])
            .min_width(px(theme::scaled(40.0)));
        match of.numeric {
            true => column.text_right(),
            false => column,
        }
    }

    fn render_th(
        &mut self,
        at: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let column = &self.table.columns[at];
        let what = match &column.kind {
            Some(kind) => format!("{} \u{b7} {kind}", column.name),
            None => column.name.clone(),
        };
        let (mark, next) = match self.view.sort {
            Some((of, false)) if of == at => (Some(IconName::ArrowUp), "sort descending"),
            Some((of, true)) if of == at => (Some(IconName::ArrowDown), "stop the sort"),
            _ => (None, "sort ascending"),
        };
        let tip = SharedString::from(format!("{what}\nClick to {next}").trim().to_string());
        let mark = mark.map(|icon| {
            Icon::new(icon)
                .with_size(Size::Size(theme::icon_sm()))
                .text_color(theme::accent())
                .flex_none()
        });
        div()
            .id(("nb-table-th", at))
            .debug_selector(move || format!("nb-table-th-{at}"))
            .size_full()
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .text_size(theme::font(Family::Content, CELL_ROLE))
            .when(column.numeric, |this| this.justify_end())
            .when(column.index, |this| this.text_color(theme::text_faint()))
            .child(div().min_w(px(0.)).truncate().child(column.name.clone()))
            .children(mark)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_click(cx.listener(move |table, _, _, cx| {
                table.delegate_mut().turn(at);
                table.clear_selection(cx);
                cx.notify();
            }))
    }

    fn render_td(
        &mut self,
        row: usize,
        at: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let column = &self.table.columns[at];
        let row = self
            .shown
            .get(row)
            .and_then(|row| self.table.rows.get(*row));
        let text = row.map_or("", |row| row.cells[at].as_str());
        let faint = missing(text) || row.is_some_and(|row| row.gap);
        let colour = match (faint, column.index) {
            (true, _) => theme::text_faint(),
            (_, true) => theme::text_muted(),
            _ => theme::text(),
        };
        // One line for each row: a line break in a cell is a space.
        let text: String = text
            .chars()
            .take(MAX_CHARS)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        div()
            .size_full()
            .flex()
            .items_center()
            .font_family(theme::MONO_FONT)
            .text_size(theme::font(Family::Content, CELL_ROLE))
            .text_color(colour)
            .when(column.index, |this| this.font_weight(FontWeight::SEMIBOLD))
            .when(column.numeric, |this| this.justify_end())
            .child(
                div()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(text),
            )
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_size(theme::font(Family::Content, Role::Dense))
            .text_color(theme::text_faint())
            .child(match self.table.rows.is_empty() {
                true => "No rows",
                false => "No row matches the filter",
            })
    }

    fn cell_text(&self, row: usize, at: usize, _: &App) -> String {
        let row = self
            .shown
            .get(row)
            .and_then(|row| self.table.rows.get(*row));
        row.map_or_else(String::new, |row| row.cells[at].clone())
    }
}

/// The part that needs a `Window`, built at the first frame.
struct Parts {
    grid: Entity<TableState<Rows>>,
    filter: Entity<InputState>,
    _changes: Subscription,
}

pub(super) struct TableOutput {
    id: String,
    title: String,
    table: Arc<Table>,
    parts: Option<Parts>,
    zoomed: bool,
}

impl TableOutput {
    pub(super) fn new(id: String, title: String, table: Table) -> Self {
        Self {
            id,
            title,
            table: Arc::new(table),
            parts: None,
            zoomed: false,
        }
    }

    /// Take what the cell printed now. The order and the filter stay when the columns do.
    pub(super) fn set_table(&mut self, table: Table, cx: &mut Context<Self>) {
        let same = table.columns.len() == self.table.columns.len()
            && (table.columns.iter().zip(&self.table.columns)).all(|(a, b)| a.name == b.name);
        self.table = Arc::new(table);
        if let Some(parts) = &self.parts {
            let table = self.table.clone();
            parts.grid.update(cx, |grid, cx| {
                let mut view = grid.delegate().view.clone();
                if !same {
                    view.sort = None;
                }
                *grid.delegate_mut() = Rows::new(table, view);
                grid.clear_selection(cx);
                grid.refresh(cx);
            });
        }
        cx.notify();
    }

    fn build(&self, window: &mut Window, cx: &mut Context<Self>) -> Parts {
        let rows = Rows::new(self.table.clone(), View::default());
        let grid = cx.new(|cx| {
            TableState::new(rows, window, cx)
                .sortable(false)
                .col_movable(false)
                .col_selectable(false)
                .cell_selectable(true)
        });
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter rows"));
        let changes = cx.subscribe(&filter, |this, filter, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let text = filter.read(cx).value().to_string();
            if let Some(parts) = &this.parts {
                parts.grid.update(cx, |grid, cx| {
                    grid.delegate_mut().filter(text);
                    grid.clear_selection(cx);
                    cx.notify();
                });
            }
            cx.notify();
        });
        Parts {
            grid,
            filter,
            _changes: changes,
        }
    }

    fn zoom(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.zoomed = on;
        if on && let Some(parts) = &self.parts {
            // Escape closes the view, so something in it must have the keyboard.
            let focus = gpui::Focusable::focus_handle(parts.filter.read(cx), cx);
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn toolbar(&self, parts: &Parts, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let facts = parts.grid.read(cx).delegate().facts();
        let id = |part: &str| SharedString::from(format!("{}-{part}", self.id));
        let grid = parts.grid.clone();
        let copy = kit::icon_button(
            id("copy"),
            IconName::Copy,
            "Copy the rows as TSV",
            false,
            move |_, _, cx| {
                let rows = grid.read(cx).delegate();
                let text = rows.table.tsv(&rows.shown);
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            },
        )
        .debug_selector(|| "nb-table-copy".into());
        let zoom = (!self.zoomed).then(|| {
            kit::icon_button(
                id("zoom"),
                IconName::Maximize,
                "Zoom (F)",
                false,
                cx.listener(|this, _, window, cx| this.zoom(true, window, cx)),
            )
        });
        div()
            .h(px(theme::scaled(TOOLBAR)))
            .w_full()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(
                kit::elided(
                    id("facts"),
                    facts,
                    theme::text_faint(),
                    theme::font(Family::Content, Role::Meta),
                )
                .flex_1(),
            )
            .child(
                kit::text_field(
                    id("filter"),
                    &parts.filter,
                    kit::Width::Fixed(px(theme::scaled(180.0))),
                    window,
                    cx,
                )
                .debug_selector(|| "nb-table-filter".into()),
            )
            .child(copy)
            .children(zoom)
            .into_any_element()
    }

    /// The height of the grid under the cell.
    fn height(&self) -> Pixels {
        let rows = self.table.rows.len().clamp(1, INLINE_ROWS);
        // One row for the header, and one for the scrollbar under a wide table.
        GRID_SIZE.table_row_height() * (rows + 1) as f32 + px(theme::scaled(14.0))
    }
}

/// The height of the line over the grid.
const TOOLBAR: f32 = 36.0;

impl Render for TableOutput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.parts.is_none() {
            self.parts = Some(self.build(window, cx));
        }
        let parts = self.parts.as_ref().expect("built above");
        let toolbar = self.toolbar(parts, window, cx);
        let grid = DataTable::new(&parts.grid)
            .with_size(GRID_SIZE)
            .stripe(true)
            .bordered(false);
        let selector = self.id.clone();
        let caption = self.table.caption.clone().map(|caption| {
            div()
                .flex_none()
                .w_full()
                .truncate()
                .text_size(theme::font(Family::Content, Role::Meta))
                .text_color(theme::text_muted())
                .child(caption)
        });
        let frame = div()
            .id(SharedString::from(self.id.clone()))
            .debug_selector(move || selector)
            .w_full()
            .flex()
            .flex_col();
        if !self.zoomed {
            return frame
                .child(toolbar)
                .children(caption)
                .child(
                    div()
                        .w_full()
                        .h(self.height())
                        .flex_none()
                        .border_1()
                        .border_color(theme::border())
                        .child(grid),
                )
                .into_any_element();
        }

        // The full-size view has the grid, and the cell keeps its height.
        let viewport = window.viewport_size();
        let body = div()
            .id("nb-table-zoom-content")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            // In a field of a cell Escape is `CommandMode`, so it comes as that action.
            .on_action(
                cx.listener(|this, _: &CommandMode, window, cx| this.zoom(false, window, cx)),
            )
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.zoom(false, window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(toolbar)
            .child(div().flex_1().min_h(px(0.)).w_full().child(grid))
            .into_any_element();
        let footer = div()
            .text_size(theme::font(Family::Chrome, Role::Label))
            .text_color(theme::text_faint())
            .child("Click a header to sort \u{b7} Esc closes")
            .into_any_element();
        let this = cx.entity();
        let dialog = kit::modal_sized(
            "nb-table-zoom",
            theme::accent(),
            f32::from(viewport.width) * 0.94,
            Some(f32::from(viewport.height) * theme::MODAL_MAX_HEIGHT),
            &self.title,
            None,
            body,
            footer,
            move |window, cx| this.update(cx, |this, cx| this.zoom(false, window, cx)),
            window,
        );
        frame
            .child(div().h(px(theme::scaled(TOOLBAR))).flex_none())
            .children(caption)
            .child(div().h(self.height()).flex_none())
            .child(dialog)
            .into_any_element()
    }
}
