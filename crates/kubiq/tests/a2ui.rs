//! The A2UI renderer's half of a protocol Kubiq does not own.
//!
//! Everything here runs with no window. That is not an accident of what was easy to test: the
//! parse, the pointers, the function library, the template arithmetic, the action envelope and the
//! SVG sanitizer are all in `state/`, precisely so that what a surface *means* can be asserted
//! without drawing one. The module-level tests inside `state/a2ui/{value,eval,svg,path}.rs` cover
//! each piece on its own; what is here is the seams between them, and the fixtures the page ships.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use gpui::{AppContext as _, Context, Entity, TestAppContext, Window, WindowHandle};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::state::WindowRegistry;
use kubiq::state::a2ui::transient::{Memo, Transient};
use kubiq::state::a2ui::{self, BASIC, Kind, Scope, action, chart, data, eval, live, value};
use kubiq::ui::a2ui::registry;
use kubiq_proto::bus;
use serde_json::{Value, json};

/// Every example the picker offers parses, and between them they use every component this build
/// claims to draw — the eighteen of the basic catalog, and everything Kubiq's own catalog adds.
///
/// A registered component with no example fails the same way an uncovered basic one does, because
/// a component nobody ever draws is a component nobody notices breaking.
#[test]
fn every_example_parses_and_covers_both_catalogs() {
    let mut basic = BTreeSet::new();
    let mut extensions = BTreeSet::new();

    for example in a2ui::EXAMPLES {
        let parsed = a2ui::parse(example.source)
            .unwrap_or_else(|e| panic!("{} failed to parse: {e}", example.name));
        assert!(
            parsed.surface.get(&parsed.surface.root).is_some(),
            "{}",
            example.name
        );
        for component in parsed.surface.by_id.values() {
            match &component.kind {
                Kind::Extension {
                    component: name, ..
                } => {
                    assert!(
                        registry::lookup(name).is_some(),
                        "{}: `{name}` is in neither catalog",
                        example.name
                    );
                    extensions.insert(name.clone());
                }
                kind => {
                    basic.insert(kind.tag().to_string());
                }
            }
        }
    }

    assert_eq!(
        basic,
        BASIC.iter().map(|name| name.to_string()).collect(),
        "the basic catalog is not covered"
    );
    assert_eq!(
        extensions,
        registry::names().map(String::from).collect(),
        "Kubiq's own catalog is not covered"
    );
}

/// The drawing registry and the catalog document name the same components.
///
/// Two sources of truth, because only one of them can be handed to an agent and only the other can
/// draw anything. This is what keeps them from drifting — the same discipline `just icons-check`
/// keeps over the icon set.
#[test]
fn the_registry_and_the_catalog_name_the_same_components() {
    let catalog: Value =
        serde_json::from_str(a2ui::KUBIQ_CATALOG).expect("the Kubiq catalog is valid JSON");

    let declared: BTreeSet<String> = catalog["components"]
        .as_object()
        .expect("the catalog declares components")
        .keys()
        .cloned()
        .collect();
    let drawn: BTreeSet<String> = registry::names().map(String::from).collect();
    assert_eq!(declared, drawn);

    for name in &declared {
        // The specification requires UAX #31 identifiers; the ASCII slice of it is what a catalog
        // written here will ever use, and is not worth a Unicode property table to check.
        assert!(
            name.chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
            "`{name}` is not a usable catalog identifier"
        );
        assert_ne!(name, "Surface", "`Surface` is reserved by the protocol");
    }
}

/// A payload that says nothing usable says so, rather than drawing nothing without a reason.
#[test]
fn a_broken_payload_is_an_error_not_a_panic() {
    assert!(a2ui::parse("{").is_err());
    assert!(a2ui::parse(r#"{"createSurface":{"components":[]}}"#).is_err());
    assert!(
        a2ui::parse(r#"{"createSurface":{"components":[{"id":"x","component":"Text"}]}}"#).is_err()
    );
}

/// A payload may name a child it does not carry, or point two components at each other. Neither is
/// a parse error — the graph is only discovered by walking it — so the walk is what has to survive
/// them, and `MAX_DEPTH` is what makes that true without a visited set.
#[test]
fn a_cycle_and_a_missing_child_are_both_walkable() {
    let cyclic = r#"{"createSurface":{"components":[
        {"id":"root","component":"Column","children":["loop"]},
        {"id":"loop","component":"Column","children":["root"]}]}}"#;
    let parsed = a2ui::parse(cyclic).expect("a cycle is a valid payload");

    // The shared walk is the renderer's own, so surviving a cycle here is surviving one on screen.
    let mut seen = 0usize;
    a2ui::walk(&parsed, &mut |_, _| seen += 1);
    assert!(seen > 0 && seen <= a2ui::MAX_DEPTH as usize + 2);

    let dangling = r#"{"createSurface":{"components":[
        {"id":"root","component":"Card","child":"gone"}]}}"#;
    let parsed = a2ui::parse(dangling).expect("a dangling id is a valid payload");
    assert!(parsed.surface.get("gone").is_none());
}

/// A bound property keeps the pointer it named, which is what an input writes back through and
/// what the page draws under one.
#[test]
fn a_bound_property_keeps_its_pointer() {
    let bound = r#"{"createSurface":{"components":[
        {"id":"root","component":"Text","text":{"path":"/user/name"}}],
        "dataModel":{"user":{"name":"Ada"}}}}"#;
    let parsed = a2ui::parse(bound).unwrap();
    let Kind::Text { text, .. } = &parsed.surface.get("root").unwrap().kind else {
        panic!("not a Text");
    };
    let text = text.as_ref().expect("Text carries its property");
    assert_eq!(text.path(), Some("/user/name"));
    // And now it resolves, which is the whole difference this change makes.
    assert_eq!(
        text.as_display_string(&parsed.model, Scope::default()),
        "Ada"
    );
}

/// A function call is not a literal.
///
/// The regression this names is real and was shipping: the old `#[serde(untagged)]` property swallowed
/// `{"call": …}` into its catch-all arm and drew it as an empty string, so every `formatString` in
/// a payload rendered as nothing at all.
#[test]
fn a_function_call_is_not_swallowed() {
    let payload = r#"{"createSurface":{"components":[
        {"id":"root","component":"Text",
         "text":{"call":"formatString","args":{"value":"Hello ${/who}"}}}],
        "dataModel":{"who":"world"}}}"#;
    let parsed = a2ui::parse(payload).unwrap();
    let Kind::Text { text, .. } = &parsed.surface.get("root").unwrap().kind else {
        panic!("not a Text");
    };
    assert_eq!(
        text.as_ref()
            .unwrap()
            .as_display_string(&parsed.model, Scope::default()),
        "Hello world"
    );
}

/// A template is one component drawn once per item, and an input inside it writes to *that item's*
/// pointer.
///
/// This is the arithmetic everything two-way depends on: a field bound to the relative `qty` in a
/// row over `/items` must write `/items/2/qty` and not `/qty`, and two repeats of one component
/// must not share a buffer.
#[test]
fn a_template_expands_to_absolute_write_paths() {
    let parsed = a2ui::parse(
        a2ui::EXAMPLES
            .iter()
            .find(|example| example.name == "Bindings and actions")
            .expect("the bindings example is registered")
            .source,
    )
    .expect("the bindings example parses");

    let slots = live::input_slots(&parsed);
    let qty: Vec<&live::Slot> = slots
        .iter()
        .filter(|slot| slot.component == "item_qty")
        .collect();
    assert_eq!(qty.len(), 3, "one per item in /items");
    assert_eq!(qty[0].path, "/items/0/qty");
    assert_eq!(qty[2].path, "/items/2/qty");
    assert_eq!(qty[2].seed, "5");

    let keys: BTreeSet<&String> = slots.iter().map(|slot| &slot.key).collect();
    assert_eq!(keys.len(), slots.len(), "two repeats share a key");

    // A template whose pointer finds nothing repeats nothing, rather than drawing one of it.
    let empty = r#"{"createSurface":{"components":[
        {"id":"root","component":"List","children":{"path":"/nope","componentId":"tpl"}},
        {"id":"tpl","component":"TextField","value":{"path":"x"}}]}}"#;
    let parsed = a2ui::parse(empty).unwrap();
    assert!(live::input_slots(&parsed).is_empty());
}

