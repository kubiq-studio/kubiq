//! The size of a form, counted before anything of it is laid out.
//!
//! The walk is the one of the renderer, but it stops at the first cap. So a form that is far too large
//! costs what the cap costs, and never its own size.

use crate::state::a2ui::{Children, Component, Dynamic, Kind, Scope, Surface, data, value};
use crate::state::a2ui::{extension_children, live::Live};
use kubiq_spaces::limits::{self as cap, Over};
use serde_json::{Map, Value};

use crate::ui::spaces::kit;

/// What a form draws.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub components: usize,
    /// What it costs to lay out, against a component in a flat list. The layout measures the content
    /// of a row once more, so each row around a component adds to its cost.
    pub work: usize,
    pub depth: usize,
    pub inputs: usize,
    /// The rows of its tables, the items of its trees, steps, timelines and meters, and the lines of
    /// its logs and diffs.
    pub rows: usize,
    /// The values of its charts.
    pub points: usize,
    /// Characters of the texts that are laid out whole.
    pub text: usize,
}

/// Measure a form, or say which cap it passes.
pub fn form(live: &Live) -> Result<Size, Over> {
    let Some(surface) = &live.surface else {
        return Ok(Size::default());
    };
    let mut walk = Walk {
        surface,
        model: &live.model,
        size: Size::default(),
        around: 0.0,
        work: 0.0,
        values: 0,
    };
    walk.step(&surface.root, 1, Scope::default())?;
    Ok(walk.size)
}

struct Walk<'a> {
    surface: &'a Surface,
    model: &'a Value,
    size: Size,
    /// What the rows around the component at hand add to its cost.
    around: f32,
    /// [`Size::work`], in parts.
    work: f32,
    /// The values that were read.
    values: usize,
}

