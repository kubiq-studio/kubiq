//! The dialogs of the work items: opening each one, and what its button sends.

use super::*;

use kubiq_proto::ids::BindingId;
use kubiq_proto::providers::{
    ItemRef, ItemView, ItemWrite, ProvidersRequest, PullRef, PullWrite, Right, Strategy, Way,
};

use crate::state::items::{ItemsAsk, WorkMenu};
use crate::state::items_dialogs::{
    BrowseFor, FinishDialog, ItemsDialog, NewDialog, PullDialog, StateTick, WorkDialog,
};
use crate::state::providers::Ask;

impl AppState {
    pub(super) fn show_items_dialog(&mut self, dialog: ItemsDialog, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.items.dialog_ask = None;
        self.items.dialog_refused = None;
        self.items.dialog = Some(dialog);
        cx.notify();
    }

    /// Close the menu of the dialog. The editor of a custom field is behind the dialog, and keeps
    /// what is typed.
    fn close_dialog_menu(&mut self, cx: &mut Context<Self>) {
        let menu = &self.workbench.open_menu;
        if !matches!(menu, Some(MenuId::Work(WorkMenu::Field(_)))) {
            self.close_menu(cx);
        }
    }

    pub fn close_items_dialog(&mut self, cx: &mut Context<Self>) {
        self.close_dialog_menu(cx);
        self.items.dialog = None;
        self.items.dialog_ask = None;
        self.items.dialog_refused = None;
        cx.notify();
    }

    /// Change the dialog that is open.
    pub fn change_items_dialog(
        &mut self,
        change: impl FnOnce(&mut ItemsDialog),
        cx: &mut Context<Self>,
    ) {
        if let Some(dialog) = &mut self.items.dialog {
            change(dialog);
            cx.notify();
        }
    }

    /// The state write of the dialog that is open, when it has one.
    pub fn change_dialog_state(
        &mut self,
        change: impl FnOnce(&mut StateTick),
        cx: &mut Context<Self>,
    ) {
        self.close_menu(cx);
        match &mut self.items.dialog {
            Some(ItemsDialog::Work(held)) => change(&mut held.state),
            Some(ItemsDialog::OpenPull(held)) => change(&mut held.state),
            Some(ItemsDialog::Finish(held)) => change(&mut held.state),
            _ => {}
        }
        cx.notify();
    }

    fn known_item(&self, at: &ItemRef) -> Option<ItemView> {
        self.items.known.get(at).cloned()
    }

    /// Fill the two text fields that the dialogs share, and put the keyboard in the first.
    fn fill_dialog_text(
        &mut self,
        title: &str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(inputs) = &self.items.inputs {
            let (first, second) = (inputs.title.clone(), inputs.text.clone());
            first.update(cx, |state, cx| {
                state.set_value(title.to_string(), window, cx);
                state.focus(window, cx);
            });
            second.update(cx, |state, cx| {
                state.set_value(text.to_string(), window, cx)
            });
        }
    }

    pub(super) fn dialog_text(&self, cx: &App) -> (String, String) {
        self.items
            .inputs
            .as_ref()
            .map(|inputs| {
                (
                    inputs.title.read(cx).value().to_string(),
                    inputs.text.read(cx).value().to_string(),
                )
            })
            .unwrap_or_default()
    }

    // ── opening ─────────────────────────────────────────────────────

    /// *Work on this*, one of its other ways, or *Copy to Kubiq*.
    pub fn open_work_on(&mut self, at: ItemRef, way: Way, cx: &mut Context<Self>) {
        let (Some(view), Some(setup)) = (
            self.known_item(&at),
            self.binding(at.provider).map(|held| held.setup.clone()),
        ) else {
            return;
        };
        self.show_items_dialog(ItemsDialog::Work(WorkDialog::new(&view, &setup, way)), cx);
    }

