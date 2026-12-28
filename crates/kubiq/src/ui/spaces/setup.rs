//! How an agent starts for a space: the user reads the instructions and sets the harness, the account,
//! the model and the permission mode, with the controls of the New agent dialog.
//!
//! The window offers what the host sent and nothing more, and the host checks the answer again. A row
//! that cannot start is drawn with its reason and takes no click.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Focusable as _, IntoElement, ParentElement, Styled, Window, div, px,
};
use kubiq_proto::messages::CatalogueModel;
use kubiq_spaces::proto::{Setup, SetupAsk, SetupDefinition, SetupHarness};

use crate::state::new_agent::{NewAgentTab, OpenList};
use crate::theme::{self, Family, Role};
use crate::ui::eid;
use crate::ui::kit::menu::Picker;
use crate::ui::kit::{self, check_box, choice_pill, label_hint, section_label, slab};
use crate::ui::new_agent::{control_row, picker_in};
use crate::ui::spaces::view::SpaceView;
use crate::ui::spaces::{pick, step};

/// Asks the host for the models of a harness with an account. [`SpaceView::take_models`] gets them.
pub type Probe = Rc<dyn Fn(String, Option<String>)>;

/// The dialog while it is open.
pub struct Form {
    pub setup: Setup,
    pub tab: NewAgentTab,
    pub open: Option<OpenList>,
    models: Vec<CatalogueModel>,
    probing: bool,
}

impl Form {
    pub fn new(first: Setup) -> Self {
        let tab = match first.definition {
            Some(_) => NewAgentTab::Agents,
            None => NewAgentTab::Harness,
        };
        Form {
            setup: first,
            tab,
            open: None,
            models: Vec::new(),
            probing: false,
        }
    }

    fn harness<'a>(&self, ask: &'a SetupAsk) -> Option<&'a SetupHarness> {
        let mut all = ask.harnesses.iter().filter(|it| it.refused.is_none());
        all.find(|it| Some(&it.id) == self.setup.harness.as_ref())
    }

    fn definition<'a>(&self, ask: &'a SetupAsk) -> Option<&'a SetupDefinition> {
        let mut all = ask.definitions.iter().filter(|it| it.refused.is_none());
        all.find(|it| Some(&it.id) == self.setup.definition.as_ref())
    }

    /// What runs when the user leaves a row alone, and if no named account is an answer.
    fn own<'a>(&self, ask: &'a SetupAsk) -> Option<(&'a Setup, bool)> {
        match self.tab {
            NewAgentTab::Agents => self.definition(ask).map(|it| (&it.own, it.bare)),
            _ => self.harness(ask).map(|it| (&it.own, it.bare)),
        }
    }

    /// Is each question answered with something that the dialog offers?
    pub fn ready(&self, ask: &SetupAsk) -> bool {
        let (Some(harness), Some((_, bare))) = (self.harness(ask), self.own(ask)) else {
            return false;
        };
        let account = match &self.setup.account {
            Some(account) => harness.accounts.contains(account),
            None => bare,
        };
        let mut modes = harness.modes.iter();
        account && modes.any(|it| Some(&it.id) == self.setup.mode.as_ref())
    }

    fn levels(&self) -> Vec<(String, String)> {
        let model = self.setup.model.as_ref();
        let model = match model {
            Some(id) => self.models.iter().find(|it| it.id == *id),
            None => self.models.iter().find(|it| it.default),
        };
        let levels = model.into_iter().flat_map(|it| &it.levels);
        levels
            .map(|it| (it.name.clone(), it.value.clone()))
            .collect()
    }
}

/// An account of a harness, or the harness on its own.
type Pair = (String, Option<String>);

impl SpaceView {
    /// Start the dialog with what the script asked for.
    pub(super) fn open_setup(&mut self, first: Setup, cx: &mut Context<Self>) {
        self.setup = Some(Form::new(first));
        self.ask_models(cx);
    }

