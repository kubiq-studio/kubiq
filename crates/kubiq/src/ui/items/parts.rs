//! The small parts that the lists, the cards, the preview and the dialogs share.

use std::rc::Rc;

use chrono::Utc;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement, Pixels, Rgba, SharedString, StatefulInteractiveElement as _,
    Styled, Window, div, px,
};
use gpui_component::{Icon, IconName, Sizable as _, Size};
use kubiq_proto::ids::BindingId;
use kubiq_proto::providers::{
    Action, CheckState, Evidence, Facts, ItemRef, ItemView, Person, Refusal, Whose,
};

use crate::app::AppState;
use crate::state::items::{WorkMenu, age, short_name};
use crate::state::status::{agent_word, conversation_status};
use crate::theme::{self, Family, Role};
use crate::ui::kit::{
    Action as Handler, KubiqIcon, MultiPicker, elided, ghost_button, meter, mono,
};
use crate::ui::providers::{category_cue, mark_square, open_at_provider};
use crate::ui::{eid, eid2, handler, indexed};

/// A method on the root view as a click handler. The click stops here, so a button in a row does
/// not pick the row too.
pub fn click(
    view: &Entity<AppState>,
    f: impl Fn(&mut AppState, &mut Window, &mut Context<AppState>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let view = view.clone();
    move |_, window, cx| {
        cx.stop_propagation();
        view.update(cx, |this, cx| f(this, window, cx));
    }
}

pub fn text(value: impl Into<SharedString>, colour: Rgba, size: Pixels) -> Div {
    div().text_size(size).text_color(colour).child(value.into())
}

pub fn faint(value: impl Into<SharedString>) -> Div {
    text(
        value,
        theme::text_faint(),
        theme::font(Family::Chrome, Role::Meta),
    )
}

pub fn muted(value: impl Into<SharedString>) -> Div {
    text(
        value,
        theme::text_muted(),
        theme::font(Family::Chrome, Role::Meta),
    )
}

/// A word with a glyph before it, in one colour. The word says it, and the colour repeats it.
pub fn cue(icon: impl Into<Icon>, word: impl Into<SharedString>, colour: Rgba) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .child(
            Icon::new(icon.into())
                .with_size(Size::XSmall)
                .text_color(colour),
        )
        .child(text(word, colour, theme::font(Family::Chrome, Role::Meta)))
}

/// A name or a title, heavier than the text around it.
pub fn strong(value: impl Into<SharedString>) -> Div {
    text(
        value,
        theme::text(),
        theme::font(Family::Chrome, Role::Label),
    )
    .font_weight(FontWeight::SEMIBOLD)
}

/// A word on a soft fill of its colour: a mark of an item, or the state of a thread.
pub fn chip(word: impl Into<SharedString>, colour: Rgba) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(18.))
        .px_1p5()
        .bg(theme::fade(colour, 0.16))
        .child(
            text(word, colour, theme::font(Family::Chrome, Role::Micro))
                .font_weight(FontWeight::SEMIBOLD),
        )
}

/// A chip with a dot before the word, for a state that can change.
pub fn state_mark(word: impl Into<SharedString>, colour: Rgba) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .h(px(18.))
        .px_1p5()
        .bg(theme::fade(colour, 0.16))
        .child(div().size(px(6.)).rounded_full().bg(colour))
        .child(
            text(word, colour, theme::font(Family::Chrome, Role::Micro))
                .font_weight(FontWeight::SEMIBOLD),
        )
}

/// One of a few, as buttons that share their edges.
pub fn segments(
    id: &str,
    options: &[String],
    selected: usize,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Div {
    let on_pick = Rc::new(on_pick);
    div()
        .flex()
        .flex_none()
        .h(px(24.))
        .border_1()
        .border_color(theme::border())
        .children(options.iter().enumerate().map(|(ix, label)| {
            let on_pick = on_pick.clone();
            let on = ix == selected;
            div()
                .id(eid(id, ix))
                .flex()
                .items_center()
                .h_full()
                .px_2p5()
                .when(ix > 0, |this| {
                    this.border_l(px(theme::hairline()))
                        .border_color(theme::border())
                })
                .when(on, |this| this.bg(theme::accent_soft()))
                .when(!on, |this| this.hover(|this| this.bg(theme::hover())))
                .cursor_pointer()
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(if on {
                    theme::accent()
                } else {
                    theme::text_muted()
                })
                .child(SharedString::from(label.clone()))
                .on_click(move |_, window, cx| on_pick(ix, window, cx))
        }))
}

/// One line in a frame: a write, or a thing that belongs to the item.
pub fn framed() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .min_w(px(0.))
        .min_h(px(32.))
        .px_2()
        .bg(theme::surface())
        .border_1()
        .border_color(theme::border())
}

