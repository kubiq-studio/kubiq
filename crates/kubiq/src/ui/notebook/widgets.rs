//! The live controls of a notebook (`ipywidgets`), drawn with the kit. What a model becomes is
//! [`Control::of`], and what a control sends is `app/notebook_outputs.rs`.
//!
//! Text fields and sliders are entities, because they need a `Window` and keep a caret or a drag.
//! They live in the store of `outputs.rs` by their place: the cell, the output and the path of
//! models to them. Everything else is drawn from the model at each frame.

use std::cell::RefCell;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Rgba, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, WeakEntity, Window, div, px, relative,
};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use gpui_component::slider::{SliderEvent, SliderState, SliderValue};
use gpui_component::{Icon, IconName, Sizable as _, Size};
use serde_json::{Map, Value, json};

use super::outputs;
use crate::app::AppState;
use crate::state::notebook::{Key, notebooks};
use crate::state::notebook_widgets::{
    Control, Entry, Flow, Layout, Length, Scale, Shape, Tone, pick, shown,
};
use crate::theme::{self, Family, Role};
use crate::ui::cells::output;
use crate::ui::kit::{self, ButtonStyle, PickerStyle, Width};
use crate::ui::{handler, indexed};

/// The most models inside each other, and in one output. A model can name itself as its child.
const DEPTH_MAX: usize = 16;
const COUNT_MAX: usize = 400;
/// The sentence for a control whose model is gone.
const DEAD: &str = "This control needs a running kernel. Run the cell again.";
const OFF: &str = "The notebook turned this control off.";

/// The models above the one that is drawn. An `Output` widget draws outputs, and these can hold
/// widgets again, so the path crosses `output_view`.
#[derive(Default)]
struct Walk {
    path: Vec<String>,
    count: usize,
}

thread_local! {
    static WALK: RefCell<Walk> = RefCell::default();
}

/// Draw inside a model, unless that makes a circle or goes too deep.
fn inside(id: &str, draw: impl FnOnce() -> AnyElement) -> Option<AnyElement> {
    let free = WALK.with_borrow_mut(|walk| {
        let free = walk.path.len() < DEPTH_MAX
            && walk.count < COUNT_MAX
            && !walk.path.iter().any(|above| above == id);
        if free {
            walk.path.push(id.to_string());
            walk.count += 1;
        }
        free
    });
    let drawn = free.then(draw);
    if free {
        WALK.with_borrow_mut(|walk| {
            walk.path.pop();
            if walk.path.is_empty() {
                walk.count = 0;
            }
        });
    }
    drawn
}

/// The model that a `widget-view` output names.
pub(super) fn model_of(view: &str) -> Option<String> {
    let view: Value = serde_json::from_str(view).ok()?;
    Some(view.get("model_id")?.as_str()?.to_string())
}

/// The output that shows model `id`, with its text for a model that is gone.
pub(super) fn output(
    key: &Key,
    place: &str,
    id: &str,
    plain: Option<&str>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(tab) = notebooks(cx).tabs.get(key) else {
        return div().into_any_element();
    };
    if tab.widgets.closed.contains(id) {
        return div().into_any_element();
    }
    if !tab.widgets.models.contains_key(id) {
        return dead(place, plain);
    }
    let selector = format!("nb-widget-{place}");
    outputs::control_frame()
        .debug_selector(move || selector)
        .w_full()
        .child(model(key, place, id, false, cx))
        .into_any_element()
}

fn dead(place: &str, plain: Option<&str>) -> AnyElement {
    let plain = plain.map(kubiq_notebook::output::terminal_text);
    let plain = plain.filter(|text| !text.trim().is_empty());
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_size(theme::font(Family::Content, Role::Meta))
                .text_color(theme::text_faint())
                .child(DEAD),
        )
        .children(plain.map(|text| {
            let id = format!("nb-dead-{place}");
            output::text_block(id, "Output".into(), "control".into(), text, theme::text())
        }))
        .into_any_element()
}

