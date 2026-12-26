//! `Table`: rows of records under a header that stays.
//!
//! **The rows are prepared once for each change and drawn as they scroll into view.** The columns
//! are read, the rows are copied out of the model and put in order when one of them, the key or the
//! sort is another one. A change of the surface around the table prepares nothing. A frame then builds the elements of the rows on screen and no others, so ten thousand
//! rows scroll like ten.

use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, ClickEvent, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px, uniform_list,
};
use gpui_component::{Icon, IconName, Sizable as _, Size};
use serde_json::{Map, Value, json};

use crate::state::a2ui::transient::Memo;
use crate::state::a2ui::{chart, data};
use crate::theme::{self, Family, Role};
use crate::ui::kit::{
    ButtonStyle, elided, elided_middle, icon_button_toned, meter, slab, spark_fill, text_button,
};

use super::controls::{context, place};
use super::display::{badge_of, status_of};
use super::icons;
use super::layout::sized;
use super::registry::{Emit, ExtCtx, Hold};
use super::tone::{Tone, tone};

/// The least width of a column that has none of its own. Under it the table scrolls sideways.
const FLEXIBLE: f32 = 150.0;

#[derive(Clone, Copy, PartialEq)]
enum Look {
    Text,
    Mono,
    Number,
    Badge,
    Status,
    Progress,
    Spark,
}

struct Column {
    key: String,
    title: SharedString,
    /// In pixels of the payload. The scale of the interface can change while a table is kept, so it
    /// is not in here.
    width: Option<f32>,
    /// The least width of a column with no `width`.
    least: f32,
    /// The field of a row that this column sorts by.
    sort: String,
    /// A text that does not fit loses its middle and keeps its end.
    middle: bool,
    end: bool,
    centre: bool,
    look: Look,
    tones: Map<String, Value>,
}

impl Column {
    fn read(raw: &Value) -> Self {
        let word = |key: &str| raw.get(key).map(data::text).unwrap_or_default();
        let key = word("key");
        let look = match word("kind").as_str() {
            "mono" => Look::Mono,
            "number" => Look::Number,
            "badge" => Look::Badge,
            "status" => Look::Status,
            "progress" => Look::Progress,
            "spark" => Look::Spark,
            _ => Look::Text,
        };
        let align = word("align");
        let size = |field: &str| {
            raw.get(field)
                .and_then(data::number)
                .map(|width| (width as f32).clamp(24.0, 2000.0))
        };
        Self {
            sort: match word("sortKey") {
                field if field.is_empty() => key.clone(),
                field => field,
            },
            middle: word("cut") == "middle",
            width: size("width"),
            least: size("minWidth").unwrap_or(FLEXIBLE),
            title: match word("title") {
                title if title.is_empty() => key.clone(),
                title => title,
            }
            .into(),
            key,
            // Digits line up on their last place, so numbers go to the end of their column.
            end: matches!(align.as_str(), "end" | "right")
                || (align.is_empty() && look == Look::Number),
            centre: align == "center",
            look,
            tones: raw
                .get("tones")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
        }
    }

    /// The box of one cell of this column, in the header and in every row.
    fn cell(&self) -> Div {
        div()
            .flex()
            .items_center()
            .px_2()
            .min_w(px(0.))
            .overflow_hidden()
            .when(self.end, |this| this.justify_end())
            .when(self.centre, |this| this.justify_center())
            .map(|this| match self.width {
                Some(width) => this.flex_none().w(px(theme::scaled(width))),
                None => this.flex_1().min_w(px(theme::scaled(self.least))),
            })
    }

    /// What a cell says, the tone it says it in, and whether it is still going on.
    fn reading(&self, cell: &Value) -> (String, Tone, bool) {
        let text = data::text(cell);
        let named = cell
            .get("tone")
            .or_else(|| self.tones.get(&text))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let busy = cell.get("busy").and_then(Value::as_bool) == Some(true);
        (text, tone(named), busy)
    }
}

struct RowAction {
    name: String,
    label: SharedString,
    icon: Option<Icon>,
    ink: gpui::Rgba,
}

/// Everything a frame needs, ready to draw.
struct Prepared {
    columns: Vec<Column>,
    /// The columns as the payload has them.
    given: Vec<Value>,
    row_key: String,
    rows: Vec<Value>,
    keys: Vec<String>,
    order: Vec<usize>,
    sort: Option<(String, bool)>,
}