/// The first letters of a name on a disc. The user's own is in the accent.
pub fn avatar(person: &Person) -> Div {
    let letters: String = person
        .name
        .split_whitespace()
        .filter_map(|word| word.chars().next())
        .take(2)
        .flat_map(char::to_uppercase)
        .collect();
    let (fill, colour) = if person.me {
        (theme::accent_soft(), theme::accent())
    } else {
        (theme::surface_raised(), theme::text())
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(theme::scaled(20.)))
        .rounded_full()
        .bg(fill)
        .text_size(theme::font(Family::Chrome, Role::Micro))
        .font_weight(FontWeight::BOLD)
        .text_color(colour)
        .child(letters)
}

/// The disc and the name. `full` gives the whole name, for a place with room.
pub fn person(one: &Person, full: bool) -> Div {
    let name = match (one.me, full) {
        (true, true) => format!("{} (me)", one.name),
        (true, false) => "Me".to_string(),
        (false, true) => one.name.clone(),
        (false, false) => short_name(&one.name).to_string(),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .child(avatar(one))
        .child(if full {
            text(
                name,
                theme::text(),
                theme::font(Family::Chrome, Role::Label),
            )
        } else {
            muted(name)
        })
}

/// The key of an item, with the square and the name of its provider when several are shown.
pub fn key(app: &AppState, view: &ItemView) -> Div {
    let binding = app.binding(view.provider);
    let whole = app.item_key(view);
    let name = binding.map(|held| held.title().to_string());
    match name.and_then(|name| Some((whole.strip_prefix(&name)?.trim().to_string(), name))) {
        Some((short, name)) => named_key(binding, Some(name), short),
        None => named_key(binding, None, whole),
    }
}

/// A square, a name in the text colour, and a key in the code font.
pub fn named_key(
    binding: Option<&kubiq_proto::tasksrc::Binding>,
    name: Option<String>,
    key: String,
) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .children(binding.map(mark_square))
        .children(name.map(|name| {
            text(name, theme::text(), theme::font(Family::Chrome, Role::Meta))
                .font_weight(FontWeight::SEMIBOLD)
        }))
        .child(mono(key, theme::text_muted()).text_size(theme::font(Family::Chrome, Role::Meta)))
}

pub fn kind(view: &ItemView) -> Option<Div> {
    let word = view.item.kind_hint.clone()?;
    (!word.is_empty()).then(|| type_word(word))
}

pub fn type_word(word: impl Into<SharedString>) -> Div {
    text(
        word,
        theme::text_muted(),
        theme::font(Family::Chrome, Role::Micro),
    )
    .font_weight(FontWeight::SEMIBOLD)
    .flex_none()
}

pub fn state(view: &ItemView) -> Div {
    category_cue(view.state.category, &view.state.name)
}

/// The button to the item at its provider, when its address is a web page.
pub fn globe(app: &AppState, id: &str, what: &str, url: &str, at: BindingId) -> Option<AnyElement> {
    crate::state::items::web(url).then(|| {
        open_at_provider(
            eid2("work-globe", id, url),
            url.to_string(),
            &format!("Open {what} in {}", app.provider_label(at)),
        )
        .into_any_element()
    })
}

/// Whether nobody read who has the item. Then an empty list does not mean *Unassigned*.
pub fn unread(facts: &Facts) -> bool {
    facts.people.is_empty() && !facts.people_read
}

/// Everybody the item is assigned to.
pub fn people(facts: &Facts) -> Div {
    let row = div().flex().flex_none().items_center().gap_2();
    if unread(facts) {
        return row.child(muted("Unknown"));
    }
    if facts.people.is_empty() {
        return row.child(muted("Unassigned"));
    }
    row.children(facts.people.iter().map(|one| person(one, false)))
}