/// One model. `row` says that it stands in a row, where a bar and a slider take the room left.
fn model(key: &Key, place: &str, id: &str, row: bool, cx: &mut Context<AppState>) -> AnyElement {
    let place = format!("{place}/{id}");
    inside(id, || one(key, &place, id, row, cx)).unwrap_or_else(|| {
        words(
            "This control is inside itself or too deep to draw.".into(),
            theme::text_faint(),
        )
    })
}

fn one(key: &Key, place: &str, id: &str, row: bool, cx: &mut Context<AppState>) -> AnyElement {
    let Some(tab) = notebooks(cx).tabs.get(key) else {
        return div().into_any_element();
    };
    let Some(model) = tab.widgets.models.get(id) else {
        return match tab.widgets.closed.contains(id) {
            true => div().into_any_element(),
            false => dead(place, None),
        };
    };
    let layout = tab.widgets.layout(model);
    if layout.hidden {
        return div().into_any_element();
    }
    let control = Control::of(model);
    let enabled = model.enabled();
    let label = match &control {
        // These draw the text in themselves.
        Control::Button { .. } | Control::Toggle { .. } | Control::Check { .. } => String::new(),
        _ => model.description(),
    };
    let text = model.description();
    // The label of a tall control stands at its first line.
    let tall = match &control {
        Control::Field { entry, .. } => *entry == Entry::Area,
        Control::Choice { shape, .. } => matches!(shape, Shape::Radio | Shape::List { .. }),
        Control::Group { .. } | Control::Pages { .. } | Control::Output => true,
        _ => false,
    };
    let tip = model.tooltip();
    let property = match &control {
        Control::Slider { property, .. } => *property,
        _ => "value",
    };
    let value = model.state.get(property).cloned().unwrap_or(Value::Null);
    let view = cx.entity();
    let eid = |part: &str| SharedString::from(format!("nb-w-{place}-{part}"));
    // What a click sends: one property with its new value.
    let set = |name: &'static str| {
        let (key, id) = (key.clone(), id.to_string());
        move |this: &mut AppState, value: Value, cx: &mut Context<AppState>| {
            this.set_widget(&key, &id, change(name, value), cx)
        }
    };

    let body = match control {
        Control::Button { label, tone } => {
            let (key, id) = (key.clone(), id.to_string());
            let press = handler(&view, move |this, _, cx| {
                this.press_widget(&key, &id, json!({ "event": "click" }), cx)
            });
            let style = match tone {
                Tone::Primary => ButtonStyle::Primary,
                Tone::Danger => ButtonStyle::Danger,
                _ => ButtonStyle::Secondary,
            };
            let label = if label.is_empty() {
                "Button".into()
            } else {
                label
            };
            let button = kit::text_button_if(
                eid("button"),
                style,
                None,
                label,
                enabled,
                OFF,
                move |_, window, cx| press(window, cx),
            )
            .when(
                matches!(tone, Tone::Success | Tone::Info | Tone::Warning),
                |it| it.border_color(ink(tone)),
            );
            match tip.clone().filter(|_| enabled) {
                Some(tip) => button
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                    })
                    .into_any_element(),
                None => button.into_any_element(),
            }
        }
        Control::Check { on } => {
            let set = set("value");
            let flip = handler(&view, move |this, _, cx| set(this, json!(!on), cx));
            kit::check_label(eid("check"), text, on, enabled, move |_, window, cx| {
                flip(window, cx)
            })
            .into_any_element()
        }
        Control::Toggle { on, tone } => {
            let set = set("value");
            let flip = handler(&view, move |this, _, cx| set(this, json!(!on), cx));
            let label = if text.is_empty() {
                "Toggle".into()
            } else {
                text
            };
            kit::toggle_pill_if(
                eid("toggle"),
                label,
                ink(tone),
                on,
                enabled,
                OFF,
                move |_, window, cx| flip(window, cx),
            )
            .into_any_element()
        }
        Control::Valid { on, text } => {
            let (icon, colour) = match on {
                true => (IconName::CircleCheck, theme::success()),
                false => (IconName::CircleX, theme::danger()),
            };
            let text = if on || text.is_empty() {
                if on { "Valid".into() } else { "Invalid".into() }
            } else {
                text
            };
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(
                    Icon::new(icon)
                        .with_size(Size::Size(theme::icon_sm()))
                        .text_color(colour),
                )
                .child(words(text, theme::text_muted()))
                .into_any_element()
        }
        Control::Field { entry, live, hint } => {
            let made = || Field::new(view.downgrade(), key.clone(), id.to_string(), place);
            let field = outputs::field(cx, key, place, made);
            field.update(cx, |field, _| field.take(entry, live, hint, value, enabled));
            div().flex_1().min_w(px(0.)).child(field).into_any_element()
        }
        Control::Slider {
            scale,
            property,
            range,
            live,
            readout,
        } => {
            let made = || Track::new(view.downgrade(), key.clone(), id.to_string(), place);
            let track = outputs::track(cx, key, place, made);
            let tip = tip
                .clone()
                .unwrap_or_else(|| "Drag to set the value".into());
            track.update(cx, |track, _| {
                track.spec = Some(Spec {
                    scale,
                    property,
                    range,
                    live,
                    readout,
                    enabled,
                    tip,
                });
                track.value = value;
            });
            div()
                .flex_1()
                .min_w(px(theme::scaled(160.0)))
                .child(track)
                .into_any_element()
        }
        Control::Choice {
            options,
            picked,
            shape,
        } => choice(
            key,
            place,
            options,
            picked,
            shape,
            enabled,
            set("index"),
            cx,
        ),
        Control::Progress { part, tone } => div()
            .flex_1()
            .min_w(px(theme::scaled(120.0)))
            .h(px(theme::scaled(10.0)))
            .bg(theme::fade(theme::text_faint(), 0.25))
            .child(div().h_full().w(relative(part)).bg(ink(tone)))
            .into_any_element(),
        Control::Words { text } => words(text, theme::text()),
        Control::Group { children, flow } => {
            let in_row = flow == Flow::Row;
            let drawn: Vec<AnyElement> = children
                .iter()
                .map(|child| self::model(key, place, child, in_row, cx))
                .collect();
            let base = div().flex_1().min_w(px(0.));
            match flow {
                Flow::Row => base.flex().flex_wrap().items_center().gap_2(),
                Flow::Column => base.flex().flex_col().gap_1p5(),
                Flow::Grid => base.grid().gap_2().grid_cols(layout.columns.unwrap_or(1)),
            }
            .children(drawn)
            .into_any_element()
        }
        Control::Pages {
            children,
            titles,
            open,
            folds,
        } => {
            let set = set("selected_index");
            let page = open.and_then(|at| children.get(at));
            let page = page.map(|child| self::model(key, place, child, false, cx));
            pages(place, titles, open, folds, page, set, cx)
        }
        Control::Stack { child } => child.map_or_else(
            || div().into_any_element(),
            |child| self::model(key, place, &child, false, cx),
        ),
        Control::Output => {
            let outputs = notebooks(cx).tabs.get(key);
            let outputs = outputs.and_then(|tab| tab.widgets.models.get(id));
            let (held, rev) = outputs
                .map(|m| (m.outputs.clone(), m.outputs_rev))
                .unwrap_or_default();
            let facts = outputs::facts_of(key, place, rev, &held, cx);
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap_1()
                .children(
                    (held.iter().zip(facts.iter()).enumerate()).map(|(i, (o, facts))| {
                        outputs::output_view(key, place, i, o, facts, rev, cx)
                    }),
                )
                .into_any_element()
        }
        Control::Unknown { name } => {
            let name = if name.is_empty() {
                "no name".into()
            } else {
                name
            };
            words(
                format!("Kubiq does not draw this type of control ({name})."),
                theme::text_faint(),
            )
        }
    };
    frame(place, label, layout, row, tall, body)
}