/// A relative path outside a template is read from the root, and a pointer that finds nothing is
/// an empty string rather than a failure.
#[test]
fn loose_paths_degrade_rather_than_fail() {
    assert_eq!(Scope::default().resolve("who"), "/who");
    let model = json!({"who": "world"});
    let bare: eval::Dynamic = serde_json::from_value(json!({"path": "who"})).unwrap();
    assert_eq!(bare.as_display_string(&model, Scope::default()), "world");

    let missing: eval::Dynamic = serde_json::from_value(json!({"path": "/nowhere"})).unwrap();
    assert_eq!(missing.as_display_string(&model, Scope::default()), "");
}

/// A fired event carries what the protocol requires, with its context resolved through the model —
/// and the model itself only when the surface asked for it.
#[test]
fn an_action_envelope_carries_the_required_keys() {
    let parsed = a2ui::parse(
        a2ui::EXAMPLES
            .iter()
            .find(|example| example.name == "Bindings and actions")
            .unwrap()
            .source,
    )
    .unwrap();

    let Some(action::Action::Event(event)) = parsed
        .surface
        .get("submitBtn")
        .and_then(|button| button.kind.button_action())
    else {
        panic!("submitBtn carries an event");
    };

    let envelope = action::envelope(
        &parsed.surface_id,
        "submitBtn",
        event,
        &parsed.model,
        Scope::default(),
        "2026-09-12T10:00:00Z",
        parsed.send_data_model,
    );

    assert_eq!(envelope["version"], "v1.0");
    let fired = &envelope["action"];
    assert_eq!(fired["name"], "submitOrder");
    assert_eq!(fired["surfaceId"], parsed.surface_id.as_str());
    assert_eq!(fired["sourceComponentId"], "submitBtn");
    assert_eq!(fired["timestamp"], "2026-09-12T10:00:00Z");
    // A literal stays itself; a binding arrives as the value behind it, never as the pointer.
    assert_eq!(fired["context"]["source"], "bindings_demo");
    assert_eq!(fired["context"]["email"], "jane@example.com");
    assert_eq!(fired["userMessage"], "Submit my order");
    assert!(
        envelope.get("dataModel").is_some(),
        "this surface set sendDataModel"
    );

    let quiet = action::envelope(
        "s",
        "b",
        event,
        &parsed.model,
        Scope::default(),
        "2026-09-12T10:00:00Z",
        false,
    );
    assert!(quiet.get("dataModel").is_none());
}

/// A failing check blocks the action, and filling the value in unblocks it.
///
/// The rules live on the inputs and the consequence shows on the button, which is the catalog's own
/// arrangement — so this asks the surface, not the button.
#[test]
fn a_failing_check_blocks_the_action() {
    let mut parsed = a2ui::parse(
        a2ui::EXAMPLES
            .iter()
            .find(|example| example.name == "Checkable inputs")
            .unwrap()
            .source,
    )
    .unwrap();

    let failing: BTreeSet<String> = action::blocking_checks(&parsed)
        .into_iter()
        .map(|(key, _)| key)
        .collect();
    assert!(
        failing.iter().any(|key| key.starts_with("tf1@")),
        "an empty email fails its required check: {failing:?}"
    );

    // Every message is a sentence somebody wrote, not a type name.
    for (_, message) in action::blocking_checks(&parsed) {
        assert!(!message.is_empty());
    }

    value::set(
        &mut parsed.model,
        "/formData/email",
        Value::String("ada@example.com".into()),
    )
    .unwrap();
    let after: BTreeSet<String> = action::blocking_checks(&parsed)
        .into_iter()
        .map(|(key, _)| key)
        .collect();
    assert!(
        !after.iter().any(|key| key.starts_with("tf1@")),
        "a filled email still fails: {after:?}"
    );
}

/// A click writes where the payload said, and everything bound to that pointer sees it.
#[test]
fn a_write_reaches_every_reader_of_its_pointer() {
    let mut model = json!({});
    value::set(
        &mut model,
        "/form/email",
        Value::String("ada@lovelace".into()),
    )
    .unwrap();
    assert_eq!(
        value::get(&model, "/form/email").and_then(Value::as_str),
        Some("ada@lovelace")
    );

    let bound: eval::Dynamic = serde_json::from_value(json!({"path": "/form/email"})).unwrap();
    assert_eq!(
        bound.as_display_string(&model, Scope::default()),
        "ada@lovelace"
    );
    assert_eq!(
        bound.write_target(Scope::default()).as_deref(),
        Some("/form/email")
    );
    // A literal has nowhere to write, which is how the renderer tells a live field from a dead one.
    let literal: eval::Dynamic = serde_json::from_value(json!("fixed")).unwrap();
    assert!(literal.write_target(Scope::default()).is_none());
}

/// A component from no catalog keeps its properties rather than being thrown away, which is what
/// makes an extension possible at all.
#[test]
fn an_unknown_component_keeps_its_properties() {
    let payload = r#"{"createSurface":{"components":[
        {"id":"root","component":"Sparkline","points":[1,2,3],"weight":2}]}}"#;
    let parsed = a2ui::parse(payload).unwrap();
    let component = parsed.surface.get("root").unwrap();
    let Kind::Extension {
        component: name,
        props,
    } = &component.kind
    else {
        panic!("not an extension");
    };
    assert_eq!(name, "Sparkline");
    assert_eq!(props["points"], json!([1, 2, 3]));
    assert_eq!(component.weight, Some(2.0));
    assert!(registry::lookup("Sparkline").is_none());
}

/// Markup that reaches outside itself is refused, and the refusal says what it refused.
///
/// The sanitizer's own tests cover each construct; this is the seam — that the component's payload
/// path reaches it at all, and that a clean picture still gets through.
#[test]
fn the_svg_component_refuses_markup_that_reaches_outside_itself() {
    use kubiq::state::a2ui::svg;

    let clean = svg::sanitize(
        r#"<svg viewBox="0 0 24 12"><path d="M0 12 L24 0" stroke="currentColor"/></svg>"#,
    )
    .expect("a self-contained picture is drawn");
    assert_eq!((clean.width, clean.height), (24.0, 12.0));

    for markup in [
        r#"<svg viewBox="0 0 10 10"><script>alert(1)</script></svg>"#,
        r#"<svg viewBox="0 0 10 10"><image href="http://x/y.png"/></svg>"#,
        r##"<svg viewBox="0 0 10 10"><use href="#a"/></svg>"##,
        r#"<svg viewBox="0 0 10 10"><rect onclick="x()"/></svg>"#,
        r#"<!DOCTYPE svg><svg viewBox="0 0 10 10"><rect/></svg>"#,
        r#"<svg viewBox="0 0 10 10"><rect fill="url(http://x/y)"/></svg>"#,
        r#"<svg><rect/></svg>"#,
        // Casing is not a way past an allow-list, and that is the property rather than a case
        // table: SVG is XML, so names are case-sensitive, and anything that is not exactly a
        // permitted name is refused for being unknown rather than for being dangerous.
        r#"<svg viewBox="0 0 10 10"><SCRIPT>alert(1)</SCRIPT></svg>"#,
        r#"<svg viewBox="0 0 10 10"><rect ONCLICK="x()"/></svg>"#,
    ] {
        let refused = svg::sanitize(markup);
        assert!(refused.is_err(), "not refused: {markup}");
        assert!(
            !refused.unwrap_err().is_empty(),
            "refused without saying why: {markup}"
        );
    }

    // The refusal the Kubiq catalog example ships on purpose, so a reader sees one.
    let demo = a2ui::EXAMPLES
        .iter()
        .find(|example| example.name == "Kubiq catalog")
        .unwrap();
    assert!(
        demo.source.contains("<script>"),
        "the catalog example no longer carries the payload it exists to refuse"
    );
}

/// Every `svgPath` glyph the fixtures ship actually parses into something paintable.
///
/// The basic catalog lets an `Icon`'s name be a path string instead of one of its 59 names, and
/// that route is painted rather than rasterised — so a path the parser chokes on is a glyph that
/// silently does not draw. The fixtures are the only place this build has real ones.
#[test]
fn every_shipped_svg_path_parses() {
    use kubiq::state::a2ui::path;

    let mut found = 0;
    for example in a2ui::EXAMPLES {
        let parsed = a2ui::parse(example.source).unwrap();
        for component in parsed.surface.by_id.values() {
            let Kind::Icon {
                name: Some(name), ..
            } = &component.kind
            else {
                continue;
            };
            let Some(d) = name
                .eval(&parsed.model, Scope::default())
                .get("svgPath")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                continue;
            };
            let segments = path::parse(&d)
                .unwrap_or_else(|e| panic!("{}: {} — {e}", example.name, component.id));
            assert!(
                !segments.is_empty(),
                "{}: {} parsed to nothing",
                example.name,
                component.id
            );
            found += 1;
        }
    }
    assert!(found >= 2, "the fixtures stopped exercising svgPath");
}