/// The way to the page at the provider, by the provider's name.
pub fn provider_link(app: &AppState, id: &str, url: &str, at: BindingId) -> Option<AnyElement> {
    let kind = app
        .binding(at)
        .and_then(|held| app.providers.info(held))
        .map(|info| info.label)?;
    let target = url.to_string();
    crate::state::items::web(url).then(|| {
        div()
            .id(eid2("work-page", id, url))
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .hover(|this| this.underline())
            .child(
                Icon::new(IconName::Globe)
                    .with_size(Size::XSmall)
                    .text_color(theme::accent()),
            )
            .child(text(
                kind,
                theme::accent(),
                theme::font(Family::Chrome, Role::Label),
            ))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                cx.open_url(&target)
            })
            .into_any_element()
    })
}

/// What happens to a write at the item, and why its state is not the provider's own.
pub fn marks(app: &AppState, view: &ItemView) -> Vec<AnyElement> {
    let at = view.re();
    let mut out = Vec::new();
    if app.item_saving(&at) {
        out.push(chip("Saving\u{2026}", theme::info()).into_any_element());
    }
    if let Some(refused) = app.items.refused.get(&at) {
        out.push(tipped(
            eid2("item-refused", at.provider, &at.item),
            chip("Refused", theme::danger()),
            refused.why.clone(),
        ));
    }
    if let Some(why) = &view.state.derived {
        out.push(tipped(
            eid2("item-derived", at.provider, &at.item),
            chip("Derived", theme::info()),
            why.clone(),
        ));
    }
    out
}

/// An element with a sentence on the hover.
pub fn tipped(id: gpui::ElementId, element: impl IntoElement, tip: String) -> AnyElement {
    use gpui::StatefulInteractiveElement as _;
    let tip = SharedString::from(tip);
    div()
        .id(id)
        .flex_none()
        .child(element)
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
        .into_any_element()
}

pub fn checks(state: CheckState) -> Div {
    match state {
        CheckState::Failed => cue(IconName::Close, "checks failed", theme::danger()),
        CheckState::Running => cue(IconName::LoaderCircle, "checks running", theme::warning()),
        CheckState::Passed => cue(IconName::Check, "checks", theme::success()),
        CheckState::Skipped => cue(IconName::Minus, "checks skipped", theme::text_faint()),
    }
}

/// The agent of the workspace, by its state.
pub fn agent_state(
    app: &AppState,
    view: &ItemView,
    cx: &App,
) -> Option<(kubiq_proto::work::AgentId, Div)> {
    let (_, id, held) = app.workspace_agent(view.activity.workspace?, cx)?;
    let word = agent_word(conversation_status(held));
    Some((
        id,
        cue(KubiqIcon::ModeAgents, word, theme::agent_controlled()),
    ))
}

/// The workspace, the branch, the pull request, the checks and the agent of an item, as far as
/// each is there.
pub fn activity(app: &AppState, view: &ItemView, cx: &App) -> Vec<AnyElement> {
    let held = &view.activity;
    let mut out: Vec<AnyElement> = Vec::new();
    if held.workspace.is_some() {
        out.push(
            cue(KubiqIcon::Workspace, "Workspace here", theme::text_muted()).into_any_element(),
        );
    }
    match (&held.pull, &held.branch) {
        (Some(pull), _) => {
            out.push(
                cue(KubiqIcon::GitBranch, pull.key.clone(), theme::text_muted()).into_any_element(),
            );
            out.extend(pull.checks.map(|state| checks(state).into_any_element()));
        }
        (None, Some(branch)) if held.workspace.is_none() => {
            let guess = held.evidence == Some(Evidence::Guess);
            out.push(
                div()
                    .flex()
                    .min_w(px(0.))
                    .items_center()
                    .gap_1()
                    .child(
                        Icon::new(KubiqIcon::GitBranch)
                            .with_size(Size::XSmall)
                            .text_color(theme::text_faint()),
                    )
                    .child(muted(branch.clone()).truncate())
                    .children(guess.then(|| faint("\u{b7} guess").italic().flex_none()))
                    .into_any_element(),
            );
        }
        _ => {}
    }
    out.extend(agent_state(app, view, cx).map(|(_, drawn)| drawn.into_any_element()));
    out
}

/// The mission of an item: its phase, how far it is, and a bar.
pub fn mission(app: &AppState, view: &ItemView, cx: &App) -> Option<Div> {
    let task = view.activity.task?;
    let snapshot = app.mission(task, cx)?;
    let (done, total) = steps_of(app, task, cx);
    let line = if total > 0 {
        format!(
            "Mission \u{b7} {} \u{b7} {done} of {total}",
            snapshot.phase.label()
        )
    } else {
        format!("Mission \u{b7} {}", snapshot.phase.label())
    };
    let colour = crate::ui::mission::panel::phase_colour(snapshot.phase);
    Some(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(cue(KubiqIcon::ModeTasks, line, theme::text_muted()))
            .children(
                (total > 0).then(|| meter(done as f32 / total as f32, colour).into_any_element()),
            ),
    )
}