    pub fn open_pull_for(&mut self, at: ItemRef, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(view), Some(setup)) = (
            self.known_item(&at),
            self.binding(at.provider).map(|held| held.setup.clone()),
        ) else {
            return;
        };
        self.fill_dialog_text(&view.item.title, "", window, cx);
        self.show_items_dialog(ItemsDialog::OpenPull(PullDialog::new(&view, &setup)), cx);
    }

    pub fn open_finish(&mut self, at: ItemRef, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(view), Some(setup)) = (
            self.known_item(&at),
            self.binding(at.provider).map(|held| held.setup.clone()),
        ) else {
            return;
        };
        let dialog = FinishDialog::new(&view, &setup);
        // The host proposes the comment. The user reads it and changes it before it goes.
        let summary = view.activity.summary.clone().unwrap_or_default();
        self.fill_dialog_text("", &summary, window, cx);
        self.show_items_dialog(ItemsDialog::Finish(dialog), cx);
    }

    pub fn open_link_branch(&mut self, at: ItemRef, branch: String, cx: &mut Context<Self>) {
        self.show_items_dialog(ItemsDialog::Link { item: at, branch }, cx);
    }

    pub fn open_new_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let choice = self.items_choice(cx);
        let makers = self.makers();
        let shown = choice.shown(&self.trackers());
        // The provider on screen first. One that is view only leaves the choice to the others.
        let picked = shown.iter().find(|id| makers.contains(id));
        let Some(provider) = picked.or(makers.first()).copied() else {
            return;
        };
        self.fill_dialog_text("", "", window, cx);
        self.show_items_dialog(
            ItemsDialog::New(NewDialog {
                provider,
                kind: None,
                assign: true,
                untitled: false,
            }),
            cx,
        );
    }

    /// The types of a new item at a provider: the ones that are not steps.
    pub fn new_item_types(&self, provider: BindingId) -> Vec<String> {
        let (Some(described), Some(binding)) =
            (self.items.described.get(&provider), self.binding(provider))
        else {
            return Vec::new();
        };
        described
            .types
            .iter()
            .filter(|one| {
                binding.setup.role(&one.name, one.role) != kubiq_proto::providers::Role::Step
            })
            .map(|one| one.name.clone())
            .collect()
    }

    pub fn open_merge(&mut self, pull: PullRef, strategy: Strategy, cx: &mut Context<Self>) {
        let who = match self
            .pulls
            .views
            .get(&pull)
            .map(|view| view.rights.of(kubiq_proto::providers::Action::Merge))
        {
            Some(Right::Allowed) => None,
            Some(Right::Ask(who)) => Some(who.clone()),
            _ => return,
        };
        let head = self.pull_head(&pull);
        self.show_items_dialog(
            ItemsDialog::Merge {
                pull,
                strategy,
                head,
                who,
            },
            cx,
        );
    }

    // ── the button of the dialog ────────────────────────────────────

    pub fn submit_items_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.items.dialog.clone() else {
            return;
        };
        if self.items.dialog_ask.is_some() {
            return;
        }
        self.close_dialog_menu(cx);
        match dialog {
            ItemsDialog::Confirm {
                item,
                write,
                owners,
                from,
                ..
            } => {
                self.items.dialog = None;
                self.send_item_write(item, write, Some(owners), from, cx);
            }
            ItemsDialog::ConfirmPull {
                pull, write, head, ..
            } => {
                self.items.dialog = None;
                self.send_pull_write(pull, write, head, true, cx);
            }
            ItemsDialog::PickState {
                item,
                options,
                picked,
                ..
            } => {
                self.items.dialog = None;
                if let Some(option) = options.get(picked) {
                    self.write_item(item, ItemWrite::State(option.id.clone()), cx);
                }
            }
            ItemsDialog::Work(held) => {
                let plan = held.plan();
                self.ask_from_dialog(
                    held.item,
                    |ask, item| ProvidersRequest::WorkOn { ask, item, plan },
                    cx,
                );
            }
            ItemsDialog::OpenPull(held) => {
                let (title, body) = self.dialog_text(cx);
                if title.trim().is_empty() {
                    return;
                }
                let (new, state) = held.plan(&title, &body);
                self.ask_from_dialog(
                    held.item,
                    |ask, item| ProvidersRequest::OpenPull {
                        ask,
                        item,
                        new: Box::new(new),
                        state,
                        owners: Some(held.owners),
                        revision: Some(held.revision),
                    },
                    cx,
                );
            }
            ItemsDialog::Finish(held) => {
                let plan = held.plan(&self.dialog_text(cx).1);
                self.ask_from_dialog(
                    held.item,
                    |ask, item| ProvidersRequest::Finish { ask, item, plan },
                    cx,
                );
            }
            ItemsDialog::Link { item, branch } => {
                self.ask_from_dialog(
                    item,
                    |ask, item| ProvidersRequest::LinkBranch {
                        ask,
                        item,
                        branch: Some(branch),
                    },
                    cx,
                );
            }
            ItemsDialog::Merge {
                pull,
                strategy,
                head,
                ..
            } => {
                self.items.dialog = None;
                // The dialog is the confirmation, so an *Ask* right does not ask twice.
                self.send_pull_write(pull, PullWrite::Merge { strategy }, head, true, cx);
            }
            ItemsDialog::New(held) => self.create_item(held, cx),
            ItemsDialog::Browse(held) => {
                let picks = held.picks();
                if !picks.is_empty() {
                    self.items.dialog = None;
                    self.browsed(held.purpose, picks, window, cx);
                }
            }
            ItemsDialog::Changed { task, .. } => {
                self.items.dialog = None;
                self.ask_providers(Ask::Items(ItemsAsk::Copy(task)), |ask| {
                    ProvidersRequest::KeepPlan { ask, task }
                });
            }
            ItemsDialog::Copy(held) => {
                let (push, pull) = held.plan();
                if push.is_empty() && pull.is_empty() {
                    return;
                }
                self.items.dialog = None;
                let task = held.task;
                self.ask_providers(Ask::Items(ItemsAsk::Copy(task)), |ask| {
                    ProvidersRequest::CopyMove {
                        ask,
                        task,
                        push,
                        pull,
                        owners: held.owners,
                        revision: held.revision,
                    }
                });
            }
            ItemsDialog::Publish { task, provider } => {
                self.items.dialog = None;
                self.ask_providers(Ask::Items(ItemsAsk::Copy(task)), |ask| {
                    ProvidersRequest::PublishTask {
                        ask,
                        task,
                        provider,
                    }
                });
            }
        }
        cx.notify();
    }

    fn create_item(&mut self, held: NewDialog, cx: &mut Context<Self>) {
        let (title, body) = self.dialog_text(cx);
        if title.trim().is_empty() {
            self.change_items_dialog(
                |dialog| {
                    if let ItemsDialog::New(held) = dialog {
                        held.untitled = true;
                    }
                },
                cx,
            );
            return;
        }
        let provider = held.provider;
        let ask = Ask::Items(ItemsAsk::Create(provider));
        if self.providers.asking.values().any(|one| *one == ask) {
            return;
        }
        let mut values = self
            .binding(provider)
            .map(|binding| binding.setup.new_values.clone())
            .unwrap_or_default();
        // A new item made under a filter must not vanish behind it. The filter is about the only
        // provider of the list.
        if self
            .only(&self.items_choice(cx))
            .is_some_and(|one| one.id == provider)
        {
            values.extend(self.items.fields.clone());
        }
        let new = held.plan(&title, &body, values);
        self.ask_providers(ask, |ask| ProvidersRequest::Create {
            ask,
            provider,
            new: Box::new(new),
            // The dialog makes no step, and only a step asks.
            confirmed: false,
            owners: None,
        });
    }

    /// The new item is at the provider: show it.
    pub(super) fn created(&mut self, view: ItemView, cx: &mut Context<Self>) {
        if matches!(self.items.dialog, Some(ItemsDialog::New(_))) {
            self.items.dialog = None;
        }
        let at = view.re();
        let key = self.item_key(&view);
        let label = self.provider_label(at.provider);
        self.items.learn(view);
        self.toast(
            crate::state::settings::Status::Ok,
            &format!("{key} created in {label}"),
            cx,
        );
        self.pick_item(at, cx);
        self.refresh_work(cx);
    }

    /// What a pick in the browser is for, as its caller said.
    fn browsed(
        &mut self,
        purpose: BrowseFor,
        picks: Vec<ItemRef>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match purpose {
            BrowseFor::Open => {
                self.show_work_tab(crate::state::items::WorkTab::Items, cx);
                self.pick_item(picks[0].clone(), cx);
            }
            BrowseFor::Work(way) => {
                self.workbench.new_mission = None;
                self.workbench.new_workspace = None;
                self.open_work_on(picks[0].clone(), way, cx);
            }
            BrowseFor::Context => self.give_items_as_context(&picks, window, cx),
        }
    }

    pub fn dialog_menu_open(&self, at: usize) -> bool {
        self.work_menu_open(WorkMenu::Dialog(at))
    }
}