fn grows(layout: &Layout) -> bool {
    layout.grow || layout.width == Some(Length::Part(1.0))
}

/// The label and the control in one line, with the width that the layout gives.
fn frame(
    place: &str,
    label: String,
    layout: Layout,
    row: bool,
    tall: bool,
    body: AnyElement,
) -> AnyElement {
    let grow = grows(&layout);
    let label = (!label.trim().is_empty()).then(|| {
        div()
            .flex_none()
            .min_w(px(theme::scaled(90.0)))
            .max_w(px(theme::scaled(240.0)))
            .when(tall, |it| it.pt_1())
            .child(kit::elided(
                SharedString::from(format!("nb-w-{place}-label")),
                label,
                theme::text_muted(),
                theme::font(Family::Content, Role::Dense),
            ))
    });
    // The last model of the path names the control.
    let name = place.rsplit('/').next().unwrap_or_default().to_string();
    div()
        .debug_selector(move || format!("nb-control-{name}"))
        .flex()
        .map(|it| match tall {
            true => it.items_start(),
            false => it.items_center(),
        })
        .gap_2()
        .min_w(px(0.))
        .max_w_full()
        .when(!row, |it| it.w_full())
        .when(row && grow, |it| it.flex_1())
        .map(|it| match layout.width {
            Some(Length::Pixels(width)) => it.w(px(theme::scaled(width))),
            Some(Length::Part(part)) if !row => it.w(relative(part)),
            _ => it,
        })
        .children(label)
        .child(body)
        .into_any_element()
}