    fn ask_models(&mut self, cx: &mut Context<Self>) {
        let (Some(form), Some(probe)) = (&mut self.setup, &self.probe) else {
            return;
        };
        form.models.clear();
        form.probing = form.setup.harness.is_some();
        if let Some(harness) = form.setup.harness.clone() {
            probe(harness, form.setup.account.clone());
        }
        cx.notify();
    }

    /// The models of a harness. A late answer for another harness or account is dropped.
    pub fn take_models(
        &mut self,
        harness: &str,
        account: Option<&str>,
        models: &[CatalogueModel],
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = &mut self.setup
            && form.setup.harness.as_deref() == Some(harness)
            && form.setup.account.as_deref() == account
        {
            form.models = models.to_vec();
            form.probing = false;
            cx.notify();
        }
    }

    /// Change the answer to what a saved agent or a harness runs with. The servers that the user kept
    /// stay as they are.
    fn take_own(&mut self, definition: Option<String>, own: Setup, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.setup {
            form.setup = Setup {
                definition,
                mcps: std::mem::take(&mut form.setup.mcps),
                ..own
            };
            self.ask_models(cx);
        }
    }

    pub fn set_setup_tab(&mut self, tab: NewAgentTab, cx: &mut Context<Self>) {
        let Some((form, ask)) = self.setup.as_mut().zip(setup_ask(&self.pick)) else {
            return;
        };
        if form.tab == tab {
            return;
        }
        (form.tab, form.open) = (tab, None);
        // What the other tab had is no more on screen, so it does not start.
        let first = ask.first.clone();
        let own = match tab {
            NewAgentTab::Agents if first.definition.is_some() => first,
            NewAgentTab::Agents => Setup::default(),
            _ => match form.harness(ask) {
                Some(harness) => harness.own.clone(),
                None if first.definition.is_none() => first,
                None => Setup::default(),
            },
        };
        self.take_own(own.definition.clone(), own, cx);
    }

    pub fn pick_setup_definition(&mut self, id: String, cx: &mut Context<Self>) {
        let found = setup_ask(&self.pick).and_then(|ask| {
            let mut all = ask.definitions.iter().filter(|it| it.refused.is_none());
            all.find(|it| it.id == id).map(|it| it.own.clone())
        });
        if let Some(own) = found {
            self.take_own(Some(id), own, cx);
        }
    }

    pub fn pick_setup_pair(&mut self, (harness, account): Pair, cx: &mut Context<Self>) {
        let Some((form, ask)) = self.setup.as_mut().zip(setup_ask(&self.pick)) else {
            return;
        };
        if form.setup.harness.as_ref() == Some(&harness) {
            form.setup.account = account;
            return self.ask_models(cx);
        }
        let mut all = ask.harnesses.iter().filter(|it| it.refused.is_none());
        if let Some(found) = all.find(|it| it.id == harness) {
            let own = Setup {
                account,
                ..found.own.clone()
            };
            self.take_own(None, own, cx);
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut Setup), cx: &mut Context<Self>) {
        if let Some(form) = &mut self.setup {
            change(&mut form.setup);
            cx.notify();
        }
    }

    fn toggle_list(&mut self, list: OpenList, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.setup else {
            return;
        };
        if form.open == Some(list) {
            self.shut_list(window, cx);
            return;
        }
        form.open = Some(list);
        self.setup_search.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// Close the list that is down, and say if there was one. The dialog gets the keyboard back.
    pub(super) fn shut_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let shut = self.setup.as_mut().and_then(|form| form.open.take());
        if shut.is_some() {
            if self.setup_search.focus_handle(cx).is_focused(window) {
                self.picker.focus(window, cx);
            }
            cx.notify();
        }
        shut.is_some()
    }
}

fn setup_ask(pick: &Option<(u64, Box<kubiq_spaces::proto::PickAsk>)>) -> Option<&SetupAsk> {
    match &pick.as_ref()?.1.what {
        kubiq_spaces::proto::PickWhat::Setup { start } => Some(start),
        _ => None,
    }
}

