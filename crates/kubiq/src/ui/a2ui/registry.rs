//! The components Kubiq's own A2UI catalog adds, and how one is reached.
//!
//! **The basic catalog is an enum; everything else is a table.** A2UI's stated extension point
//! is the catalog — an application publishes the components an agent may use, and most production
//! applications are expected to publish one of their own. `crate::state::a2ui::Kind` carries the
//! eighteen of the basic catalog because they are a fixed list Kubiq did not choose; anything else
//! parses into `Kind::Extension` with its properties intact and is offered here by name.
//!
//! **Two sources of truth, held together by a test.** The drawing lives in Rust and the
//! declaration lives in `state/a2ui/kubiq-catalog.json`, because the second is what an agent would
//! be handed and the first is what an agent cannot be handed. `crates/kubiq/tests/a2ui.rs` asserts
//! they name the same components, which is the same discipline `just icons-check` keeps over the
//! icon registry. See `D114`.
//!
//! **An edition adds its own with [`register`]**, before the first window. Its components are looked
//! up after the table, so no edition changes what a name of the catalog draws.
//!
//! A name in none of them is drawn as a placeholder, which is what the protocol asks a renderer to
//! do with a component it does not implement.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::RwLock;

use gpui::{AnyElement, App, ElementId, SharedString, Window};
use serde_json::{Map, Value};

use crate::state::a2ui::{Children, Dynamic, Scope, data, value};

use super::tone::{Tone, tone};
use super::{Ctx, Flow, Redraw, chart, controls, display, layout, table, tree};

/// One extension component, and the way back to everything around it.
pub struct ExtCtx<'a> {
    /// The component's own id. Not unique in a template: [`ExtCtx::key`] is.
    pub id: &'a str,
    /// The scoped key: the id, and the template item it is drawn for.
    pub key: &'a str,
    /// Its properties, exactly as the payload wrote them. An extension validates its own.
    pub props: &'a Map<String, Value>,
    pub ctx: &'a Ctx<'a>,
    pub depth: u32,
    pub scope: Scope<'a>,
    /// Whether its place is a column that stretches it. A container then takes `w_full`, because a
    /// column inside a column with no width of its own doubles the time of the layout at each level.
    pub across: bool,
}

/// Hands one gesture to the host view, with what the component adds to the context.
pub type Emit = Rc<dyn Fn(Map<String, Value>, &mut Window, &mut App)>;

/// Keeps a value a reader chose: in the data model when the property is bound, or else in the
/// component.
pub type Hold = Rc<dyn Fn(Value, &mut Window, &mut App)>;