impl Prepared {
    fn read(ext: &ExtCtx) -> Self {
        let given = match ext.value("columns").into_owned() {
            Value::Array(columns) => columns,
            _ => Vec::new(),
        };
        let columns: Vec<Column> = given.iter().map(Column::read).collect();
        let rows = match ext.value("rows").into_owned() {
            Value::Array(rows) => rows,
            _ => Vec::new(),
        };
        let named = ext.text("rowKey");
        let sort = data::read_sort(&ext.held("sort"));
        let order = data::sort_rows(
            &rows,
            sort.as_ref().map(|(key, desc)| {
                // The model names a column, and the column names the field.
                let column = columns.iter().find(|column| column.key == *key);
                (column.map_or(key.as_str(), |column| &column.sort), *desc)
            }),
        );
        Self {
            columns,
            given,
            keys: rows
                .iter()
                .enumerate()
                .map(|(index, row)| data::row_key(row, &named, index))
                .collect(),
            row_key: named,
            rows,
            order,
            sort,
        }
    }

    /// Whether this still shows what the surface has. The rows are last, because they are the most.
    fn shows(&self, ext: &ExtCtx) -> bool {
        self.sort == data::read_sort(&ext.held("sort"))
            && self.row_key == ext.text("rowKey")
            && data::same_list(&self.given, &ext.value("columns"))
            && data::same_list(&self.rows, &ext.value("rows"))
    }

    /// The context of an event on a row. `index` is the row's place in `rows`, and not on screen:
    /// a sort does not change what a script finds there.
    fn context(&self, index: usize) -> Map<String, Value> {
        context([
            ("row", self.rows[index].clone()),
            ("key", json!(self.keys[index])),
            ("index", place(index)),
        ])
    }
}

/// What a press on a row does.
#[derive(Clone)]
struct Handlers {
    select: Option<Hold>,
    row: Option<Emit>,
    open: Option<Emit>,
    action: Option<Emit>,
}

pub(super) fn draw(ext: &ExtCtx) -> AnyElement {
    let memo = ext.remembered::<Memo<Prepared>>();
    let table = memo.get_from(
        ext.ctx.revision,
        |held| held.shows(ext),
        || Prepared::read(ext),
    );
    let count = table.order.len();
    let selected = match ext.held("selected").as_ref() {
        Value::Null => None,
        key => Some(data::text(key)),
    };
    let actions: Rc<Vec<RowAction>> = Rc::new(
        ext.value("actions")
            .as_array()
            .into_iter()
            .flatten()
            .map(|raw| {
                let word = |key: &str| raw.get(key).map(data::text).unwrap_or_default();
                let named = word("tone");
                RowAction {
                    label: match word("label") {
                        label if label.is_empty() => word("name"),
                        label => label,
                    }
                    .into(),
                    name: word("name"),
                    icon: icons::icon(&word("icon")),
                    ink: match named.is_empty() {
                        true => theme::text_muted(),
                        false => tone(&named).ink,
                    },
                }
            })
            .collect(),
    );
    let pressed = Handlers {
        select: ext
            .props
            .contains_key("selected")
            .then(|| ext.hold("selected")),
        row: ext.event("onRow"),
        open: ext.event("onOpen"),
        action: ext.event("onAction"),
    };

    let row_height = theme::scaled(30.);
    let natural = row_height * (count.clamp(1, 12) as f32 + 1.0);
    let least: f32 = table
        .columns
        .iter()
        .map(|column| theme::scaled(column.width.unwrap_or(column.least)))
        .sum::<f32>()
        + theme::accent_edge();

    let body = match count {
        0 => {
            let words = match ext.text("empty") {
                words if words.is_empty() => "Nothing here".to_string(),
                words => words,
            };
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .min_h(px(row_height))
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text_faint())
                .child(SharedString::from(words))
                .into_any_element()
        }
        _ => {
            let (table, key) = (table.clone(), SharedString::from(ext.key.to_string()));
            crate::ui::kit::scroll_area(
                uniform_list(
                    ext.eid("rows"),
                    count,
                    move |range: Range<usize>, _: &mut Window, _: &mut App| {
                        range
                            .map(|at| {
                                row(
                                    &key,
                                    &table,
                                    at,
                                    selected.as_deref(),
                                    &actions,
                                    &pressed,
                                    row_height,
                                )
                            })
                            .collect()
                    },
                )
                .flex_1()
                .min_h(px(0.)),
            )
            .into_any_element()
        }
    };

    sized(ext, slab(theme::border()))
        .map(|this| match (ext.height(), ext.fills()) {
            (Some(_), _) => this,
            // A table that shares a panel with others keeps a header and two rows.
            (None, true) => this.min_h(px(row_height * 3.0)),
            (None, false) => this.h(px(natural)).flex_none(),
        })
        .min_w(px(0.))
        .overflow_hidden()
        .child(
            div()
                .id(ext.eid("sideways"))
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .overflow_x_scroll()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h(px(0.))
                        .min_w(px(least))
                        .child(header(ext, &table, &memo))
                        .child(body),
                ),
        )
        .into_any_element()
}