/// The rows of one list, as `ui::new_agent` has them: a row with no value takes no click.
type Rows<T> = Vec<(String, Option<T>)>;

/// The row of something that cannot start, with its reason.
fn refused(label: &str, why: &str) -> String {
    format!("{label} \u{2014} {why}")
}

pub fn definition_rows(ask: &SetupAsk) -> Rows<String> {
    let label = |id: &str| {
        let found = ask.harnesses.iter().find(|it| it.id == id);
        found.map_or(id, |it| it.label.as_str()).to_string()
    };
    let rows = ask.definitions.iter().map(|it| {
        if let Some(why) = &it.refused {
            return (refused(&it.id, why), None);
        }
        let mut parts = vec![label(it.own.harness.as_deref().unwrap_or_default())];
        parts.extend(it.own.model.clone());
        parts.extend(it.own.thinking.clone());
        parts.extend(it.of_project.then(|| "this project".to_string()));
        let parts = parts.join(" \u{b7} ");
        (format!("{} \u{2014} {parts}", it.id), Some(it.id.clone()))
    });
    rows.collect()
}

/// The harnesses with their accounts. `only` is the harness of a saved agent, and if it can run with
/// no named account.
pub fn pair_rows(ask: &SetupAsk, only: Option<(&str, bool)>) -> Rows<Pair> {
    let mut rows = Vec::new();
    for it in &ask.harnesses {
        let bare = match only {
            Some((id, _)) if id != it.id => continue,
            Some((_, bare)) => bare,
            None => it.bare,
        };
        if let Some(why) = &it.refused {
            rows.push((refused(&it.label, why), None));
            continue;
        }
        if bare {
            rows.push((it.label.clone(), Some((it.id.clone(), None))));
        }
        rows.extend(it.accounts.iter().map(|account| {
            let pair = (it.id.clone(), Some(account.clone()));
            (format!("{} \u{b7} {account}", it.label), Some(pair))
        }));
    }
    rows
}

/// The values of a harness for one row. The row for no value is there only when no value is what
/// runs, because the host would take the one of the saved agent for it. A value that the harness does
/// not name stays visible.
fn value_rows(
    none: &str,
    own: Option<&String>,
    now: Option<&String>,
    offered: Vec<(String, String)>,
) -> Rows<Option<String>> {
    let mut rows = Vec::new();
    if own.is_none() {
        rows.push((none.to_string(), Some(None)));
    }
    for value in [own, now].into_iter().flatten() {
        let there = |rows: &Rows<Option<String>>| {
            let mut rows = rows.iter();
            rows.any(|(_, it)| it.as_ref() == Some(&Some(value.clone())))
        };
        if !offered.iter().any(|(_, it)| it == value) && !there(&rows) {
            rows.push((value.clone(), Some(Some(value.clone()))));
        }
    }
    rows.extend(
        offered
            .into_iter()
            .map(|(label, it)| (label, Some(Some(it)))),
    );
    rows
}

/// What starts, in one text, and what the selected agent allows beyond its mode.
fn facts(form: &Form, ask: &SetupAsk) -> Option<(String, Option<String>)> {
    let harness = form.harness(ask)?;
    let (own, _) = form.own(ask)?;
    let setup = &form.setup;
    let mode = harness
        .modes
        .iter()
        .find(|it| Some(&it.id) == setup.mode.as_ref());
    let mut servers: Vec<&str> = Vec::new();
    for name in own.mcps.iter().chain(&setup.mcps).chain(&ask.always) {
        if !servers.contains(&name.as_str()) {
            servers.push(name);
        }
    }
    let servers = match servers.as_slice() {
        [] => "No MCP server".to_string(),
        [one] => format!("1 MCP server: {one}"),
        all => format!("{} MCP servers: {}", all.len(), all.join(", ")),
    };
    let parts = [
        harness.label.clone(),
        match &setup.account {
            Some(account) => format!("Account {account}"),
            None => "No named account".into(),
        },
        match mode {
            Some(mode) => format!("Mode {}", mode.label),
            None => "No mode".into(),
        },
        servers,
    ];
    let definition = match form.tab {
        NewAgentTab::Agents => form.definition(ask),
        _ => None,
    };
    let allows = definition.map(|it| it.allows.iter().map(|it| it.0.as_str()));
    let allows = allows.into_iter().flatten().collect::<Vec<_>>().join(", ");
    let allows = (!allows.is_empty())
        .then(|| format!("Allowed for this agent without a confirmation: {allows}."));
    Some((parts.join(" \u{b7} "), allows))
}