/// The values of one component that the payload did not bind, each beside the literal it replaced.
/// A new literal from a script therefore wins over an old click.
#[derive(Default)]
struct Kept(RefCell<HashMap<&'static str, (Value, Value)>>);

/// One child to draw: its id, and the template item it is for.
pub struct Child {
    pub id: String,
    item: Option<String>,
    index: Option<usize>,
}

impl<'a> ExtCtx<'a> {
    /// Draw a child by id — an extension may be a container like any other component.
    ///
    /// Draw the children before the box around them, and build the box in another function. Each
    /// level of a surface is a level of recursion, and a box takes much of the stack.
    pub fn child(&self, id: &str) -> AnyElement {
        super::node(self.ctx, id, self.depth + 1, self.scope, false)
    }

    /// Draw a child by id into a column that stretches its children ([`ExtCtx::across`]).
    pub fn child_across(&self, id: &str) -> AnyElement {
        super::node(self.ctx, id, self.depth + 1, self.scope, true)
    }

    /// The component that the property `child` names, drawn into a column that stretches.
    pub(super) fn only_child(&self) -> Option<AnyElement> {
        let child = self.props.get("child").and_then(Value::as_str)?;
        Some(self.child_across(child))
    }

    /// The children of a property: a list of ids, or a template over a list of the model.
    ///
    /// Use the names `child`, `children` and `actions`. The walk that gives inputs their buffers
    /// knows only those ([`crate::state::a2ui::extension_children`]).
    pub fn children(&self, prop: &str) -> Vec<Child> {
        let read = self
            .props
            .get(prop)
            .and_then(|raw| serde_json::from_value::<Children>(raw.clone()).ok());
        let Some(children) = read else {
            return Vec::new();
        };
        match children.template() {
            Some((path, template)) => {
                let base = self.scope.resolve(path);
                let count = value::get(self.ctx.model, &base)
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                (0..count)
                    .map(|index| Child {
                        id: template.to_string(),
                        item: Some(format!("{base}/{index}")),
                        index: Some(index),
                    })
                    .collect()
            }
            None => children
                .ids()
                .iter()
                .map(|id| Child {
                    id: id.clone(),
                    item: self.scope.item.map(str::to_string),
                    index: self.scope.index,
                })
                .collect(),
        }
    }

    /// Draw one of [`ExtCtx::children`], with the share its `weight` asks for. A column here
    /// stretches its children.
    pub(crate) fn place(&self, child: &Child, flow: Flow) -> AnyElement {
        let across = matches!(flow, Flow::Column { .. });
        super::placed(
            self.ctx,
            &child.id,
            self.depth + 1,
            child.scope(),
            flow,
            across,
        )
    }

    /// Whether this component takes all the height its place has: its root is then a `flex_1` with
    /// no least height, and it scrolls inside.
    pub fn fills(&self) -> bool {
        self.ctx.fills_at(self.id)
    }

    /// A property as the binding runtime reads it: a literal, a pointer, or a function call.
    pub fn dynamic(&self, key: &str) -> Option<Dynamic> {
        let value = self.props.get(key)?;
        serde_json::from_value(value.clone()).ok()
    }

    /// A property as JSON, with every binding in it resolved. What a pointer finds is borrowed, so
    /// a long list costs nothing to read. A property that is not there is null.
    pub fn value(&self, key: &str) -> Cow<'a, Value> {
        match self.props.get(key) {
            Some(raw) => data::resolve(raw, self.ctx.model, self.scope),
            None => Cow::Owned(Value::Null),
        }
    }

    /// A property, resolved to what it says.
    pub fn text(&self, key: &str) -> String {
        data::text(&self.value(key))
    }

    pub fn number(&self, key: &str) -> Option<f64> {
        data::number(&self.value(key))
    }

    /// A flag. Only `true` is true.
    pub fn flag(&self, key: &str) -> bool {
        self.value(key).as_bool() == Some(true)
    }

    /// The tone a property names ([`super::tone`]).
    pub fn tone(&self, key: &str) -> Tone {
        tone(&self.text(key))
    }

    /// The `height` of the component in pixels of the UI scale, when it has one.
    pub fn height(&self) -> Option<f32> {
        self.number("height")
            .filter(|height| *height > 0.0)
            .map(|height| crate::theme::scaled((height as f32).min(4000.0)))
    }

    /// An element id that no other component of the surface has.
    pub fn eid(&self, part: impl std::fmt::Display) -> ElementId {
        crate::ui::eid2("a2ui", self.key, part)
    }

    /// The callback of an `on…` property, or `None` when the payload has no action there.
    pub fn event(&self, prop: &'static str) -> Option<Emit> {
        self.props.get(prop).filter(|action| !action.is_null())?;
        let on_event = self.ctx.hooks.on_event.clone();
        let key = SharedString::from(self.key.to_string());
        Some(Rc::new(move |extra, window, cx| {
            on_event(key.clone(), prop.into(), extra, window, cx)
        }))
    }

    /// Ask for another frame, after a change of what the component remembers.
    pub fn redraw(&self) -> Redraw {
        self.ctx.hooks.redraw.clone()
    }

    /// What this component remembers between frames, as a `T` of its own.
    pub fn remembered<T: Default + 'static>(&self) -> Rc<T> {
        self.ctx.transient.of::<T>(self.key)
    }

    /// The pointer a property is bound to, as an absolute one.
    fn target(&self, prop: &str) -> Option<String> {
        self.dynamic(prop)?.write_target(self.scope)
    }

    /// The value a reader can change: the model's when the property is bound, or else what the
    /// reader chose last, or else the literal.
    pub fn held(&self, prop: &'static str) -> Cow<'a, Value> {
        let given = self.value(prop);
        if self.target(prop).is_some() {
            return given;
        }
        let kept = self.remembered::<Kept>();
        let kept = kept.0.borrow();
        match kept.get(prop) {
            Some((literal, chosen)) if *literal == *given => Cow::Owned(chosen.clone()),
            _ => given,
        }
    }

    /// The callback that writes what [`ExtCtx::held`] reads.
    pub fn hold(&self, prop: &'static str) -> Hold {
        if let Some(path) = self.target(prop) {
            let on_value = self.ctx.hooks.on_value.clone();
            let path = SharedString::from(path);
            return Rc::new(move |value, window, cx| on_value(path.clone(), value, window, cx));
        }
        let kept = self.remembered::<Kept>();
        let literal = self.value(prop).into_owned();
        let redraw = self.redraw();
        Rc::new(move |value, window, cx| {
            kept.0.borrow_mut().insert(prop, (literal.clone(), value));
            redraw(window, cx);
        })
    }
}