fn header(ext: &ExtCtx, table: &Rc<Prepared>, memo: &Rc<Memo<Prepared>>) -> AnyElement {
    let sort = table.sort.as_ref();
    let hold = ext.hold("sort");
    let cells = table.columns.iter().enumerate().map(|(at, column)| {
        let sorted = sort.filter(|(key, _)| *key == column.key);
        let next = data::next_sort(sort.map(|(key, desc)| (key.as_str(), *desc)), &column.key);
        let (hold, memo) = (hold.clone(), memo.clone());
        let arrow = sorted.map(|(_, desc)| {
            Icon::new(match desc {
                true => IconName::ArrowDown,
                false => IconName::ArrowUp,
            })
            .with_size(Size::XSmall)
            .text_color(theme::accent())
        });
        column
            .cell()
            .id(ext.eid(format!("head-{at}")))
            .h_full()
            .gap_1()
            .cursor_pointer()
            .hover(|this| this.bg(theme::hover()).text_color(theme::text()))
            .when(sorted.is_some(), |this| this.text_color(theme::text()))
            .child(div().min_w(px(0.)).truncate().child(column.title.clone()))
            .children(arrow)
            .on_click(move |_, window, cx| {
                memo.forget();
                hold(next.clone(), window, cx);
            })
    });
    div()
        .flex()
        .flex_none()
        .w_full()
        .h(px(theme::scaled(30.)))
        .pl(px(theme::accent_edge()))
        .border_b(px(theme::hairline()))
        .border_color(theme::border())
        .bg(theme::surface_raised())
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::text_muted())
        .children(cells)
        .into_any_element()
}

fn row(
    key: &SharedString,
    table: &Rc<Prepared>,
    at: usize,
    selected: Option<&str>,
    actions: &Rc<Vec<RowAction>>,
    pressed: &Handlers,
    height: f32,
) -> AnyElement {
    let Some(index) = table.order.get(at).copied() else {
        return div().into_any_element();
    };
    let id = |part: &str| crate::ui::eid2(part, key, &table.keys[index]);
    let is_selected = selected == Some(table.keys[index].as_str());
    let answers = pressed.select.is_some() || pressed.row.is_some() || pressed.open.is_some();
    let group = SharedString::from(format!("a2ui-row-{key}-{index}"));

    let cells = table.columns.iter().enumerate().map(|(place, column)| {
        let value = table.rows[index].get(&column.key).unwrap_or(&Value::Null);
        column
            .cell()
            .child(cell(column, value, id(&format!("a2ui-cell-{place}"))))
    });

    let verbs = (!actions.is_empty()).then(|| {
        let buttons = actions.iter().enumerate().map(|(at, action)| {
            let (table, fire) = (table.clone(), pressed.action.clone());
            let name = action.name.clone();
            let click = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                if let Some(fire) = &fire {
                    let mut context = table.context(index);
                    context.insert("action".into(), json!(name));
                    fire(context, window, cx);
                }
            };
            let id = id(&format!("a2ui-verb-{at}"));
            match &action.icon {
                Some(icon) => {
                    icon_button_toned(id, icon.clone(), action.label.clone(), action.ink, click)
                        .size(px(24.))
                }
                None => text_button(id, ButtonStyle::Ghost, None, action.label.clone(), click)
                    .h(px(24.)),
            }
        });
        div()
            .absolute()
            .right_0()
            .top_0()
            .bottom_0()
            .flex()
            .items_center()
            .gap_0p5()
            .px_1()
            .border_l(px(theme::hairline()))
            .border_color(theme::border())
            .bg(theme::surface_raised())
            .invisible()
            .group_hover(group.clone(), |this| this.visible())
            .children(buttons)
    });

    let (table, pressed) = (table.clone(), pressed.clone());
    div()
        .id(id("a2ui-row"))
        .group(group)
        .relative()
        .w_full()
        .h(px(height))
        .flex()
        .items_center()
        .pl(px(theme::accent_edge()))
        .border_b(px(theme::hairline()))
        .border_color(theme::border())
        .map(|this| match is_selected {
            // A mark of its own and not a border, because a box has one border colour.
            true => this.bg(theme::accent_soft()).child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(theme::accent_edge()))
                    .bg(theme::accent()),
            ),
            false => this.hover(|this| this.bg(theme::hover())),
        })
        .when(answers, |this| this.cursor_pointer())
        .children(cells)
        .children(verbs)
        .on_click(move |event, window, cx| {
            if event.click_count() > 1 {
                if let Some(open) = &pressed.open {
                    open(table.context(index), window, cx);
                }
                return;
            }
            if let Some(select) = &pressed.select {
                select(json!(table.keys[index]), window, cx);
            }
            if let Some(fire) = &pressed.row {
                fire(table.context(index), window, cx);
            }
        })
        .into_any_element()
}