/// [`facts`], for the place above the buttons that never scrolls. A long text wraps.
pub fn summary(form: &Form, ask: &SetupAsk) -> Option<AnyElement> {
    let (text, allows) = facts(form, ask)?;
    let line = |text: String, ink| {
        div()
            .w_full()
            .text_size(theme::font(Family::Chrome, Role::Body))
            .text_color(ink)
            .child(text)
    };
    let all = div()
        .flex()
        .flex_col()
        .gap_1()
        .child(line(text, theme::text()))
        .children(allows.map(|text| line(text, theme::warning())));
    Some(all.into_any_element())
}

/// The body of the dialog. `pick::dialog` puts the frame, the tick, Cancel and Escape around it.
pub fn body(
    s: &SpaceView,
    ask: &SetupAsk,
    window: &mut Window,
    cx: &mut Context<SpaceView>,
) -> AnyElement {
    let Some(form) = &s.setup else {
        return div().into_any_element();
    };
    let kind = match ask.headless {
        true => "Headless, with no tab",
        false => "Chat",
    };
    let fact = |label: &str, value: &str| {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .py_1()
            .text_size(theme::font(Family::Chrome, Role::Body))
            .child(div().text_color(theme::text()).child(label.to_string()))
            .child(
                div()
                    .min_w(px(0.))
                    .truncate()
                    .text_color(theme::text_muted())
                    .child(value.to_string()),
            )
    };
    let mut body = div().flex().flex_col().gap_1();
    // The words of the script come first, so that they are on screen in a low window too.
    if let Some(step) = &s.step {
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .pb_2()
                .child(section_label("Instructions"))
                .child(step::text(step, window, cx)),
        );
    }
    if let Some(name) = &ask.name {
        body = body.child(div().pb_2().child(pick::field("Name", name)));
    }
    body = body
        .child(fact("Project", &ask.project))
        .child(fact("Type", kind));

    let tabs = [NewAgentTab::Agents, NewAgentTab::Harness].map(|tab| {
        choice_pill(
            eid("space-setup-tab", tab.label()),
            tab.label(),
            tab == form.tab,
            cx.listener(move |this, _, _, cx| this.set_setup_tab(tab, cx)),
        )
    });
    body = body.child(div().flex().items_center().gap_1().py_1().children(tabs));

    let on_agents = form.tab == NewAgentTab::Agents;
    let pair = form.setup.harness.clone();
    let pair = pair.map(|harness| (harness, form.setup.account.clone()));
    let lead = match on_agents {
        true => {
            let rows = definition_rows(ask);
            let empty = rows.is_empty();
            let lead = list(
                s,
                "space-setup-agent",
                "choose an agent",
                rows,
                form.setup.definition.clone(),
                OpenList::Target,
                true,
                window,
                cx,
                |this, id, cx| this.pick_setup_definition(id, cx),
            );
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(label_hint(
                    "space-setup-agent-hint",
                    "Agent",
                    "A saved agent with its harness, model and prompt.",
                ))
                .child(lead)
                .children(empty.then(|| kit::modal_note("There is no saved agent.")))
        }
        false => div()
            .flex()
            .flex_col()
            .gap_1()
            .child(label_hint(
                "space-setup-harness-hint",
                "Harness",
                "The tool that runs, and the account that it runs with.",
            ))
            .child(list(
                s,
                "space-setup-harness",
                "choose a harness",
                pair_rows(ask, None),
                pair.clone(),
                OpenList::Harness,
                true,
                window,
                cx,
                |this, pair, cx| this.pick_setup_pair(pair, cx),
            )),
    };
    body = body.child(lead.pb_2());

    let own = form.own(ask);
    let live = own.is_some();
    if let (true, Some((_, bare)), Some(harness)) = (on_agents, own, &form.setup.harness) {
        body = body.child(row(
            s,
            "space-setup-account",
            "Harness",
            "The harness of this agent, and the account that it runs with.",
            "choose an account",
            pair_rows(ask, Some((harness, bare))),
            pair,
            OpenList::Harness,
            true,
            window,
            cx,
            |this, pair, cx| this.pick_setup_pair(pair, cx),
        ));
    }

    let defaults = own.map(|(own, _)| own.clone()).unwrap_or_default();
    let models = form.models.iter().map(|it| (it.id.clone(), it.id.clone()));
    let asking = "Loading the choices\u{2026}";
    let setup = &form.setup;
    let model_rows = value_rows(
        "The harness's own",
        defaults.model.as_ref(),
        setup.model.as_ref(),
        models.collect(),
    );
    let levels = value_rows(
        "The model's own",
        defaults.thinking.as_ref(),
        setup.thinking.as_ref(),
        form.levels(),
    );
    let modes = form.harness(ask).map(|it| it.modes.as_slice());
    let modes = modes.unwrap_or_default().iter();
    let modes: Rows<String> = modes
        .map(|it| (it.label.clone(), Some(it.id.clone())))
        .collect();
    let engine = slab(theme::border())
        .px_2()
        .py_1()
        .gap_1()
        .child(row(
            s,
            "space-setup-model",
            "Model",
            "What the harness runs on.",
            if form.probing {
                asking
            } else {
                "The harness's own"
            },
            model_rows,
            live.then(|| setup.model.clone()),
            OpenList::Model,
            live && !form.probing,
            window,
            cx,
            |this, model, cx| this.change(|it| it.model = model, cx),
        ))
        .child(row(
            s,
            "space-setup-thinking",
            "Thinking effort",
            "How hard the model thinks. Not every model has this.",
            if form.probing {
                asking
            } else {
                "The model's own"
            },
            levels.clone(),
            live.then(|| setup.thinking.clone()),
            OpenList::Thinking,
            live && !form.probing && levels.len() > 1,
            window,
            cx,
            |this, thinking, cx| this.change(|it| it.thinking = thinking, cx),
        ))
        .child(row(
            s,
            "space-setup-mode",
            "Mode",
            "What needs a permission. A mode that skips the permissions is not possible here.",
            "choose a mode",
            modes,
            setup.mode.clone(),
            OpenList::Mode,
            live,
            window,
            cx,
            |this, mode, cx| this.change(|it| it.mode = Some(mode), cx),
        ));
    body = body.child(engine);

    // Only what the script asked for, and the user can take it away. A saved agent brings its own.
    let brings = defaults.mcps.iter();
    let asked = ask
        .first
        .mcps
        .iter()
        .filter(|it| !defaults.mcps.contains(it));
    let servers = brings
        .map(|it| (it, true))
        .chain(asked.map(|it| (it, false)));
    let servers: Vec<_> = servers
        .map(|(name, fixed)| {
            let ticked = fixed || setup.mcps.contains(name);
            let server = name.clone();
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(check_box(
                    eid("space-setup-mcp", name),
                    ticked,
                    cx.listener(move |this, _, _, cx| {
                        if !fixed {
                            this.toggle_server(&server, cx);
                        }
                    }),
                ))
                .child(
                    div()
                        .flex_none()
                        .text_size(theme::font(Family::Chrome, Role::Body))
                        .text_color(theme::text())
                        .child(name.clone()),
                )
                .when(fixed, |this| {
                    this.child(kit::modal_note("Part of this agent."))
                })
        })
        .collect();
    if !servers.is_empty() {
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .pt_2()
                .child(section_label("MCP servers"))
                .children(servers),
        );
    }
    if !ask.always.is_empty() {
        let always = format!("Each agent in Kubiq also has: {}.", ask.always.join(", "));
        body = body.child(div().pt_1().child(kit::modal_note(&always)));
    }
    body.into_any_element()
}