fn words(text: String, colour: Rgba) -> AnyElement {
    div()
        .min_w(px(0.))
        .text_size(theme::font(Family::Content, Role::Dense))
        .text_color(colour)
        .child(text)
        .into_any_element()
}

fn ink(tone: Tone) -> Rgba {
    match tone {
        Tone::Plain | Tone::Primary => theme::accent(),
        Tone::Success => theme::success(),
        Tone::Info => theme::info(),
        Tone::Warning => theme::warning(),
        Tone::Danger => theme::danger(),
    }
}

fn change(name: &str, value: Value) -> Map<String, Value> {
    [(name.to_string(), value)].into_iter().collect()
}

#[allow(clippy::too_many_arguments)]
fn choice(
    key: &Key,
    place: &str,
    options: Vec<String>,
    picked: Vec<usize>,
    shape: Shape,
    enabled: bool,
    set: impl Fn(&mut AppState, Value, &mut Context<AppState>) + 'static,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let id = SharedString::from(format!("nb-w-{place}-choice"));
    let many = matches!(shape, Shape::List { many: true, .. });
    let (key, at) = (key.clone(), place.to_string());
    let first = picked.first().copied();
    let held = picked.clone();
    let on_pick = {
        let (key, at) = (key.clone(), at.clone());
        indexed(&view, move |this, index, _, cx| {
            outputs::set_open(cx, &key, &at, false);
            set(this, pick(&held, index, many), cx);
        })
    };
    match shape {
        Shape::Dropdown => {
            let label = first.and_then(|at| options.get(at)).cloned();
            let label = label.unwrap_or_else(|| "Choose\u{2026}".into());
            if !enabled {
                return kit::ghost_button_if(id, None, label, false, OFF, |_, _, _| {})
                    .into_any_element();
            }
            let open = outputs::is_open(cx, &key, &at);
            let toggle = |on: bool| {
                let (key, at) = (key.clone(), at.clone());
                handler(&view, move |_, _, cx| {
                    outputs::set_open(cx, &key, &at, on);
                    cx.notify();
                })
            };
            let mut picker = kit::Picker::new(id, label)
                .style(PickerStyle::Field)
                .items(options)
                .open(open)
                .on_toggle(toggle(true))
                .on_dismiss(toggle(false))
                .on_pick(on_pick);
            if let Some(at) = first {
                picker = picker.selected(at);
            }
            div()
                .w(px(theme::scaled(260.0)))
                .max_w_full()
                .child(picker)
                .into_any_element()
        }
        Shape::Buttons => {
            let options: Vec<(&str, Option<&str>)> =
                options.iter().map(|it| (it.as_str(), None)).collect();
            kit::choice_group(id, &options, first.unwrap_or(usize::MAX), enabled, on_pick)
                .into_any_element()
        }
        Shape::Radio | Shape::List { .. } => {
            let on_pick = std::rc::Rc::new(on_pick);
            let line = theme::scaled(24.0);
            let list = options.into_iter().enumerate().map(|(index, label)| {
                let on = picked.contains(&index);
                let on_pick = on_pick.clone();
                let mark = match shape {
                    Shape::Radio => Some(radio(on)),
                    _ => None,
                };
                div()
                    .id(SharedString::from(format!("{id}-{index}")))
                    .h(px(line))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .min_w(px(0.))
                    .text_size(theme::font(Family::Content, Role::Dense))
                    .text_color(if on {
                        theme::text()
                    } else {
                        theme::text_muted()
                    })
                    .when(on && mark.is_none(), |it| it.bg(theme::selected()))
                    .children(mark)
                    .child(div().min_w(px(0.)).truncate().child(label))
                    .map(|it| match enabled {
                        true => it
                            .cursor_pointer()
                            .hover(|it| it.bg(theme::hover()))
                            .on_click(move |_, window, cx| on_pick(index, window, cx)),
                        false => it.opacity(0.5),
                    })
            });
            let column = div().id(id.clone()).flex().flex_col().children(list);
            match shape {
                Shape::List { rows, .. } => column
                    .w(px(theme::scaled(260.0)))
                    .max_w_full()
                    .h(px(line * rows as f32 + 2.0))
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(theme::border())
                    .bg(theme::surface())
                    .into_any_element(),
                _ => column.into_any_element(),
            }
        }
    }
}