/// The steps of a mission: how many are done, and how many there are.
pub fn steps_of(app: &AppState, task: kubiq_proto::ids::TaskId, cx: &App) -> (usize, usize) {
    app.board_work(cx).map_or((0, 0), |work| {
        let done = work
            .children_of(task)
            .filter(|step| step.status == kubiq_proto::work::Status::Done)
            .count();
        (done, work.child_count(task))
    })
}

pub fn updated(view: &ItemView) -> String {
    age(view.item.updated_at, Utc::now())
}

// ── controls that two screens share ─────────────────────────────────

/// A press on a provider of the selector. `None` is *All*.
pub type PickProvider = Rc<dyn Fn(&mut AppState, Option<BindingId>, &mut Context<AppState>)>;

/// *All*, and one toggle for each provider. A provider that did not answer is red, with a warning
/// glyph and the reason on the hover.
pub fn provider_selector(
    app: &AppState,
    id: &'static str,
    offered: &[BindingId],
    picked: &[BindingId],
    trouble: impl Fn(BindingId) -> Option<Refusal>,
    on_pick: PickProvider,
    view: &Entity<AppState>,
) -> Div {
    use gpui::StatefulInteractiveElement as _;
    let button = |id: gpui::ElementId, on: bool, colour: Rgba| {
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .h(px(24.))
            .px_2()
            .border_1()
            .border_color(if on {
                theme::text_faint()
            } else {
                theme::border()
            })
            .when(on, |this| this.bg(theme::surface_raised()))
            .hover(|this| this.bg(theme::hover()))
            .cursor_pointer()
            .text_size(theme::font(Family::Chrome, Role::Label))
            .text_color(colour)
    };
    let tone = |on: bool| {
        if on {
            theme::text()
        } else {
            theme::text_muted()
        }
    };
    let mut root = div().flex().flex_wrap().items_center().gap_1();
    if offered.len() > 1 {
        let on_pick = on_pick.clone();
        let on = picked.is_empty();
        root = root.child(
            button(eid(id, "all"), on, tone(on))
                .child("All")
                .on_click(click(view, move |this, _, cx| on_pick(this, None, cx))),
        );
    }
    for id_of in offered.iter().copied() {
        let Some(binding) = app.binding(id_of) else {
            continue;
        };
        let refused = trouble(id_of);
        let on = picked.contains(&id_of) || offered.len() == 1;
        let on_pick = on_pick.clone();
        let colour = if refused.is_some() {
            theme::danger()
        } else {
            tone(on)
        };
        let tip = SharedString::from(match &refused {
            Some(why) => format!("{} is missing: {why}", binding.title()),
            None => app.provider_label(id_of).to_string(),
        });
        root = root.child(
            button(eid(id, id_of), on, colour)
                .on_click(click(view, move |this, _, cx| {
                    on_pick(this, Some(id_of), cx)
                }))
                .child(
                    mark_square(binding)
                        .when(!on && !picked.is_empty(), |square| square.opacity(0.35)),
                )
                .child(SharedString::from(binding.title().to_string()))
                .children(refused.is_some().then(|| {
                    Icon::new(IconName::TriangleAlert)
                        .with_size(Size::XSmall)
                        .text_color(theme::danger())
                }))
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                }),
        );
    }
    root
}