impl SpaceView {
    fn toggle_server(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some((form, ask)) = self.setup.as_mut().zip(setup_ask(&self.pick)) else {
            return;
        };
        let mcps = &mut form.setup.mcps;
        match mcps.iter().position(|it| it == name) {
            Some(ix) => {
                mcps.remove(ix);
            }
            None if ask.first.mcps.iter().any(|it| it == name) => mcps.push(name.into()),
            None => {}
        }
        cx.notify();
    }
}

#[allow(clippy::too_many_arguments)]
fn list<T: Clone + PartialEq + 'static>(
    s: &SpaceView,
    id: &'static str,
    placeholder: &str,
    rows: Rows<T>,
    chosen: Option<T>,
    which: OpenList,
    enabled: bool,
    window: &Window,
    cx: &Context<SpaceView>,
    pick: impl Fn(&mut SpaceView, T, &mut Context<SpaceView>) + 'static,
) -> Picker {
    // A reason can be longer than the row.
    let closed = rows.iter().filter(|(_, value)| value.is_none());
    let tips: Vec<_> = closed.map(|(row, _)| (row.clone(), row.clone())).collect();
    let open = s.setup.as_ref().is_some_and(|it| it.open == Some(which));
    let app: &App = cx;
    picker_in(
        &cx.entity(),
        &s.setup_search,
        id,
        placeholder,
        rows,
        chosen,
        open,
        enabled,
        window,
        app,
        move |this, window, cx| this.toggle_list(which, window, cx),
        move |this, value, window, cx| {
            this.shut_list(window, cx);
            pick(this, value, cx);
        },
        |this, window, cx| {
            this.shut_list(window, cx);
        },
    )
    .row_tooltips(tips)
}