fn cell(column: &Column, value: &Value, id: gpui::ElementId) -> AnyElement {
    let body = theme::font(Family::Chrome, Role::Body);
    let small = theme::font(Family::Chrome, Role::Label);
    match column.look {
        Look::Text | Look::Mono | Look::Number => {
            let (text, tone, _) = column.reading(value);
            let size = if column.look == Look::Text {
                body
            } else {
                small
            };
            let run = match column.middle {
                true => elided_middle(id, text, tone.ink, size),
                false => elided(id, text, tone.ink, size),
            }
            .when(column.look != Look::Text, |this| {
                this.font_family(theme::MONO_FONT)
            });
            run.when(column.end, |this| this.text_right())
                .when(column.centre, |this| this.text_center())
                .into_any_element()
        }
        _ if value.is_null() => div().into_any_element(),
        Look::Badge => {
            let (text, tone, _) = column.reading(value);
            badge_of(text, tone, None).into_any_element()
        }
        Look::Status => {
            let (text, tone, busy) = column.reading(value);
            status_of(id, text, tone, busy).into_any_element()
        }
        Look::Progress => {
            let (_, tone, _) = column.reading(value);
            let part = value.get("value").unwrap_or(value);
            let part = data::number(part).unwrap_or(0.0).clamp(0.0, 1.0);
            // With no tone of its own a bar is the accent, as every bar in the window is.
            let ink = match tone == super::tone::tone("") {
                true => theme::accent(),
                false => tone.ink,
            };
            div()
                .flex()
                .flex_1()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w(px(0.)).child(meter(part as f32, ink)))
                .child(
                    div()
                        .flex_none()
                        .w(px(theme::scaled(32.)))
                        .flex()
                        .justify_end()
                        .font_family(theme::MONO_FONT)
                        .text_size(small)
                        .text_color(theme::text_muted())
                        .child(chart::format(part, "ratio", 0.01)),
                )
                .into_any_element()
        }
        Look::Spark => {
            let values = value.as_array().into_iter().flatten();
            let values: Vec<f64> = values.filter_map(data::number).collect();
            div()
                .flex_1()
                .h(px(theme::scaled(16.)))
                .child(spark_fill(values, theme::db_chart(1), false))
                .into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_put_in_order_once_for_each_value() {
        super::super::registry::tests::prepares_once::<Prepared>(
            json!({"component": "Table", "columns": {"path": "/columns"}, "rowKey": {"path": "/key"},
                   "rows": {"path": "/rows"}, "sort": {"path": "/sort"}}),
            json!({"columns": [{"key": "n"}], "rows": [{"n": 2}, {"n": 1}], "key": "n", "sort": null}),
            &[
                ("/rows/0/n", json!(3)),
                ("/columns/0/title", json!("N")),
                ("/key", json!("id")),
                ("/sort", json!({"key": "n"})),
            ],
        );
    }
}