/// One line for each provider that is missing or old, with the way out.
pub fn trouble_line(
    app: &AppState,
    id: &str,
    at: BindingId,
    why: &Refusal,
    stale: bool,
    view: &Entity<AppState>,
) -> AnyElement {
    let name = app
        .binding(at)
        .map_or_else(String::new, |binding| binding.title().to_string());
    let line = if stale {
        format!("shows its last answer: {why}")
    } else {
        format!("is missing: {why}")
    };
    let (icon, colour) = if stale {
        (IconName::TriangleAlert, theme::warning())
    } else {
        (IconName::CircleX, theme::danger())
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .px_3()
        .min_h(px(32.))
        .border_l(px(theme::accent_edge()))
        .border_color(colour)
        .bg(if stale {
            theme::warning_soft()
        } else {
            theme::danger_soft()
        })
        .child(Icon::new(icon).with_size(Size::XSmall).text_color(colour))
        .child(strong(name).flex_none())
        .child(elided(
            eid2("work-trouble", id, at),
            line,
            theme::text(),
            theme::font(Family::Chrome, Role::Label),
        ))
        .children(matches!(why, Refusal::Auth(_)).then(|| {
            ghost_button(
                eid2("work-reconnect", id, at),
                None,
                "Reconnect",
                click(view, |this, _, cx| this.open_connectors_settings(cx)),
            )
        }))
        .into_any_element()
}

/// The assignee filter: *Me*, *Unassigned*, *The team* and *Everyone*, then the people of the
/// shown providers. The search asks the providers.
pub fn assignee_filter(
    app: &AppState,
    browse: bool,
    whose: &[Whose],
    providers: Vec<BindingId>,
    view: &Entity<AppState>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let menu = if browse {
        WorkMenu::BrowseAssignee
    } else {
        WorkMenu::Assignee
    };
    let Some(inputs) = &app.items.inputs else {
        return div().into_any_element();
    };
    let query = inputs.person.read(cx).value().trim().to_lowercase();
    let mut offered = vec![Whose::Me, Whose::Unassigned, Whose::Team, Whose::Everyone];
    let starts = offered.clone();
    // A person who was picked stays in the list, whatever the search is.
    offered.extend(
        whose
            .iter()
            .filter(|one| matches!(one, Whose::Person { .. }))
            .cloned(),
    );
    for id in &providers {
        for person in app.items.people.get(id).into_iter().flatten() {
            let one = Whose::Person {
                id: person.id.clone(),
                name: person.name.clone(),
            };
            // One person can be at several providers. The name matches them.
            let held = offered.iter().any(|had| had.label() == person.name);
            if !person.me && !held {
                offered.push(one);
            }
        }
    }
    offered.retain(|one| {
        query.is_empty() || whose.contains(one) || one.label().to_lowercase().contains(&query)
    });
    let ticked: Vec<usize> = offered
        .iter()
        .enumerate()
        .filter(|(_, one)| whose.contains(one))
        .map(|(at, _)| at)
        .collect();
    // The headings stand over the first row of each group.
    let first = offered.iter().filter(|one| starts.contains(one)).count();
    let (reset, mut names) = (
        offered.len(),
        offered
            .iter()
            .map(|one| one.label().to_string())
            .collect::<Vec<_>>(),
    );
    let mut captions = vec![(0, "Start"), (first, "Team")];
    if query.is_empty() {
        names.push("Me and unassigned".into());
        captions.push((reset, ""));
    }
    use gpui::Focusable as _;
    let focused = inputs.person.read(cx).focus_handle(cx).is_focused(window);
    let mut picker = MultiPicker::new(
        if browse {
            "browse-whose"
        } else {
            "items-whose"
        },
        "Anyone",
    )
    .items(names)
    .captions(captions)
    .selected(ticked)
    .open(app.work_menu_open(menu))
    .search(&inputs.person, focused)
    .on_toggle(handler(view, move |this, window, cx| {
        this.open_people_menu(menu, providers.clone(), window, cx)
    }))
    .on_dismiss(handler(view, |this, _, cx| this.close_menu(cx)))
    .on_pick(indexed(view, move |this, at, _, cx| {
        match offered.get(at) {
            Some(one) => this.toggle_items_whose(browse, one.clone(), cx),
            None if at == reset => this.reset_items_whose(browse, cx),
            None => {}
        }
    }));
    if browse {
        picker = picker.above_modal();
    }
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .child(muted("Assignee:"))
        .child(picker)
        .into_any_element()
}

/// The buttons that a right decides: drawn or not, on or off.
pub fn may(view: &ItemView, action: Action) -> (bool, bool, String) {
    use kubiq_proto::providers::Right;
    match view.rights.of(action) {
        Right::Absent => (false, false, String::new()),
        Right::Denied(why) => (true, false, why.clone()),
        Right::Ask(_) | Right::Allowed => (true, true, String::new()),
    }
}

/// A handler that the kit takes boxed.
pub fn boxed(
    view: &Entity<AppState>,
    f: impl Fn(&mut AppState, &mut Window, &mut Context<AppState>) + 'static,
) -> Handler {
    Rc::new(handler(view, f))
}

/// The id of an element that is about one item.
pub fn item_id(prefix: &str, at: &ItemRef) -> gpui::ElementId {
    eid2(prefix, at.provider, &at.item)
}