// ── the four messages ───────────────────────────────────────────────

/// A surface with one of each thing an update has to be careful about.
fn small() -> live::Live {
    let mut live = live::Live::default();
    live.apply(&json!({"version": "v1.0", "createSurface": {
        "surfaceId": "s1",
        "components": [
            {"id": "root", "component": "Column", "children": ["name", "table", "go"]},
            {"id": "name", "component": "TextField", "value": {"path": "/name"}},
            {"id": "table", "component": "Table", "rowKey": "id", "rows": {"path": "/rows"},
             "onRow": {"event": {"name": "open", "context": {"from": {"path": "/name"}, "key": "mine"}}}},
            {"id": "go", "component": "Button", "label": "Go",
             "onClick": {"event": {"name": "go"}}},
        ],
        "dataModel": {"name": "Ada", "rows": [{"id": "a"}, {"id": "b"}]},
    }}))
    .expect("the surface is made");
    live
}

/// Each message does its own part, and leaves the rest of the surface where it was.
#[test]
fn the_messages_change_a_surface_in_place() {
    let mut live = small();
    let first = live.revision();

    let done = live
        .apply(&json!({"updateDataModel": {"surfaceId": "s1", "path": "/name", "value": "Bo"}}));
    assert_eq!(done, Ok(live::Change::Model));
    assert_eq!(live.get("/name"), Some(&json!("Bo")));
    assert_eq!(live.get("/rows/1/id"), Some(&json!("b")));
    assert!(live.revision() > first, "what is derived is computed again");

    let done = live.apply(&json!({"updateComponents": {"surfaceId": "s1",
        "components": [{"id": "root", "component": "Row", "gap": 4, "children": ["name"]}],
        "removed": ["go"]}}));
    assert_eq!(done, Ok(live::Change::Components));
    let surface = live.surface.as_ref().unwrap();
    assert!(matches!(
        surface.get("root").unwrap().kind,
        Kind::Row { gap: Some(4.0), .. }
    ));
    assert!(surface.get("go").is_none(), "a removed component is gone");
    assert!(
        surface.get("table").is_some(),
        "a component not named stays"
    );
    assert_eq!(live.get("/name"), Some(&json!("Bo")), "the model stays");

    let done = live.apply(&json!({"deleteSurface": {"surfaceId": "s1"}}));
    assert_eq!(done, Ok(live::Change::Deleted));
    assert!(live.surface.is_none());
}

/// A message that cannot be applied changes nothing, and says why.
#[test]
fn a_refused_message_changes_nothing() {
    let mut live = small();
    let revision = live.revision();
    for message in [
        json!({"updateDataModel": {"surfaceId": "other", "path": "/name", "value": "Bo"}}),
        // The first component is good. It must not land without the second one.
        json!({"updateComponents": {"surfaceId": "s1", "removed": ["go"], "components": [
            {"id": "name", "component": "Text", "text": "gone"},
            {"id": "bad"}]}}),
        json!({"updateComponents": {"surfaceId": "s1", "components": "root"}}),
        json!({"somethingElse": {}}),
    ] {
        let refused = live.apply(&message).expect_err("refused");
        assert!(!refused.is_empty());
        assert_eq!(live.revision(), revision, "{message}");
        assert_eq!(live.get("/name"), Some(&json!("Ada")));
        let surface = live.surface.as_ref().unwrap();
        assert!(surface.get("go").is_some());
        assert!(matches!(
            surface.get("name").unwrap().kind,
            Kind::TextField { .. }
        ));
    }
}

/// A row that was clicked sends the author's context and what the table adds, the author first.
/// A pointer that asks for too much is refused, the author hears why, and the model stays.
#[test]
fn a_pointer_that_would_fill_the_memory_is_refused() {
    let mut live = small();
    let (model, revision) = (live.model.clone(), live.revision());
    let refused = live
        .apply(&json!({"updateDataModel": {"path": "/rows/4000000000/name", "value": 1}}))
        .unwrap_err();
    assert!(refused.contains("/rows/4000000000/name"), "{refused}");
    live.set("/rows/4000000000", json!(1));
    assert_eq!((&live.model, live.revision()), (&model, revision));
    assert!(live.log[0].contains("empty places"), "{:?}", live.log);
}

#[test]
fn an_extension_event_adds_to_the_authors_context() {
    let mut live = small();
    let extra = json!({"key": "a", "index": 0, "row": {"id": "a"}});
    let extra = extra.as_object().unwrap().clone();
    let fired = live.fire("table@", "onRow", extra, "2026-01-01T00:00:00Z");
    let Some(action::Fired::Event(sent)) = fired else {
        panic!("the row sent an event");
    };
    assert_eq!((sent.name.as_str(), sent.prop.as_str()), ("open", "onRow"));
    assert_eq!(sent.component_id, "table");
    assert_eq!(sent.context["from"], "Ada", "a binding is resolved");
    assert_eq!(sent.context["key"], "mine", "the author's key wins");
    assert_eq!(sent.context["row"]["id"], "a");
    assert_eq!(sent.envelope["action"]["context"]["index"], 0);

    assert!(
        live.fire("table@", "onSort", Default::default(), "t")
            .is_none(),
        "a property with no action sends nothing"
    );
    // `onClick` is the alias of `action` on a button.
    let fired = live.fire("go@", "action", Default::default(), "t");
    assert!(matches!(fired, Some(action::Fired::Event(sent)) if sent.name == "go"));
}

/// A `Button` takes its event under either name, and a program that declares every component by a
/// dotted id and leaves the context empty is understood.
#[test]
fn a_button_takes_its_event_under_either_name() {
    let mut live = live::Live::default();
    let event = |name: &str| json!({"event": {"name": name, "context": {}}});
    live.apply(
        &json!({"version": "v1.0", "createSurface": {"surfaceId": "s1", "components": [
            {"id": "root", "component": "Row", "children": ["root.0", "root.1", "root.2"]},
            {"id": "root.0", "component": "Button", "label": "A", "onClick": event("mine")},
            {"id": "root.1", "component": "Button", "label": "B", "action": event("basic")},
            {"id": "root.2", "component": "IconButton", "icon": "plus", "label": "C",
             "onClick": event("icon")},
        ]}}),
    )
    .expect("the surface is made");
    for (key, prop, name) in [
        ("root.0@", "action", "mine"),
        ("root.0@", "onClick", "mine"),
        ("root.1@", "action", "basic"),
        ("root.2@", "onClick", "icon"),
    ] {
        let fired = live.fire(key, prop, Default::default(), "t");
        assert!(
            matches!(&fired, Some(action::Fired::Event(sent)) if sent.name == name),
            "{key} {prop}: {fired:?}"
        );
    }
}

/// The state of a control lives as long as its surface, and a derived value as long as a revision.
#[test]
fn interface_state_is_kept_by_key_and_type() {
    let store = Transient::default();
    store.of::<std::cell::Cell<u8>>("a@").set(3);
    assert_eq!(store.of::<std::cell::Cell<u8>>("a@").get(), 3);
    assert_eq!(store.of::<std::cell::Cell<u8>>("b@").get(), 0);
    store.retain(|key| key == "b@");
    assert_eq!(store.of::<std::cell::Cell<u8>>("a@").get(), 0);

    let memo = Memo::default();
    let made = std::cell::Cell::new(0);
    let make = || made.replace(made.get() + 1);
    memo.get(1, make);
    memo.get(1, make);
    assert_eq!(made.get(), 1);
    memo.get(2, make);
    assert_eq!(made.get(), 2);

    // What knows what it was made from stays when that is still there.
    memo.get_from(3, |_| true, make);
    assert_eq!(made.get(), 2);
    memo.get_from(3, |_| panic!("the revision did not move"), make);
    memo.get_from(4, |_| false, make);
    assert_eq!(made.get(), 3);
    memo.forget();
    memo.get_from(4, |_| true, make);
    assert_eq!(made.get(), 4);
}

// ── tables, trees and grids ─────────────────────────────────────────