fn radio(on: bool) -> AnyElement {
    div()
        .size(px(theme::scaled(12.0)))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(if on {
            theme::accent()
        } else {
            theme::text_faint()
        })
        .when(on, |it| {
            it.child(
                div()
                    .size(px(theme::scaled(6.0)))
                    .rounded_full()
                    .bg(theme::accent()),
            )
        })
        .into_any_element()
}

fn pages(
    place: &str,
    titles: Vec<String>,
    open: Option<usize>,
    folds: bool,
    page: Option<AnyElement>,
    set: impl Fn(&mut AppState, Value, &mut Context<AppState>) + 'static,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let base = div().flex_1().min_w(px(0.)).flex().flex_col();
    if !folds {
        let options: Vec<(&str, Option<&str>)> =
            titles.iter().map(|title| (title.as_str(), None)).collect();
        let id = SharedString::from(format!("nb-w-{place}-tabs"));
        let on_pick = indexed(&view, move |this, at, _, cx| set(this, json!(at), cx));
        return base
            .gap_2()
            .child(kit::choice_group(
                id,
                &options,
                open.unwrap_or(usize::MAX),
                true,
                on_pick,
            ))
            .children(page.map(|page| {
                div()
                    .w_full()
                    .p_2()
                    .border_1()
                    .border_color(theme::border())
                    .child(page)
            }))
            .into_any_element();
    }
    let set = std::rc::Rc::new(set);
    let mut page = page;
    let mut list = base.border_1().border_color(theme::border());
    for (at, title) in titles.iter().enumerate() {
        let is_open = open == Some(at);
        let set = set.clone();
        let flip = handler(&view, move |this, _, cx| {
            let next = if is_open { Value::Null } else { json!(at) };
            set(this, next, cx)
        });
        list = list.child(kit::disclosure(
            SharedString::from(format!("nb-w-{place}-fold-{at}")),
            title,
            div(),
            is_open,
            move |_, window, cx| flip(window, cx),
        ));
        if is_open {
            list = list.children(page.take().map(|page| div().w_full().p_2().child(page)));
        }
    }
    list.into_any_element()
}

// ── A text field ────────────────────────────────────────────────

enum Input {
    Line(Entity<InputState>),
    Area(Entity<TextareaState>),
}

pub(super) struct Field {
    app: WeakEntity<AppState>,
    key: Key,
    widget: String,
    id: String,
    entry: Entry,
    live: bool,
    hint: String,
    value: Value,
    enabled: bool,
    input: Option<(Input, Subscription)>,
    /// The text of the model that the field shows. `None` puts the model's text in again.
    synced: Option<String>,
}

impl Field {
    fn new(app: WeakEntity<AppState>, key: Key, widget: String, place: &str) -> Self {
        Self {
            app,
            key,
            widget,
            id: format!("nb-w-{place}-field"),
            entry: Entry::Line,
            live: false,
            hint: String::new(),
            value: Value::Null,
            enabled: true,
            input: None,
            synced: None,
        }
    }