impl Walk<'_> {
    fn step(&mut self, id: &str, depth: usize, scope: Scope<'_>) -> Result<(), Over> {
        let Some(component) = self.surface.get(id) else {
            return Ok(());
        };
        let hidden = |c: &Component| c.accessibility.as_ref().is_some_and(|a| a.hidden);
        if hidden(component) {
            return Ok(());
        }
        self.size.depth = self.size.depth.max(depth);
        Over::check("components inside each other", depth, cap::FORM_DEPTH)?;
        self.add(1, weight(&component.kind))?;
        let around = self.around;
        self.around = match &component.kind {
            Kind::Row { .. } => around + ROW,
            // These give their content a size of its own, so the count starts again.
            Kind::Extension { component, .. }
                if matches!(component.as_str(), "Panel" | "Scroll" | "Split" | "Cell") =>
            {
                0.0
            }
            _ => around,
        };
        self.inside(component, depth, scope)?;
        self.around = around;
        Ok(())
    }

    fn inside(
        &mut self,
        component: &Component,
        depth: usize,
        scope: Scope<'_>,
    ) -> Result<(), Over> {
        let one = |child: &Option<String>| Children::Explicit(child.iter().cloned().collect());
        match &component.kind {
            Kind::Text { text, .. } => self.text(text.as_ref(), scope),
            Kind::TextField { value, label, .. }
            | Kind::DateTimeInput { value, label, .. }
            | Kind::Slider { value, label, .. } => {
                self.text(label.as_ref(), scope)?;
                self.text(value.as_ref(), scope)?;
                self.size.inputs += 1;
                Over::check("inputs", self.size.inputs, cap::INPUTS)?;
                self.writes(value.as_ref(), scope)
            }
            Kind::CheckBox { value, label, .. } => {
                self.text(label.as_ref(), scope)?;
                self.writes(value.as_ref(), scope)
            }
            Kind::ChoicePicker {
                options,
                value,
                label,
                ..
            } => {
                self.add(options.len(), 2.0)?;
                self.text(label.as_ref(), scope)?;
                for option in options {
                    self.text(option.label.as_ref(), scope)?;
                }
                self.writes(value.as_ref(), scope)
            }
            Kind::Row { children, .. }
            | Kind::Column { children, .. }
            | Kind::List { children, .. } => self.children(children, depth, scope),
            Kind::Card { child } => self.children(&one(child), depth, scope),
            Kind::Button { child, label, .. } => {
                self.text(label.as_ref(), scope)?;
                self.children(&one(child), depth, scope)
            }
            Kind::Tabs { tabs } => tabs.iter().try_for_each(|tab| {
                self.text(tab.title.as_ref(), scope)?;
                self.step(&tab.child, depth + 1, scope)
            }),
            Kind::Modal { trigger, content } => [trigger, content]
                .into_iter()
                .flatten()
                .try_for_each(|child| self.step(child, depth + 1, scope)),
            Kind::Extension { component, props } => {
                self.extension(component, props, scope)?;
                extension_children(props)
                    .iter()
                    .try_for_each(|children| self.children(children, depth, scope))
            }
            _ => Ok(()),
        }
    }

    fn children(&mut self, list: &Children, depth: usize, scope: Scope<'_>) -> Result<(), Over> {
        let Some((path, template)) = list.template() else {
            return list
                .ids()
                .iter()
                .try_for_each(|child| self.step(child, depth + 1, scope));
        };
        let base = scope.resolve(path);
        let items = value::get(self.model, &base).and_then(Value::as_array);
        let count = items.map_or(0, Vec::len);
        // Each item is a component at least, so a long list needs no walk to be too long.
        Over::check("components", self.size.components + count, cap::COMPONENTS)?;
        (0..count).try_for_each(|index| {
            let item = format!("{base}/{index}");
            let scope = Scope {
                item: Some(&item),
                index: Some(index),
            };
            self.step(template, depth + 1, scope)
        })
    }

    /// Count components of one kind, each as heavy as so many texts.
    fn add(&mut self, components: usize, weight: f32) -> Result<(), Over> {
        self.size.components += components;
        self.work += components as f32 * weight * (1.0 + self.around);
        self.size.work = self.work as usize;
        Over::check("components", self.size.components, cap::COMPONENTS)?;
        Over::check("steps of layout", self.size.work, cap::LAYOUT)
    }

    /// What a person does writes to the pointer of a component, so its place has to be near.
    fn writes(&self, value: Option<&Dynamic>, scope: Scope<'_>) -> Result<(), Over> {
        match value {
            Some(Dynamic::Path(path)) => self.near(path, scope),
            _ => Ok(()),
        }
    }

    fn near(&self, path: &str, scope: Scope<'_>) -> Result<(), Over> {
        let gap = cap::gap(self.model, &scope.resolve(path));
        Over::check("empty places before a bound value", gap, cap::GAP)
    }

    /// A text that is laid out from its first letter to its last.
    fn text(&mut self, text: Option<&Dynamic>, scope: Scope<'_>) -> Result<(), Over> {
        let long = match text {
            None => 0,
            Some(Dynamic::Literal(value)) => letters(value),
            Some(Dynamic::Path(path)) => {
                value::get(self.model, &scope.resolve(path)).map_or(0, letters)
            }
            Some(Dynamic::Call(call)) => {
                let args = call.args.values();
                args.map(|arg| self.filled(arg, scope)).sum()
            }
        };
        self.whole(long)
    }

    fn whole(&mut self, long: usize) -> Result<(), Over> {
        self.size.text += long;
        Over::check("characters of text", self.size.text, cap::TEXT)
    }

    /// The letters of an argument of a function with every `${…}` filled in. They are counted and
    /// not made: a short template can name a long text many times.
    fn filled(&self, arg: &Dynamic, scope: Scope<'_>) -> usize {
        let Dynamic::Literal(Value::String(text)) = arg else {
            return match arg {
                Dynamic::Path(path) => match value::get(self.model, &scope.resolve(path)) {
                    Some(Value::String(text)) => self.template(text, scope),
                    held => held.map_or(0, letters),
                },
                Dynamic::Call(call) => call.args.values().map(|a| self.filled(a, scope)).sum(),
                Dynamic::Literal(value) => letters(value),
            };
        };
        self.template(text, scope)
    }

    fn template(&self, text: &str, scope: Scope<'_>) -> usize {
        let mut long = text.len();
        for part in text.split("${").skip(1) {
            let pointer = part.split('}').next().unwrap_or_default();
            // A pointer has few letters. Text after a `${` that nothing closes has many.
            if pointer.len() <= 1000 {
                let held = value::get(self.model, &scope.resolve(pointer.trim()));
                long += held.map_or(0, letters);
            }
            if long > cap::TEXT {
                break;
            }
        }
        long
    }

    fn extension(
        &mut self,
        name: &str,
        props: &Map<String, Value>,
        scope: Scope<'_>,
    ) -> Result<(), Over> {
        for raw in props.values() {
            self.calls(raw, scope)?;
            if let Some(path) = raw.get("path").and_then(Value::as_str) {
                self.near(path, scope)?;
            }
        }
        let held = |name: &str| {
            props
                .get(name)
                .map(|raw| data::resolve(raw, self.model, scope))
        };
        let list = |value: &Value| value.as_array().map_or(0, Vec::len);
        match name {
            "Table" => {
                let (rows, columns) = (held("rows"), held("columns"));
                let rows = rows.as_deref().unwrap_or(&Value::Null);
                self.rows("rows of a table", list(rows), cap::TABLE_ROWS)?;
                let columns = columns.as_deref().map_or(0, list);
                Over::check("columns of a table", columns, cap::TABLE_COLUMNS)?;
                self.cells(rows, 0)
            }
            "Tree" => {
                let nodes = held("nodes");
                let nodes = nodes.as_deref().unwrap_or(&Value::Null);
                let mut count = 0;
                items(nodes, 0, &mut count);
                self.rows("items of a tree", count, cap::TREE_ITEMS)?;
                self.cells(nodes, 0)
            }
            "Log" => {
                let lines = held("lines");
                let lines = lines.as_deref().unwrap_or(&Value::Null);
                self.rows("lines of a log", list(lines), cap::LOG_LINES)?;
                self.cells(lines, 0)
            }
            "Code" => {
                let text = held("text");
                let text = text.as_deref().and_then(Value::as_str).unwrap_or_default();
                Over::check("bytes of code", text.len(), cap::CODE_BYTES)?;
                let line = text.lines().map(str::len).max().unwrap_or(0);
                Over::check("characters in one line", line, cap::LINE)
            }
            "Diff" => {
                let text = held("text");
                let text = text.as_deref().and_then(Value::as_str).unwrap_or_default();
                Over::check("bytes of a diff", text.len(), cap::CODE_BYTES)?;
                self.rows("lines of a diff", text.lines().count(), cap::LOG_LINES)?;
                let line = text.lines().map(str::len).max().unwrap_or(0);
                Over::check("characters in one line", line, cap::LINE)
            }
            "Steps" | "Timeline" | "Meter" => {
                let items = held("items");
                let items = items.as_deref().unwrap_or(&Value::Null);
                let count = list(items);
                self.rows("items of a list", count, cap::TABLE_ROWS)?;
                self.cells(items, 0)?;
                // What scrolls by itself draws only what is on screen.
                let own = |name: &str| props.get(name).is_some_and(|v| !v.is_null() && v != false);
                let drawn = match name {
                    "Timeline" if own("height") || own("fill") => 0,
                    "Meter" => count.min(kit::PARTS),
                    _ => count.min(kit::DRAWN),
                };
                self.add(drawn, 3.0)?;
                self.rest(props, &["items"], scope)
            }
            "Callout" => {
                // Its words are laid out whole.
                let text = held("text");
                self.whole(text.as_deref().map_or(0, letters))?;
                self.rest(props, &["text"], scope)
            }
            "Chart" => {
                let kind = held("kind");
                let kind = kind.as_deref().and_then(Value::as_str).unwrap_or("line");
                let line = matches!(kind, "line" | "area");
                let series = held("series");
                let series = series.as_deref().unwrap_or(&Value::Null);
                let all = series.as_array().map(Vec::as_slice).unwrap_or_default();
                // One bare list of numbers is one series.
                let several = all.iter().any(Value::is_object);
                if several {
                    // Each part of a donut is a series of its own, and is a mark.
                    Over::check("series of a chart", all.len(), cap::CHART_SERIES)?;
                }
                let of = |one: &Value| one.get("values").map_or(1, |v| list(v).max(1));
                self.size.points += all.iter().map(of).sum::<usize>();
                let (what, most) = match line {
                    true => ("points of a chart", cap::CHART_POINTS),
                    false => ("marks of a chart", cap::CHART_MARKS),
                };
                Over::check(what, self.size.points, most)?;
                if let Some(labels) = held("labels") {
                    Over::check("labels of a chart", list(&labels), cap::CHART_POINTS)?;
                    self.cells(&labels, 0)?;
                }
                self.rest(props, &["series", "labels"], scope)
            }
            "KeyValue" => {
                self.add(held("items").as_deref().map_or(0, list), 5.0)?;
                self.rest(props, &[], scope)
            }
            "Select" | "Segmented" => {
                self.add(held("options").as_deref().map_or(0, list), 2.0)?;
                self.rest(props, &[], scope)
            }
            // The renderer has caps of its own for markup.
            "Svg" => Ok(()),
            _ => self.rest(props, &[], scope),
        }
    }

    fn rows(&mut self, what: &'static str, count: usize, cap: usize) -> Result<(), Over> {
        self.size.rows += count;
        Over::check(what, count, cap)
    }

    /// The other properties of a component: labels and short lists.
    fn rest(
        &mut self,
        props: &Map<String, Value>,
        but: &[&str],
        scope: Scope<'_>,
    ) -> Result<(), Over> {
        for (_, raw) in props
            .iter()
            .filter(|(name, _)| !but.contains(&name.as_str()))
        {
            let held = data::resolve(raw, self.model, scope);
            self.cells(&held, 2)?;
        }
        Ok(())
    }

    /// The function calls in a literal: they are measured before anything runs them.
    fn calls(&self, raw: &Value, scope: Scope<'_>) -> Result<(), Over> {
        match raw {
            Value::Object(map) if map.get("call").is_some_and(Value::is_string) => {
                let long = serde_json::from_value::<Dynamic>(raw.clone())
                    .map_or(0, |call| self.filled(&call, scope));
                Over::check("characters in one text", long, cap::TEXT)
            }
            Value::Object(map) => map.values().try_for_each(|v| self.calls(v, scope)),
            Value::Array(list) => list.iter().try_for_each(|v| self.calls(v, scope)),
            _ => Ok(()),
        }
    }

    /// Texts that are drawn when somebody scrolls to them, so only the longest one counts. `level`
    /// is 0 for the list of the rows, whose length has a cap of its own.
    fn cells(&mut self, value: &Value, level: usize) -> Result<(), Over> {
        self.values += 1;
        Over::check("values", self.values, cap::VALUES)?;
        match value {
            Value::String(text) => Over::check("characters in one text", text.len(), cap::LINE),
            Value::Array(list) => {
                if level > 1 {
                    let short = list.iter().all(|v| !v.is_object());
                    if short {
                        Over::check("values in one cell", list.len(), cap::CELL_VALUES)?;
                    }
                }
                list.iter().try_for_each(|v| self.cells(v, level + 1))
            }
            Value::Object(map) => map.values().try_for_each(|v| self.cells(v, level + 1)),
            _ => Ok(()),
        }
    }
}