#[test]
fn rows_sort_as_a_reader_expects() {
    let rows = [
        json!({"n": "web-10", "v": 2}),
        json!({"n": "web-2", "v": 10}),
        json!({"n": "", "v": null}),
        json!({"n": "Api", "v": 2}),
    ];
    assert_eq!(data::sort_rows(&rows, None), [0, 1, 2, 3]);
    assert_eq!(data::sort_rows(&rows, Some(("n", false))), [3, 1, 0, 2]);
    // Blank is last in both directions, and equal rows keep their order.
    assert_eq!(data::sort_rows(&rows, Some(("n", true))), [0, 1, 3, 2]);
    assert_eq!(data::sort_rows(&rows, Some(("v", false))), [0, 3, 1, 2]);
    assert_eq!(data::sort_rows(&rows, Some(("gone", true))), [0, 1, 2, 3]);

    let mut now = Value::Null;
    let mut seen = Vec::new();
    for _ in 0..3 {
        let held = data::read_sort(&now);
        now = data::next_sort(held.as_ref().map(|(key, desc)| (key.as_str(), *desc)), "n");
        seen.push(now.clone());
    }
    assert_eq!(
        seen,
        [
            json!({"key": "n", "desc": false}),
            json!({"key": "n", "desc": true}),
            Value::Null
        ]
    );
}

#[test]
fn a_tree_shows_what_is_expanded() {
    let nodes = json!([
        {"id": "a", "children": [{"id": "b", "children": [{"id": "c"}]}, {"label": "no id"}]},
        {"id": "d"},
    ]);
    let ids = |open: &[&str]| {
        let open = open.iter().map(|id| id.to_string()).collect();
        let lines = data::flatten(&nodes, &open);
        lines
            .into_iter()
            .map(|line| (line.id, line.depth))
            .collect::<Vec<_>>()
    };
    let line = |id: &str, depth: usize| (id.to_string(), depth);
    assert_eq!(ids(&[]), [line("a", 0), line("d", 0)]);
    // `b` is open inside a closed parent, so it does not show.
    assert_eq!(ids(&["b"]), [line("a", 0), line("d", 0)]);
    assert_eq!(
        ids(&["a", "b"]),
        [
            line("a", 0),
            line("b", 1),
            line("c", 2),
            line("0.1", 1),
            line("d", 0)
        ]
    );
    assert_eq!(data::node_at(&nodes, &[0, 1]).unwrap()["label"], "no id");

    let held = data::toggled(&["a".into(), "b".into()], "a");
    assert_eq!(held, ["b"]);
    assert_eq!(data::toggled(&held, "a"), ["b", "a"]);
}

#[test]
fn a_grid_keeps_its_cells_readable() {
    assert_eq!(data::span_at(1200., 3, 12), 3);
    assert_eq!(data::span_at(600., 3, 12), 6);
    assert_eq!(data::span_at(600., 8, 12), 8);
    // The width of a side panel: tiles in pairs, everything else on its own row.
    assert_eq!(data::span_at(396., 3, 12), 6);
    assert_eq!(data::span_at(396., 4, 12), 12);
    assert_eq!(data::span_at(200., 3, 12), 12);
    // Before the first layout the width is not known.
    assert_eq!(data::span_at(0., 3, 12), 3);
    assert_eq!(data::span_at(1200., 40, 12), 12);
}

// ── charts ──────────────────────────────────────────────────────────

#[test]
fn an_axis_steps_in_ones_twos_and_fives() {
    for (span, step) in [
        (1.0, 0.2),
        (7.0, 2.0),
        (23.0, 5.0),
        (0.3, 0.1),
        (900.0, 200.0),
    ] {
        let nice = chart::nice_step(span, 5);
        assert!((nice - step).abs() < 1e-9, "{span}: {nice}");
    }
    let scale = chart::scale(3.0, 97.0, 5, "", (false, false));
    assert_eq!(scale.ticks, [0.0, 20.0, 40.0, 60.0, 80.0, 100.0]);
    assert_eq!(
        (scale.at(0.0), scale.at(50.0), scale.at(100.0)),
        (0.0, 0.5, 1.0)
    );

    // A fixed end stays, and the ticks stay inside it.
    let fixed = chart::scale(0.0, 90.0, 5, "", (true, true));
    assert_eq!(fixed.hi, 90.0);
    assert!(fixed.ticks.iter().all(|tick| *tick <= 90.0));

    // One value still makes an axis.
    let flat = chart::scale(5.0, 5.0, 5, "", (false, false));
    assert!(flat.lo < 5.0 && flat.hi > 5.0 && flat.ticks.len() > 1);
}

#[test]
fn byte_ticks_are_round_in_binary_units() {
    const MIB: f64 = 1024.0 * 1024.0;
    let scale = chart::scale(0.0, 90.0 * MIB, 5, "bytes", (false, false));
    let read: Vec<String> = scale
        .ticks
        .iter()
        .map(|tick| chart::format(*tick, "bytes", scale.step()))
        .collect();
    assert_eq!(
        read,
        ["0 B", "20 MiB", "40 MiB", "60 MiB", "80 MiB", "100 MiB"]
    );
}

#[test]
fn values_read_in_their_unit() {
    for (value, unit, text) in [
        (18_432.0, "", "18.4K"),
        (1_200.0, "", "1200"),
        (2.31, "%", "2.31%"),
        (0.42, "ratio", "42%"),
        (1536.0, "bytes", "1.5 KiB"),
        (1536.0, "bytes/s", "1.5 KiB/s"),
        (2400.0, "ms", "2.4 s"),
        (0.25, "s", "250 ms"),
        (120.0, "req/s", "120 req/s"),
        (f64::NAN, "ms", "\u{2013}"),
    ] {
        assert_eq!(chart::format(value, unit, 0.0), text, "{value} {unit}");
    }
    assert_eq!(chart::format(0.5, "", 0.25), "0.5");
}

#[test]
fn a_gap_in_a_series_is_a_gap() {
    let series = chart::read_series(&json!([{"name": "a", "values": [1, null, 3, 4]}]));
    assert_eq!(chart::runs(&series[0].values), [0..1, 2..4]);
    // A line near zero starts at zero, and one far from it shows its own movement.
    assert_eq!(chart::extent(chart::Form::Line, &series), Some((0.0, 4.0)));
    let far = chart::read_series(&json!([90, 100]));
    assert_eq!(chart::extent(chart::Form::Line, &far), Some((90.0, 100.0)));
    assert_eq!(chart::extent(chart::Form::Bar, &far), Some((0.0, 100.0)));
    // A bare list is one series.
    assert_eq!(chart::read_series(&json!([1, 2]))[0].values.len(), 2);
    let pairs = chart::read_series(&json!([{"values": [[10, 1], [20, 2]]}]));
    assert_eq!(pairs[0].xs.as_deref(), Some(&[10.0, 20.0][..]));

    assert_eq!(chart::index_at(0.5, 5, false), Some(2));
    assert_eq!(chart::index_at(0.99, 4, true), Some(3));
    assert_eq!(chart::index_at(0.5, 0, true), None);

    // A smooth line does not pass the points it joins: flat at a peak.
    let slopes = chart::tangents(&[(0.0, 0.0), (1.0, 5.0), (2.0, 0.0)]);
    assert_eq!(slopes[1], 0.0);
}

// ── the open registry ───────────────────────────────────────────────

#[test]
fn an_edition_adds_components_and_never_replaces_one() {
    fn mine(ext: &registry::ExtCtx) -> gpui::AnyElement {
        ext.child("x")
    }
    let built_in = registry::lookup("Table").expect("Table is built in");
    registry::register(&[("TestGantt", mine), ("Table", mine)]);
    assert!(registry::lookup("TestGantt").is_some());
    assert_eq!(
        registry::lookup("Table").unwrap() as usize,
        built_in as usize
    );
    assert!(
        registry::names().all(|name| name != "TestGantt"),
        "the catalog names what this build ships"
    );
}

#[test]
fn an_icon_is_found_by_either_name() {
    use kubiq::ui::a2ui::icon;
    for name in [
        "box",
        "server",
        "database",
        "trash-2",
        "alert-triangle",
        "refresh-cw",
    ] {
        assert!(icon(name).is_some(), "{name}");
    }
    assert!(icon("no-such-icon").is_none());
    assert!(icon("../../etc/passwd").is_none());
}

// ── with a window ───────────────────────────────────────────────────
//
// Everything above is pure. These two are not, because what they assert cannot be: a field's
// buffer is a real `Entity<InputState>` allocated against a real window, and whether one exists
// for every input the renderer will draw is exactly the question with no pure answer.