    fn take(&mut self, entry: Entry, live: bool, hint: String, value: Value, enabled: bool) {
        if std::mem::discriminant(&self.entry) != std::mem::discriminant(&entry) {
            self.input = None;
        }
        (self.entry, self.live, self.hint) = (entry, live, hint);
        (self.value, self.enabled) = (value, enabled);
    }

    fn typed(&self, cx: &gpui::App) -> String {
        match &self.input {
            Some((Input::Line(input), _)) => input.read(cx).value().to_string(),
            Some((Input::Area(input), _)) => input.read(cx).value().to_string(),
            None => String::new(),
        }
    }

    /// Send what the field holds. Text that is no number gives way to the value of the model.
    fn commit(&mut self, cx: &mut Context<Self>) {
        let typed = self.typed(cx);
        let value = self.entry.read(&typed);
        self.synced = match self.entry.is_number() {
            // The bounds can change the number, so the field takes the answer.
            true => None,
            false => Some(typed),
        };
        if let Some(value) = value.filter(|value| *value != self.value) {
            self.value = value.clone();
            let _ = self.app.update(cx, |app, cx| {
                app.set_widget(&self.key, &self.widget, change("value", value), cx)
            });
        }
        cx.notify();
    }

    fn heard(&mut self, event: &InputEvent, cx: &mut Context<Self>) {
        match event {
            InputEvent::Change if self.live => match self.entry.is_number() {
                // A number that is not complete stays in the field.
                true => {
                    let typed = self.typed(cx);
                    if let Some(value) = self.entry.read(&typed)
                        && value != self.value
                        && shown(&value, None) == typed.trim()
                    {
                        self.synced = Some(typed);
                        self.value = value.clone();
                        let _ = self.app.update(cx, |app, cx| {
                            app.set_widget(&self.key, &self.widget, change("value", value), cx)
                        });
                    }
                }
                false => self.commit(cx),
            },
            InputEvent::PressEnter { .. } if self.entry != Entry::Area => {
                self.commit(cx);
                if !self.entry.is_number() {
                    let _ = self.app.update(cx, |app, cx| {
                        app.press_widget(&self.key, &self.widget, json!({ "event": "submit" }), cx)
                    });
                }
            }
            InputEvent::Blur => self.commit(cx),
            _ => {}
        }
    }
}

impl Render for Field {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = shown(&self.value, None);
        let hint = self.hint.clone();
        if self.input.is_none() {
            let first = text.clone();
            self.input = Some(if self.entry == Entry::Area {
                let input = cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .rows(4)
                        .placeholder(hint)
                        .default_value(first)
                });
                let sub = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                    this.heard(event, cx)
                });
                (Input::Area(input), sub)
            } else {
                let masked = self.entry == Entry::Password;
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(masked)
                        .placeholder(hint)
                        .default_value(first)
                });
                let sub = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                    this.heard(event, cx)
                });
                (Input::Line(input), sub)
            });
            self.synced = Some(text);
        } else if self.synced.as_deref() != Some(text.as_str()) {
            match &self.input {
                Some((Input::Line(input), _)) => {
                    let text = text.clone();
                    input.update(cx, |input, cx| input.set_value(text, window, cx))
                }
                Some((Input::Area(input), _)) => {
                    let text = text.clone();
                    input.update(cx, |input, cx| input.set_value(text, window, cx))
                }
                None => {}
            }
            self.synced = Some(text);
        }
        let id = SharedString::from(self.id.clone());
        let enabled = self.enabled;
        match &self.input {
            Some((Input::Line(input), _)) => {
                let width = match self.entry.is_number() {
                    true => Width::Fixed(px(theme::scaled(140.0))),
                    false => Width::Fill,
                };
                kit::text_field_with(id, input, width, window, cx, |it| it.disabled(!enabled))
                    .when(!enabled, |it| it.opacity(0.5))
                    .into_any_element()
            }
            Some((Input::Area(input), _)) => div()
                .max_w(px(theme::scaled(560.0)))
                .when(!enabled, |it| it.opacity(0.5))
                .child(kit::text_area(id, input, window, cx))
                .into_any_element(),
            None => div().into_any_element(),
        }
    }
}

// ── A slider ────────────────────────────────────────────────────