#[allow(clippy::too_many_arguments)]
fn row<T: Clone + PartialEq + 'static>(
    s: &SpaceView,
    id: &'static str,
    label: &str,
    note: &str,
    placeholder: &str,
    rows: Rows<T>,
    chosen: Option<T>,
    which: OpenList,
    enabled: bool,
    window: &Window,
    cx: &Context<SpaceView>,
    pick: impl Fn(&mut SpaceView, T, &mut Context<SpaceView>) + 'static,
) -> AnyElement {
    let picker = list(
        s,
        id,
        placeholder,
        rows,
        chosen,
        which,
        enabled,
        window,
        cx,
        pick,
    );
    control_row(id, label, note, enabled, picker)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_spaces::proto::Candidate;

    fn ask() -> SetupAsk {
        let own = Setup {
            harness: Some("claude-code".into()),
            mode: Some("manual".into()),
            ..Setup::default()
        };
        SetupAsk {
            first: own.clone(),
            harnesses: vec![
                SetupHarness {
                    id: "claude-code".into(),
                    label: "Claude Code".into(),
                    accounts: vec!["work".into()],
                    bare: true,
                    modes: vec![Candidate {
                        id: "manual".into(),
                        ..Candidate::default()
                    }],
                    own: own.clone(),
                    refused: None,
                },
                SetupHarness {
                    id: "opencode".into(),
                    label: "opencode".into(),
                    refused: Some("No asking mode.".into()),
                    ..SetupHarness::default()
                },
            ],
            definitions: vec![SetupDefinition {
                id: "bound".into(),
                own: Setup {
                    model: Some("big".into()),
                    ..own
                },
                ..SetupDefinition::default()
            }],
            ..SetupAsk::default()
        }
    }

    /// A row that cannot start is there with its reason and has no value to pick.
    #[test]
    fn a_harness_that_cannot_ask_takes_no_click() {
        let rows = pair_rows(&ask(), None);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2], ("opencode \u{2014} No asking mode.".into(), None));
        // The account of this agent is not signed in, so the harness on its own is no answer.
        let rows = pair_rows(&ask(), Some(("claude-code", false)));
        assert_eq!(rows.len(), 1);
        assert!(
            rows[0]
                .1
                .as_ref()
                .is_some_and(|(_, account)| account.is_some())
        );
    }

    #[test]
    fn a_setup_starts_only_when_it_is_complete() {
        let ask = ask();
        let with = |tab, change: &dyn Fn(&mut Setup)| {
            let mut form = Form::new(ask.first.clone());
            form.tab = tab;
            change(&mut form.setup);
            form.ready(&ask)
        };
        let (agents, harness) = (NewAgentTab::Agents, NewAgentTab::Harness);
        assert!(with(harness, &|_| ()));
        assert!(!with(harness, &|it| it.mode = None));
        assert!(!with(harness, &|it| it.mode = Some("bypassPermissions".into())));
        assert!(!with(harness, &|it| it.harness = Some("opencode".into())));
        assert!(!with(harness, &|it| it.account = Some("nobody".into())));
        // Nothing is selected on the tab in front.
        assert!(!with(agents, &|_| ()));
        assert!(!with(agents, &|it| it.definition = Some("bound".into())));
        assert!(with(agents, &|it| {
            it.definition = Some("bound".into());
            it.account = Some("work".into());
        }));
    }

    /// The line at the buttons names all that the start brings, also what the user cannot take away.
    #[test]
    fn the_summary_names_what_the_dialog_can_have_out_of_sight() {
        let mut ask = ask();
        ask.always = vec!["kubiq-nav".into()];
        ask.harnesses[0].modes[0].label = "Manual".into();
        ask.definitions[0].own.mcps = vec!["kubiq-doc".into()];
        ask.definitions[0].allows = ["write in the folder /srv", "run the hook x"]
            .map(|it| kubiq_spaces::proto::Quoted(it.into()))
            .into();
        let mut form = Form::new(ask.first.clone());
        form.setup.mcps = vec!["kubiq-kb".into()];
        assert_eq!(
            facts(&form, &ask).unwrap(),
            (
                "Claude Code \u{b7} No named account \u{b7} Mode Manual \u{b7} 2 MCP servers: kubiq-kb, kubiq-nav".into(),
                None
            )
        );
        form.tab = NewAgentTab::Agents;
        form.setup.definition = Some("bound".into());
        form.setup.account = Some("work".into());
        let (text, allows) = facts(&form, &ask).unwrap();
        assert!(text.contains("Account work"), "{text}");
        assert!(
            text.ends_with("3 MCP servers: kubiq-doc, kubiq-kb, kubiq-nav"),
            "{text}"
        );
        assert_eq!(
            allows.unwrap(),
            "Allowed for this agent without a confirmation: write in the folder /srv, run the hook x."
        );
    }

    /// The host would take the model of the saved agent for no model, so the row says no other thing.
    #[test]
    fn a_model_of_a_saved_agent_is_never_shown_as_none() {
        let (big, small) = ("big".to_string(), "small".to_string());
        let rows = value_rows("own", Some(&big), Some(&small), Vec::new());
        let values: Vec<_> = rows.into_iter().map(|(_, it)| it).collect();
        assert_eq!(values, [Some(Some(big)), Some(Some(small))]);
        let rows = value_rows("own", None, None, vec![("L".into(), "l".into())]);
        assert_eq!(rows[0], ("own".into(), Some(None)));
        assert_eq!(rows.len(), 2);
    }
}