/// A window opens with the first example already parsed into a live surface, and a buffer behind
/// every one of its text inputs.
///
/// This is the boot path — the one that allocates entities from inside the window's own
/// construction — and it earns a test precisely because a mistake there is a panic on launch
/// rather than a wrong pixel.
#[gpui::test]
fn a_window_opens_with_a_live_surface(cx: &mut TestAppContext) {
    let page = Page::open(cx);

    page.state.read_with(cx, |app, _| {
        let live = &app.sink.a2ui.live;
        assert!(live.error.is_none(), "{:?}", live.error);
        let surface = live.surface.as_ref().expect("the first example is drawn");
        assert!(surface.get(&surface.root).is_some());
        assert!(
            live.model.is_object(),
            "the data model came with the payload"
        );

        // One buffer per input the renderer will reach, and not one more.
        let parsed = live.parsed().expect("a live surface parses back");
        let expected: BTreeSet<String> = live::input_slots(&parsed)
            .into_iter()
            .map(|slot| slot.key)
            .collect();
        let held: BTreeSet<String> = live.fields.keys().cloned().collect();
        assert_eq!(held, expected);
        assert!(!held.is_empty(), "the contact form has fields");
    });
}

/// A value written reaches the model, an action quotes what is there rather than what the payload
/// said, `openUrl` opens nothing, and a payload broken while it is typed over keeps the drawing.
#[gpui::test]
fn a_surface_writes_fires_and_survives_a_broken_payload(cx: &mut TestAppContext) {
    let page = Page::open(cx);

    let bindings = a2ui::EXAMPLES
        .iter()
        .position(|example| example.name == "Bindings and actions")
        .expect("the bindings example is registered");
    page.act(cx, |app, window, cx| {
        app.pick_a2ui_example(bindings, window, cx)
    });

    // A field inside the templated list writes to that row's pointer, not the template's.
    page.act(cx, |app, window, cx| {
        app.set_a2ui_value("/items/1/qty".into(), json!(9), window, cx)
    });
    page.state.read_with(cx, |app, _| {
        let model = &app.sink.a2ui.live.model;
        assert_eq!(value::get(model, "/items/1/qty"), Some(&json!(9)));
        // The first row is untouched, which is what a shared buffer would have broken.
        assert_eq!(value::get(model, "/items/0/qty"), Some(&json!(2)));
    });

    // A button fires, and what it sent quotes the model.
    page.act(cx, |app, window, cx| {
        app.fire_a2ui_action("submitBtn@".into(), window, cx)
    });
    page.state.read_with(cx, |app, _| {
        let sent = app.sink.a2ui.live.log.first().expect("something was sent");
        assert!(sent.contains("submitOrder"), "{sent}");
        assert!(sent.contains("jane@example.com"), "{sent}");
        assert!(sent.contains("\"dataModel\""), "this surface sends it");
    });

    // `openUrl` is reported and not performed. Nothing in a payload may move this window.
    page.act(cx, |app, window, cx| {
        app.fire_a2ui_action("linkBtn@".into(), window, cx)
    });
    page.state.read_with(cx, |app, _| {
        let sent = app.sink.a2ui.live.log.first().unwrap();
        assert!(sent.contains("openUrl"), "{sent}");
        assert!(sent.contains("not performed"), "{sent}");
    });

    // A payload broken mid-keystroke keeps the surface and says why, rather than blanking. The
    // alternative would drop every field buffer on every intermediate keystroke.
    //
    // `set_value` is silent by design — it turns the editor's events off around the replacement —
    // so the reload a keystroke's subscription would have run is run here instead. That silence is
    // also why `pick_a2ui_example` reloads by hand rather than trusting the subscription.
    page.act(cx, |app, window, cx| {
        app.a2ui_buffer
            .update(cx, |buffer, cx| buffer.set_value("{ not json", window, cx));
        app.reload_a2ui(window, cx);
    });
    page.state.read_with(cx, |app, _| {
        let live = &app.sink.a2ui.live;
        assert!(live.error.is_some(), "a broken payload is reported");
        assert!(
            live.surface.is_some(),
            "the last payload that parsed is still drawn"
        );
        assert!(
            !live.log.is_empty(),
            "the log is a record, not surface state"
        );
    });
}

/// A message in the middle of typing keeps the field that is typed in, and its text is replaced
/// only when the model says something else.
#[gpui::test]
fn a_field_survives_an_update(cx: &mut TestAppContext) {
    let page = Page::open(cx);
    let host = kubiq::app::a2ui_host();
    let send = |cx: &mut TestAppContext, message: Value| {
        let host = host.clone();
        page.act(cx, move |app, window, cx| {
            host.apply(app, &message, window, cx).expect("applied");
        });
    };
    let row = |id: &str| json!({"id": id});
    send(
        cx,
        json!({"createSurface": {"surfaceId": "s1",
        "components": [
            {"id": "root", "component": "Column", "children": ["name", "size", "rows"]},
            {"id": "name", "component": "TextField", "value": {"path": "/name"}},
            {"id": "size", "component": "Slider", "min": 0, "max": 10, "value": {"path": "/size"}},
            {"id": "rows", "component": "Column", "children": {"path": "/rows", "componentId": "cell"}},
            {"id": "cell", "component": "TextField", "value": {"path": "id"}},
        ],
        "dataModel": {"name": "Ada", "size": 4, "rows": [row("a")]}}}),
    );

    let look = |cx: &mut TestAppContext| {
        page.state.read_with(cx, |app, cx| {
            let live = &app.sink.a2ui.live;
            let field = &live.fields["name@"].input;
            (
                field.entity_id(),
                field.read(cx).value().to_string(),
                live.sliders["size@"].state.entity_id(),
                live.sliders["size@"].state.read(cx).value().start(),
                live.fields.len(),
            )
        })
    };
    let (field, text, slider, at, count) = look(cx);
    assert_eq!((text.as_str(), at, count), ("Ada", 4.0, 2));

    // The reader puts the cursor inside the word.
    page.act(cx, |app, window, cx| {
        let input = app.sink.a2ui.live.fields["name@"].input.clone();
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.set_cursor_position(gpui_component::input::Position::new(0, 1), window, cx);
        });
    });

    // Another part of the model, a component beside it, and a row more.
    send(
        cx,
        json!({"updateDataModel": {"surfaceId": "s1", "path": "/rows", "value": [row("a"), row("b")]}}),
    );
    send(
        cx,
        json!({"updateComponents": {"surfaceId": "s1", "components": [
        {"id": "name", "component": "TextField", "label": "Name", "value": {"path": "/name"}}]}}),
    );
    let after = look(cx);
    assert_eq!((after.0, after.1.as_str(), after.2), (field, "Ada", slider));
    assert_eq!(after.4, 3, "the new row has its field");
    page.act(cx, |app, window, cx| {
        let input = app.sink.a2ui.live.fields["name@"].input.read(cx);
        assert_eq!(input.cursor_position().character, 1, "the cursor stays");
        assert!(gpui::Focusable::focus_handle(input, cx).is_focused(window));
    });

    // The model says something else, so the text and the thumb follow it in the same entities.
    send(
        cx,
        json!({"updateDataModel": {"surfaceId": "s1", "path": "/name", "value": "Bo"}}),
    );
    send(
        cx,
        json!({"updateDataModel": {"surfaceId": "s1", "path": "/size", "value": 7}}),
    );
    let after = look(cx);
    assert_eq!(
        (after.0, after.1.as_str(), after.2, after.3),
        (field, "Bo", slider, 7.0)
    );

    // A row that goes takes its field with it.
    send(
        cx,
        json!({"updateDataModel": {"surfaceId": "s1", "path": "/rows", "value": []}}),
    );
    assert_eq!(look(cx).4, 1);
}

/// A window over no project, which is where the kitchen sink lives.
struct Page {
    state: Entity<AppState>,
    window: WindowHandle<Root>,
}

impl Page {
    fn open(cx: &mut TestAppContext) -> Self {
        cx.update(|cx| {
            gpui_component::init(cx);
            kubiq::theme::set_mode(kubiq::app::boot_theme(), cx);
            BusHub::install(bus::hub().0, cx);
            WindowRegistry::install(cx);
        });

        let held: Rc<RefCell<Option<Entity<AppState>>>> = Rc::default();
        let taken = held.clone();
        let window = cx.add_window(move |window, cx| {
            let state = cx.new(|cx| AppState::for_project(None, 'A', window, cx));
            *taken.borrow_mut() = Some(state.clone());
            Root::new(state, window, cx)
        });
        cx.run_until_parked();
        let state = held
            .borrow_mut()
            .take()
            .expect("the window built its state");
        Self { state, window }
    }