struct Spec {
    scale: Scale,
    property: &'static str,
    range: bool,
    live: bool,
    readout: Option<String>,
    enabled: bool,
    tip: String,
}

pub(super) struct Track {
    app: WeakEntity<AppState>,
    key: Key,
    widget: String,
    id: String,
    spec: Option<Spec>,
    value: Value,
    /// The track, and what it was built for: its last stop, and whether it is a range.
    slider: Option<(Entity<SliderState>, Subscription, (usize, bool))>,
    at: (usize, usize),
    dragging: bool,
}

impl Track {
    fn new(app: WeakEntity<AppState>, key: Key, widget: String, place: &str) -> Self {
        Self {
            app,
            key,
            widget,
            id: format!("nb-w-{place}-slider"),
            spec: None,
            value: Value::Null,
            slider: None,
            at: (0, 0),
            dragging: false,
        }
    }

    fn heard(&mut self, event: &SliderEvent, cx: &mut Context<Self>) {
        let Some(spec) = &self.spec else {
            return;
        };
        let (value, end) = match event {
            SliderEvent::Change(value) => (value, false),
            SliderEvent::Release(value) => (value, true),
        };
        self.at = match value {
            SliderValue::Single(at) => (at.round() as usize, 0),
            SliderValue::Range(a, b) => (a.round() as usize, b.round() as usize),
        };
        self.dragging = !end;
        // `continuous_update` off sends the position when the hand lets go.
        if spec.live || end {
            let value = match spec.range {
                true => json!([spec.scale.value(self.at.0), spec.scale.value(self.at.1)]),
                false => spec.scale.value(self.at.0),
            };
            if value != self.value {
                self.value = value.clone();
                let change = change(spec.property, value);
                let _ = self.app.update(cx, |app, cx| {
                    app.set_widget(&self.key, &self.widget, change, cx)
                });
            }
        }
        cx.notify();
    }
}

impl Render for Track {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(spec) = &self.spec else {
            return div().into_any_element();
        };
        let now = match (&self.value, spec.range) {
            (Value::Array(two), true) if two.len() == 2 => {
                (spec.scale.stop(&two[0]), spec.scale.stop(&two[1]))
            }
            (value, _) => (spec.scale.stop(value), 0),
        };
        let place = |(a, b): (usize, usize)| match spec.range {
            true => SliderValue::Range(a as f32, b as f32),
            false => SliderValue::Single(a as f32),
        };
        let kind = (spec.scale.last(), spec.range);
        let fits = self.slider.as_ref().is_some_and(|(_, _, of)| *of == kind);
        if !fits {
            let value = place(now);
            let state = cx.new(|_| {
                SliderState::new()
                    .min(0.)
                    .max(kind.0.max(1) as f32)
                    .step(1.)
                    .default_value(value)
            });
            let sub = cx.subscribe(&state, |this, _, event: &SliderEvent, cx| {
                this.heard(event, cx)
            });
            (self.slider, self.at, self.dragging) = (Some((state, sub, kind)), now, false);
        } else if !self.dragging && self.at != now {
            let value = place(now);
            if let Some((state, _, _)) = &self.slider {
                state.update(cx, |state, cx| state.set_value(value, window, cx));
            }
            self.at = now;
        }
        let Some((state, _, _)) = &self.slider else {
            return div().into_any_element();
        };
        let readout = spec.readout.as_deref().map(|format| {
            let label = |at| spec.scale.label(at, Some(format));
            let text = match spec.range {
                true => format!("{} \u{2013} {}", label(self.at.0), label(self.at.1)),
                false => label(self.at.0),
            };
            kit::mono(text, theme::text())
                .flex_none()
                .min_w(px(theme::scaled(56.0)))
                .text_size(theme::font(Family::Content, Role::Dense))
        });
        let slider = kit::Slider::new(SharedString::from(self.id.clone()), state, spec.tip.clone())
            .disabled(!spec.enabled);
        div()
            .w_full()
            .max_w(px(theme::scaled(460.0)))
            .flex()
            .items_center()
            .gap_3()
            .when(!spec.enabled, |it| it.opacity(0.5))
            .child(div().flex_1().min_w(px(0.)).child(slider))
            .children(readout)
            .into_any_element()
    }
}