/// What a component costs to draw, against a short text. What it holds has caps of its own.
fn weight(kind: &Kind) -> f32 {
    match kind {
        Kind::TextField { .. } | Kind::DateTimeInput { .. } | Kind::Slider { .. } => 5.0,
        Kind::Extension { component, .. } => match component.as_str() {
            "Table" | "Tree" | "Log" | "Code" | "Diff" | "Timeline" => 50.0,
            "Chart" | "Svg" => 20.0,
            "Stat" | "AgentCard" | "TaskCard" => 5.0,
            _ => 2.0,
        },
        _ => 1.0,
    }
}

/// What one row adds to the cost of each component in it. Measured: `scale wide:Row:14 100`.
const ROW: f32 = 1.0;

/// The items of a tree, open or not, because a person can open them all. Each level is a step of
/// recursion, and a message has 128 levels at most.
fn items(nodes: &Value, depth: usize, count: &mut usize) {
    if depth > 200 {
        return;
    }
    for node in nodes.as_array().into_iter().flatten() {
        *count += 1;
        if *count > cap::TREE_ITEMS {
            return;
        }
        if let Some(children) = node.get("children") {
            items(children, depth + 1, count);
        }
    }
}

fn letters(value: &Value) -> usize {
    match value {
        Value::Null => 0,
        Value::String(text) => text.len(),
        Value::Array(list) => list.iter().map(|v| letters(v) + 1).sum(),
        Value::Object(map) => map.iter().map(|(k, v)| k.len() + letters(v) + 4).sum(),
        _ => 8,
    }
}