    /// Do something to the page the way the page's own handlers do it — inside the window, so a
    /// mutator that allocates an entity has one to allocate against.
    fn act(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut AppState, &mut Window, &mut Context<AppState>),
    ) {
        self.window
            .update(cx, |_, window, cx| {
                self.state.update(cx, |state, cx| f(state, window, cx))
            })
            .expect("the window is open");
        cx.run_until_parked();
    }
}

/// A cell can sort by something other than what it shows, and a row finds its own identity.
#[test]
fn a_row_has_a_key_and_a_cell_a_sort_value() {
    let ages = [
        json!({"age": {"text": "2h", "sort": 7200}}),
        json!({"age": {"text": "17m", "sort": 1020}}),
        json!({"age": {"text": "4d", "sort": 345_600}}),
        json!({"age": {"text": "", "sort": null}}),
    ];
    assert_eq!(data::sort_rows(&ages, Some(("age", false))), [1, 0, 2, 3]);
    assert_eq!(data::sort_rows(&ages, Some(("age", true))), [2, 0, 1, 3]);
    // A cell that is a value with a tone sorts by the value.
    let parts = [
        json!({"p": {"value": 0.5, "tone": "danger"}}),
        json!({"p": 0.2}),
    ];
    assert_eq!(data::sort_rows(&parts, Some(("p", false))), [1, 0]);

    let row = json!({"key": "k", "id": "i", "name": "n"});
    assert_eq!(data::row_key(&row, "name", 4), "n");
    assert_eq!(data::row_key(&row, "", 4), "k");
    assert_eq!(data::row_key(&json!({"key": null, "id": 7}), "", 4), "7");
    assert_eq!(data::row_key(&json!({"name": "n"}), "", 4), "4");
    // A name that is given and not there does not fall back to another field.
    assert_eq!(data::row_key(&row, "gone", 4), "4");
}

/// Only an axis that a reader can complete leaves labels out.
#[test]
fn a_sequence_is_told_from_a_category() {
    let is = |labels: &[&str]| {
        let labels: Vec<String> = labels.iter().map(|label| label.to_string()).collect();
        chart::in_sequence(&labels)
    };
    assert!(is(&["09:00", "09:05"]));
    assert!(is(&["2026-01-02T10:00:00Z", "2026-01-03T10:00:00Z"]));
    assert!(is(&["12 Jan", "13 Feb"]));
    assert!(is(&["Mon", "Tuesday"]));
    assert!(is(&["Q1", "Q2"]));
    assert!(is(&["-5m", "now"]));
    assert!(is(&["1", "2", "3"]));
    assert!(!is(&["Europe", "Asia"]));
    assert!(!is(&["node-1", "node-2"]));
    assert!(!is(&["Monitoring", "Market"]));
    assert!(!is(&["A", "B"]));
}

/// A `Text` with nothing to draw is silent on screen, and its host can say why.
#[test]
fn a_text_with_nothing_to_draw_is_a_problem() {
    let mut live = live::Live::default();
    live.apply(&json!({"createSurface": {"surfaceId": "s1", "components": [
        {"id": "root", "component": "Column", "children": ["none", "lost", "blank", "ok", "rows"]},
        {"id": "none", "component": "Text"},
        {"id": "lost", "component": "Text", "text": {"path": "/titel"}},
        {"id": "blank", "component": "Text", "text": {"path": "/empty"}},
        {"id": "ok", "component": "Text", "text": "Here"},
        {"id": "rows", "component": "Column", "children": {"path": "/rows", "componentId": "row"}},
        {"id": "row", "component": "Text", "text": {"path": "name"}},
    ], "dataModel": {"empty": "", "rows": [{"name": "a"}, {}, {}]}}}))
        .expect("made");
    assert_eq!(
        live.problems(),
        [
            "Text `none` has no `text`",
            "Text `lost` is bound to `/titel`, and the data model has nothing there",
            "Text `row` is bound to `name`, and the data model has nothing there",
        ]
    );

    // One sentence for each component, however many there are.
    let ids: Vec<String> = (0..5_000).map(|at| format!("t{at}")).collect();
    let mut components = vec![json!({"id": "root", "component": "Column", "children": ids})];
    components.extend(ids.iter().map(|id| json!({"id": id, "component": "Text"})));
    live.apply(&json!({"createSurface": {"surfaceId": "s1", "components": components}}))
        .expect("made");
    assert_eq!(live.problems().len(), ids.len());
}

/// Every range is one that a thumb can move along, whatever a payload says.
#[test]
fn a_range_has_two_finite_ends_in_order() {
    let ends = [
        None,
        Some(0.0),
        Some(-0.0),
        Some(1.0),
        Some(101.0),
        Some(500.0),
        Some(-500.0),
        Some(1e-40),
        Some(1e30),
        Some(f32::MAX),
        Some(f32::MIN),
        Some(f32::INFINITY),
        Some(f32::NEG_INFINITY),
        Some(f32::NAN),
    ];
    for min in ends {
        for max in ends {
            for steps in [None, Some(0), Some(1), Some(u32::MAX)] {
                let range = live::Range::of(min, max, steps);
                let said = format!("{min:?} {max:?} {steps:?}");
                assert!(range.min.is_finite() && range.max.is_finite(), "{said}");
                assert!(range.min < range.max, "{said}");
                assert!((range.max - range.min).is_finite(), "{said}");
                assert!(range.step > 0.0 && range.step.is_finite(), "{said}");
            }
        }
    }
    let range = live::Range::of(Some(200.0), Some(150.0), None);
    assert_eq!((range.min, range.max), (150.0, 200.0));
}

/// The smallest view that hosts a surface.
#[derive(Default)]
struct Stage {
    live: live::Live,
}

fn stage_host() -> live::Host<Stage> {
    live::Host::new(|stage: &mut Stage| Some(&mut stage.live), |_, _, _, _| {})
}

impl gpui::Render for Stage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        let hooks = kubiq::ui::a2ui::hooks(&stage_host(), &cx.entity());
        let ctx = kubiq::ui::a2ui::Ctx::new(&self.live, hooks);
        gpui::div()
            .size_full()
            .flex()
            .flex_col()
            .children(ctx.map(|ctx| kubiq::ui::a2ui::render(&ctx)))
    }
}

/// A window with a [`Stage`] in it.
struct Drawn {
    stage: Entity<Stage>,
    window: gpui::AnyWindowHandle,
}

impl Drawn {
    fn open(cx: &mut TestAppContext) -> Self {
        cx.update(|cx| {
            gpui_component::init(cx);
            kubiq::theme::set_mode(kubiq::app::boot_theme(), cx);
        });
        let held: Rc<RefCell<Option<Entity<Stage>>>> = Rc::default();
        let taken = held.clone();
        let window = cx.add_window(move |window, cx| {
            let stage = cx.new(|_| Stage::default());
            *taken.borrow_mut() = Some(stage.clone());
            Root::new(stage, window, cx)
        });
        let stage = held.borrow_mut().take().expect("the window built its view");
        Self {
            stage,
            window: window.into(),
        }
    }

    /// Give the surface a message and draw it, twice: some components measure on the first frame.
    fn show(&self, cx: &mut TestAppContext, message: &Value) {
        self.window
            .update(cx, |_, window, cx| {
                self.stage.update(cx, |stage, cx| {
                    stage_host()
                        .apply(stage, message, window, cx)
                        .expect("applied");
                    cx.notify();
                })
            })
            .expect("the window is open");
        for _ in 0..2 {
            self.window
                .update(cx, |_, window, cx| window.draw(cx).clear(cx))
                .expect("the window is open");
            cx.run_until_parked();
        }
    }
}