impl Child {
    pub fn scope(&self) -> Scope<'_> {
        Scope {
            item: self.item.as_deref(),
            index: self.index,
        }
    }
}

/// How an extension component is drawn.
pub type Draw = fn(&ExtCtx) -> AnyElement;

/// Every component Kubiq's catalog adds.
///
/// A table rather than a trait: a function pointer is the whole of what a drawing function is.
pub const REGISTRY: &[(&str, Draw)] = &[
    ("Badge", display::badge),
    ("Cell", layout::cell),
    ("Chart", chart::draw),
    ("Code", display::code),
    ("Empty", layout::empty),
    ("Grid", layout::grid),
    ("IconButton", controls::icon_button),
    ("KeyValue", display::key_value),
    ("Log", display::log),
    ("Panel", layout::panel),
    ("Progress", display::progress),
    ("Scroll", layout::scroll),
    ("Segmented", controls::segmented),
    ("Select", controls::select),
    ("Spacer", layout::spacer),
    ("Split", layout::split),
    ("Stat", display::stat),
    ("Status", display::status),
    ("SurfaceView", layout::surface),
    ("Svg", super::svg::draw),
    ("Table", table::draw),
    ("Toolbar", layout::toolbar),
    ("Tree", tree::draw),
];

/// The components editions added, in the order they came.
static ADDED: RwLock<Vec<(&'static str, Draw)>> = RwLock::new(Vec::new());

/// Add the components of an edition. Call it before the first window.
///
/// A name that is taken keeps its first drawing, a name of the catalog always. That is a mistake of
/// the edition, so it is logged and not fatal.
pub fn register(components: &'static [(&'static str, Draw)]) {
    for (name, draw) in components {
        if lookup(name).is_some() {
            tracing::warn!("an A2UI component named `{name}` is already registered");
            continue;
        }
        if let Ok(mut added) = ADDED.write() {
            added.push((name, *draw));
        }
    }
}

/// The drawing function for a component name, where this build has one.
pub fn lookup(name: &str) -> Option<Draw> {
    let find = |table: &[(&'static str, Draw)]| {
        table
            .iter()
            .find(|(registered, _)| *registered == name)
            .map(|(_, draw)| *draw)
    };
    find(REGISTRY).or_else(|| find(&ADDED.read().ok()?))
}

/// Every name Kubiq's catalog claims, for the test that holds it to the catalog document. The
/// names an edition added are not in that document, and not here.
pub fn names() -> impl Iterator<Item = &'static str> {
    REGISTRY.iter().map(|(name, _)| *name)
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::Hooks;
    use super::*;
    use crate::state::a2ui::live::Live;
    use crate::state::a2ui::transient::Memo;
    use crate::state::a2ui::{Kind, Scope};
    use serde_json::json;

    /// Draw a component before and after a change of the model that it does not show, and after one
    /// of each value that it does. What it prepared, a `T`, stays over the first and is made again
    /// for the others.
    pub(in crate::ui::a2ui) fn prepares_once<T: 'static>(
        component: Value,
        model: Value,
        changes: &[(&str, Value)],
    ) {
        let mut component = component;
        component["id"] = json!("root");
        let mut live = Live::default();
        live.apply(
            &json!({"createSurface": {"surfaceId": "s1", "components": [component],
            "dataModel": model}}),
        )
        .expect("made");
        let drawn = |live: &Live| -> Rc<T> {
            let ctx = Ctx::new(live, Hooks::none()).expect("a surface");
            let Kind::Extension { component, props } = &ctx.surface.by_id["root"].kind else {
                panic!("not an extension");
            };
            let ext = ExtCtx {
                id: "root",
                key: "root@",
                props,
                ctx: &ctx,
                depth: 0,
                scope: Scope::default(),
                across: false,
            };
            lookup(component).expect("registered")(&ext);
            let memo = ext.remembered::<Memo<T>>();
            memo.get(ctx.revision, || panic!("the draw prepared nothing"))
        };
        let mut change = |path: &str, value: &Value| {
            let before = drawn(&live);
            live.apply(&json!({"updateDataModel": {"path": path, "value": value}}))
                .expect("applied");
            Rc::ptr_eq(&before, &drawn(&live))
        };
        assert!(change("/clock", &json!(1)), "a value that it does not show");
        for (path, value) in changes {
            assert!(!change(path, value), "{path}");
        }
    }
}