/// No number in a payload stops the interface. Each number of each component is given every value
/// that a script gets wrong, and pairs that make a range are given every pair of them.
#[gpui::test]
fn no_number_stops_the_interface(cx: &mut TestAppContext) {
    let drawn = Drawn::open(cx);
    let bad = [
        json!(0),
        json!(-1),
        json!(-500),
        json!(0.001),
        json!(150),
        json!(500),
        json!(1e30),
        json!(1e300),
        json!(-1e300),
        json!(1.7976931348623157e308),
        json!("NaN"),
        json!("inf"),
        json!("-inf"),
        json!(null),
        json!("words"),
        json!([1]),
    ];
    let mut surfaces: Vec<Value> = Vec::new();
    let mut one = |component: Value| surfaces.push(component);

    for (at, a) in bad.iter().enumerate() {
        // Half of the pairs is enough, and holds each kind of value on both sides.
        for b in bad.iter().skip(at % 2).step_by(2) {
            for steps in [json!(null), json!(0), json!(4_000_000_000u32)] {
                // The three numbers of a slider are typed, so a value of another type is a slider
                // that does not parse.
                let typed = |value: &Value| value.is_number() || value.is_null();
                if typed(a) && typed(b) {
                    one(
                        json!({"component": "Slider", "min": a, "max": b, "steps": steps, "value": {"path": "/n"}}),
                    );
                    one(json!({"component": "Slider", "min": a, "max": b, "value": b}));
                }
            }
            for kind in [
                "line", "area", "bar", "stacked", "scatter", "donut", "heatmap", "gauge",
            ] {
                one(
                    json!({"component": "Chart", "kind": kind, "min": a, "max": b, "unit": "bytes",
                    "series": [{"name": "s", "values": [1, 5, 3]}]}),
                );
                one(json!({"component": "Chart", "kind": kind, "legend": true,
                    "labels": ["A label that is wider than the whole of the chart ".repeat(20), "", "x"],
                    "series": [{"name": "s", "values": [a, b, a]}, {"name": "t", "values": [b, null, b]}],
                    "thresholds": [{"value": a}, {"value": b, "tone": "warning"}]}));
            }
            one(json!({"component": "Chart", "kind": "scatter",
                "series": [{"name": "s", "values": [[a, b], [b, a], [1, 2]]}]}));
            one(json!({"component": "Table", "height": 200,
                "columns": [{"key": "p", "kind": "progress", "width": a, "minWidth": b},
                            {"key": "s", "kind": "spark", "minWidth": a, "cut": "middle"},
                            {"key": "n", "kind": "number"}],
                "sort": {"key": "p", "desc": true},
                "rows": [{"p": a, "s": [a, b, a], "n": b}, {"p": {"value": b, "sort": a}, "s": [], "n": a}]}));
            one(
                json!({"component": "Stat", "label": "x", "value": a, "spark": [a, b, a], "unit": "bytes"}),
            );
        }
        for (component, prop) in [
            ("Grid", "columns"),
            ("Grid", "gap"),
            ("Cell", "span"),
            ("Cell", "height"),
            ("Split", "ratio"),
            ("Split", "height"),
            ("Scroll", "height"),
            ("Panel", "height"),
            ("SurfaceView", "height"),
            ("Select", "width"),
            ("Spacer", "size"),
            ("Progress", "value"),
            ("KeyValue", "columns"),
            ("Chart", "height"),
            ("Table", "height"),
            ("Tree", "height"),
            ("Log", "height"),
            ("Code", "height"),
            ("Svg", "height"),
            ("Svg", "width"),
        ] {
            let mut this = json!({"component": component, "child": "kid", "children": ["kid", "kid"],
                "variant": "ring", "text": "one\ntwo", "surface": "x",
                "items": [{"key": "a", "value": 1}, {"id": "b", "label": "b"}],
                "options": [a, {"label": "x", "value": a}],
                "lines": ["one", {"text": "two", "level": "error"}],
                "columns": [{"key": "a"}], "rows": [{"a": 1}],
                "series": [{"name": "s", "values": [1, 2]}],
                "svg": "<svg viewBox=\"0 0 1e30 1e-30\"><rect width=\"1\" height=\"1\"/></svg>"});
            this[prop] = a.clone();
            one(this);
        }
        if a.is_number() || a.is_null() {
            one(
                json!({"component": "TextField", "variant": "longText", "rows": a, "value": {"path": "/t"}}),
            );
            one(json!({"component": "TextField", "variant": "longText", "rows": a, "value": "x"}));
        }
    }
    for d in [
        "M0 0 L5 5 Z L3 3",
        "L1 1",
        "M1e38 1e38 L-1e38 0 Z",
        "M0 0 A1e30 1e30 0 0 1 9 9",
        "m1e6 1e6 m1e6 1e6 l1e6 0 a999999 1e-9 45 1 0 1 1 z",
    ] {
        one(json!({"component": "Icon", "name": {"svgPath": d}}));
    }
    for weight in &bad {
        one(json!({"component": "Text", "text": "x", "weight": weight}));
    }

    // Many to a message, so that the test does not make a window for each. A failure names the
    // component by its place.
    for (at, many) in surfaces.chunks(40).enumerate() {
        let parent = ["Row", "Column"][at % 2];
        let ids: Vec<String> = (0..many.len()).map(|index| format!("c{index}")).collect();
        let mut components = vec![
            json!({"id": "root", "component": parent, "wrap": true, "children": ids}),
            json!({"id": "kid", "component": "Text", "text": "in", "weight": 1e300}),
        ];
        for (id, component) in ids.iter().zip(many) {
            let mut component = component.clone();
            component["id"] = json!(id);
            components.push(component);
        }
        drawn.show(
            cx,
            &json!({"createSurface": {"surfaceId": "s1", "components": components,
                "dataModel": {"n": 1e300, "t": "words"}}}),
        );
    }
}

/// A `longText` has a buffer of several lines, and keeps it while the model changes around it.
#[gpui::test]
fn a_long_text_keeps_its_lines(cx: &mut TestAppContext) {
    let drawn = Drawn::open(cx);
    let made = |variant: &str| {
        json!({"createSurface": {"surfaceId": "s1", "components": [
            {"id": "root", "component": "TextField", "label": "Notes", "variant": variant,
             "value": {"path": "/notes"}}],
            "dataModel": {"notes": "one\r\ntwo"}}})
    };
    drawn.show(cx, &made("longText"));
    let area = drawn.stage.read_with(cx, |stage, cx| {
        assert!(stage.live.fields.is_empty());
        let area = &stage.live.areas["root@"].input;
        assert_eq!(area.read(cx).value().as_ref(), "one\ntwo");
        area.clone()
    });
    // A keystroke writes the model with the line break in it.
    drawn
        .window
        .update(cx, |_, window, cx| {
            area.update(cx, |area, cx| {
                area.focus(window, cx);
                area.replace("three\nfour", window, cx);
            })
        })
        .expect("the window is open");
    cx.run_until_parked();
    drawn.stage.read_with(cx, |stage, cx| {
        let held = stage.live.model["notes"].as_str().expect("text");
        assert!(held.contains("three\nfour"), "{held:?}");
        assert_eq!(area.read(cx).value().as_ref(), held);
    });
    drawn.show(
        cx,
        &json!({"updateDataModel": {"surfaceId": "s1", "path": "/notes", "value": "new\ntext"}}),
    );
    drawn.stage.read_with(cx, |stage, cx| {
        let now = &stage.live.areas["root@"].input;
        assert_eq!(now.entity_id(), area.entity_id(), "the buffer stays");
        assert_eq!(now.read(cx).value().as_ref(), "new\ntext");
    });
    // The other variant is a field of one line.
    drawn.show(cx, &made("shortText"));
    drawn.stage.read_with(cx, |stage, _| {
        assert!(stage.live.areas.is_empty());
        assert_eq!(stage.live.fields.len(), 1);
    });
}

// ── the cost of a surface ───────────────────────────────────────────

/// What the `TestProbe` component saw of one frame of a surface around it.
#[derive(Clone, Copy, Debug)]
struct Probed {
    /// How many times the layout asked for its size.
    measured: usize,
    /// How wide it came out, in whole pixels.
    width: usize,
    /// The least address of the stack that its parts ran at. [`probed`] makes it the depth below
    /// the start of the thread.
    stack: usize,
}

const NOTHING: Probed = Probed {
    measured: 0,
    width: 0,
    stack: usize::MAX,
};

thread_local! {
    static PROBED: std::cell::Cell<Probed> =
        const { std::cell::Cell::new(NOTHING) };
}

fn probe(measured: usize) {
    let here = 0u8;
    let here = std::hint::black_box(&raw const here) as usize;
    let mut seen = PROBED.get();
    seen.measured += measured;
    seen.stack = seen.stack.min(here);
    PROBED.set(seen);
}

/// A leaf that counts how many times it is measured, and marks how deep the stack is in each phase
/// of a frame.
struct Probe;

impl gpui::Element for Probe {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        _: &mut gpui::App,
    ) -> (gpui::LayoutId, ()) {
        probe(0);
        let layout = window.request_measured_layout(gpui::Style::default(), |known, _, _, _| {
            probe(1);
            gpui::size(
                known.width.unwrap_or(gpui::px(40.)),
                known.height.unwrap_or(gpui::px(10.)),
            )
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut gpui::App,
    ) {
        probe(0);
        let mut seen = PROBED.get();
        seen.width = f32::from(bounds.size.width).round() as usize;
        PROBED.set(seen);
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut gpui::App,
    ) {
        probe(0);
    }
}

/// A surface with the kinds of `kinds` inside each other in turn, `depth` of them, and a probe in
/// the last one.
fn nest(kinds: &[&str], depth: usize) -> Value {
    let id = |at: usize| match at {
        0 => "root".to_string(),
        _ => format!("c{at}"),
    };
    let mut components: Vec<Value> = (0..depth)
        .map(|at| {
            let (id, inner) = (id(at), id(at + 1));
            let kind = kinds[at % kinds.len()];
            let (kind, weight) = match kind.strip_suffix('*') {
                Some(kind) => (kind, json!(1)),
                None => (kind, json!(null)),
            };
            json!({"id": id, "component": kind, "weight": weight, "title": "T", "child": inner,
                   "trigger": inner, "children": [inner, "other"], "tabs": [{"title": "a", "child": inner}]})
        })
        .collect();
    components.push(json!({"id": id(depth), "component": "TestProbe"}));
    components.push(json!({"id": "other", "component": "Text", "text": "other"}));
    json!({"createSurface": {"surfaceId": "s1", "components": components}})
}

/// Draw a surface with a probe in it on a thread with room for any depth, and say what one frame of
/// it cost.
fn probed(surface: Value) -> Probed {
    registry::register(&[("TestProbe", |_| {
        probe(0);
        gpui::IntoElement::into_any_element(Probe)
    })]);
    let run = std::thread::Builder::new().stack_size(256 << 20);
    let run = run.spawn(move || {
        let top = 0u8;
        let mut cx = TestAppContext::single();
        let drawn = Drawn::open(&mut cx);
        drawn.show(&mut cx, &surface);
        PROBED.set(NOTHING);
        drawn
            .window
            .update(&mut cx, |_, window, cx| {
                // The cost of a whole frame. GPUI Fast skips what did not change.
                window.refresh();
                window.draw(cx).clear(cx)
            })
            .expect("the window is open");
        cx.quit();
        // Each surface runs on a thread of its own, so an address says something only within it.
        let mut seen = PROBED.get();
        seen.stack = (&raw const top as usize).saturating_sub(seen.stack);
        seen
    });
    run.expect("a thread").join().expect("no panic")
}

/// The containers inside each other that a surface is made of. A `*` gives the component a weight.
const NESTS: [&[&str]; 14] = [
    &["Column"],
    &["Column*"],
    &["List"],
    &["Card"],
    &["Tabs"],
    &["Row"],
    &["Row", "Column"],
    &["Row", "Column*"],
    &["Row", "Column", "Column", "Column", "Card"],
    &["Panel"],
    &["Cell"],
    &["Split"],
    &["Panel", "Column", "Row"],
    &["Grid", "Cell", "Panel", "Column", "Tabs", "Card"],
];

/// A container in a container costs one step more, and does not double what is in it.
#[test]
fn nested_containers_cost_a_step_each() {
    for kinds in NESTS {
        let depth = a2ui::MAX_DEPTH as usize - 2;
        let seen = probed(nest(kinds, depth));
        assert!(
            (1..depth * 12).contains(&seen.measured),
            "{kinds:?}: {} measures at {depth} levels",
            seen.measured
        );
    }
}

/// The deepest surface that draws fits the stack of a main thread, in a debug build too.
#[test]
fn the_deepest_surface_fits_the_stack() {
    for kinds in NESTS {
        let (few, many) = (kinds.len() * 2, kinds.len() * 4);
        let used = probed(nest(kinds, many)).stack - probed(nest(kinds, few)).stack;
        let level = used / (many - few);
        assert!(level < 48 << 10, "{kinds:?}: {level} bytes for a level");
    }
}

/// A container says its width only where a stretch gives it the same one.
#[test]
fn a_container_is_as_wide_as_its_place_or_its_content() {
    let width = |parent: Value| {
        let mut parent = parent;
        parent["id"] = json!("p");
        let surface = json!({"createSurface": {"surfaceId": "s1", "components": [
            {"id": "root", "component": "Column", "children": ["p"]},
            parent,
            {"id": "c", "component": "Column", "children": ["leaf"]},
            {"id": "w", "component": "Column", "weight": 1, "children": ["leaf"]},
            {"id": "leaf", "component": "TestProbe"}]}});
        probed(surface).width
    };
    let content = 40;
    let whole = width(json!({"component": "Column", "children": ["c"]}));
    assert!(whole > content * 4, "{whole}");
    for align in ["start", "center", "end"] {
        let parent = json!({"component": "Column", "align": align, "children": ["c"]});
        assert_eq!(width(parent), content, "{align}");
        let parent = json!({"component": "List", "align": align, "children": ["c"]});
        assert_eq!(width(parent), content, "{align}");
    }
    for parent in [
        json!({"component": "Row", "children": ["c"]}),
        json!({"component": "Row", "wrap": true, "children": ["c"]}),
        json!({"component": "List", "direction": "horizontal", "children": ["c"]}),
        json!({"component": "Toolbar", "children": ["c"]}),
    ] {
        assert_eq!(width(parent.clone()), content, "{parent}");
    }
    for parent in [
        json!({"component": "List", "children": ["c"]}),
        json!({"component": "Row", "children": ["w"]}),
        json!({"component": "Tabs", "tabs": [{"title": "a", "child": "c"}]}),
        json!({"component": "Grid", "children": ["c"]}),
    ] {
        assert_eq!(width(parent.clone()), whole, "{parent}");
    }
}

/// The marks of a chart cost what so many boxes in one layer cost. With no layer each mark is looked
/// for among all the others, and the same chart takes about twenty times as long.
#[gpui::test]
fn the_marks_of_a_chart_are_one_layer(cx: &mut TestAppContext) {
    use gpui::{IntoElement as _, Styled as _};
    const MARKS: usize = 12_000;
    registry::register(&[("TestBoxes", |_| {
        let ink =
            |bounds: gpui::Bounds<gpui::Pixels>, _, window: &mut Window, _: &mut gpui::App| {
                kubiq::ui::engine::paint_layer(window, bounds, |window| {
                    // A dot is two boxes.
                    for at in 0..MARKS * 2 {
                        let place = gpui::point(gpui::px((at * 7 % 300) as f32), gpui::px(9.));
                        let size = gpui::size(gpui::px(8.), gpui::px(8.));
                        let over = gpui::Bounds::new(bounds.origin + place, size);
                        window.paint_quad(gpui::fill(over, kubiq::theme::accent()));
                    }
                })
            };
        gpui::canvas(|_, _, _| (), ink)
            .h(gpui::px(100.))
            .into_any_element()
    })]);
    let drawn = Drawn::open(cx);
    let mut time = |component: Value| {
        let mut component = component;
        component["id"] = json!("root");
        drawn.show(
            cx,
            &json!({"createSurface": {"surfaceId": "s1", "components": [component]}}),
        );
        let frame = |_| {
            let begun = std::time::Instant::now();
            drawn
                .window
                .update(cx, |_, window, cx| window.draw(cx).clear(cx))
                .expect("the window is open");
            begun.elapsed()
        };
        (0..3).map(frame).min().unwrap()
    };
    let boxes = time(json!({"component": "TestBoxes"}));
    let values: Vec<usize> = (0..MARKS).map(|at| at * 7 % 101).collect();
    for kind in ["scatter", "bar", "stacked", "heatmap"] {
        // A heatmap has a row for each series.
        let rows = if kind == "heatmap" { 20 } else { 1 };
        let series: Vec<Value> = values
            .chunks(MARKS / rows)
            .map(|values| json!({"name": "s", "values": values}))
            .collect();
        let chart =
            time(json!({"component": "Chart", "kind": kind, "height": 400, "series": series}));
        assert!(
            chart < boxes * 6,
            "{kind}: {chart:?}, and the boxes {boxes:?}"
        );
    }
}
