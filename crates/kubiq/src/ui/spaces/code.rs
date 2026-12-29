//! What the home page and the tabs of the spaces share: the dialogs that name a space, the copy, the
//! package, and what the last action has to say.
//!
//! The window draws [`overlay`] over everything. The files of a space are written in the IDE, as the
//! files of any other project ([`Did::Project`]).

use crate::theme::{self, Family, Role};
use crate::ui::kit::{self, Width, ghost_button, icon_button, mono};
use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    InteractiveElement, IntoElement, KeyBinding, ParentElement, PathPromptOptions, Styled,
    Subscription, Window, actions, div, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{Icon, IconName, Sizable as _};
use kubiq_proto::ids::ProjectId;
use kubiq_spaces::permissions::short;
use kubiq_spaces::proto::InstanceId;
use kubiq_spaces::template::TEMPLATES;
use kubiq_spaces::work::{Kind, Packed, Place, Progress, Step, Taken, WorkOp, WorkReply};

use crate::ui::spaces::hub::Hub;
use crate::ui::spaces::metrics::bytes;
use crate::ui::spaces::tone;
use crate::ui::spaces::view::Wish;

actions!(space_code, [CloseDialog]);

/// What whoever holds a [`Code`] has to hear.
pub enum Did {
    /// The list of spaces is another one.
    Listed,
    /// The files of this space open in the IDE, in the project that holds them.
    Project { name: String, path: String },
    /// The user wants an agent to work on this space.
    Agent { name: String, path: String },
}

/// What the last action has to say. It stays until the next one or until it is dismissed.
enum Notice {
    Packed(Packed),
    Note(String),
    Failed(String),
}

enum Dialog {
    New {
        template: usize,
        place: Place,
    },
    Clone {
        path: String,
        project: Option<ProjectId>,
        place: Place,
    },
    /// The name is the version.
    Publish {
        path: String,
        project: Option<ProjectId>,
        /// The dialog says it, so a publish from there agrees to it.
        taken: Option<Taken>,
    },
}

/// A publish that the host works on.
struct Run {
    ticket: u64,
    progress: Option<Progress>,
    /// The user cancelled it, and the answer has not come yet.
    stopping: bool,
}

pub struct Code {
    pub hub: Entity<Hub>,
    /// The menu of each open space asks through these.
    wishes: Vec<(InstanceId, Subscription)>,
    /// The folder that the user picked last for a new space.
    folder: Option<String>,
    notice: Option<Notice>,
    dialog: Option<Dialog>,
    /// Why the dialog did not do it.
    refused: Option<String>,
    busy: bool,
    run: Option<Run>,
    name: Entity<InputState>,
    focus: FocusHandle,
    _typed: Subscription,
}

impl EventEmitter<Did> for Code {}

/// The key context of a dialog that Escape closes.
pub(crate) const DIALOG: &str = "SpaceDialog";

/// The keys of the dialogs.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", CloseDialog, Some("SpaceDialog")),
        KeyBinding::new("escape", CloseDialog, Some("SpaceDialog > Input")),
    ]);
}

/// Ask the host about the spaces of a project, and give the answer to `this` if it is still there.
pub fn ask<T: 'static>(
    hub: &Entity<Hub>,
    project: Option<ProjectId>,
    op: WorkOp,
    cx: &mut Context<T>,
    then: impl FnOnce(&mut T, Result<WorkReply, String>, &mut Window, &mut Context<T>) + 'static,
) -> u64 {
    let this = cx.weak_entity();
    hub.update(cx, |hub, _| {
        hub.ask(project, op, move |result, window, cx| {
            let _ = this.update(cx, |this, cx| then(this, result, window, cx));
        })
    })
}

/// An answer of another kind than the question has. The two halves are one build, so it is a fault.
pub fn odd() -> String {
    "The host gave an answer of another kind.".into()
}

impl Code {
    pub fn new(hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&hub, |this, hub, cx| {
            this.listen(&hub, cx);
            cx.notify();
        })
        .detach();
        let name = cx.new(|cx| InputState::new(window, cx));
        let typed = cx.subscribe_in(&name, window, |this, _, event, _, cx| match event {
            InputEvent::PressEnter { .. } => this.confirm(cx),
            InputEvent::Change => {
                this.refused = None;
                cx.notify();
            }
            _ => {}
        });
        Code {
            hub,
            wishes: Vec::new(),
            folder: None,
            notice: None,
            dialog: None,
            refused: None,
            busy: false,
            run: None,
            name,
            focus: cx.focus_handle(),
            _typed: typed,
        }
    }

    /// Do what the menu of an open space asks for.
    fn listen(&mut self, hub: &Entity<Hub>, cx: &mut Context<Self>) {
        let open = hub.read(cx).open.clone();
        self.wishes
            .retain(|(id, _)| open.iter().any(|(o, _)| o == id));
        for (id, view) in open {
            if self.wishes.iter().any(|(w, _)| *w == id) {
                continue;
            }
            let heard = cx.subscribe(&view, |this, view, wish: &Wish, cx| {
                let (name, path) = (view.read(cx).name(), view.read(cx).path.clone());
                match wish {
                    Wish::Edit => this.edit(name, path, cx),
                    Wish::Agent => this.ask_agent(name, path, cx),
                    Wish::Publish => {
                        let project = view.read(cx).opened_in;
                        this.publish(&name, path, project, cx)
                    }
                }
            });
            self.wishes.push((id, heard));
        }
    }

    /// Open a space under a project and bring it forward.
    pub fn open(
        &mut self,
        path: String,
        project: Option<ProjectId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hub.update(cx, |hub, cx| {
            hub.open(path, project, window, cx);
        });
        cx.notify();
    }

    /// Show the files of a space in the IDE.
    pub fn edit(&mut self, name: String, path: String, cx: &mut Context<Self>) {
        cx.emit(Did::Project { name, path });
    }

    /// Put a folder or a package of this machine on the list, and open it. A folder opens as a
    /// project.
    pub fn add(&mut self, path: String, cx: &mut Context<Self>) {
        ask(
            &self.hub.clone(),
            None,
            WorkOp::Add { path },
            cx,
            |this, result, window, cx| match result {
                Ok(WorkReply::Space { space, .. }) => {
                    this.notice = None;
                    cx.emit(Did::Listed);
                    match space.kind {
                        Kind::Package => {
                            let project = this.hub.read(cx).project();
                            this.open(space.path, project, window, cx)
                        }
                        _ => this.edit(space.name, space.path, cx),
                    }
                }
                Ok(_) => this.fail(odd(), cx),
                Err(why) => this.fail(why, cx),
            },
        );
    }

    pub fn forget(&mut self, path: String, cx: &mut Context<Self>) {
        ask(
            &self.hub.clone(),
            None,
            WorkOp::Forget { path },
            cx,
            |this, result, _, cx| match result {
                Ok(_) => cx.emit(Did::Listed),
                Err(why) => this.fail(why, cx),
            },
        );
    }

    pub fn ask_agent(&mut self, name: String, path: String, cx: &mut Context<Self>) {
        cx.emit(Did::Agent { name, path });
    }

    pub fn say(&mut self, text: String, cx: &mut Context<Self>) {
        self.notice = Some(Notice::Note(text));
        cx.notify();
    }

    pub fn fail(&mut self, why: String, cx: &mut Context<Self>) {
        self.notice = Some(Notice::Failed(why));
        cx.notify();
    }

    fn begin(&mut self, dialog: Dialog, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.waits() {
            return;
        }
        let hint = match dialog {
            Dialog::Publish { .. } => "0.1.0",
            _ => "My space",
        };
        (self.dialog, self.refused, self.busy) = (Some(dialog), None, false);
        self.run = None;
        self.name.update(cx, |input, cx| {
            input.set_placeholder(hint, window, cx);
            input.set_value(name.to_string(), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub fn ask_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let new = Dialog::New {
            template: 0,
            place: self.own_folder(cx),
        };
        self.begin(new, "", window, cx);
    }

    pub fn ask_clone(
        &mut self,
        path: String,
        project: Option<ProjectId>,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = format!("{name} copy");
        let place = self.own_folder(cx);
        let clone = Dialog::Clone {
            path,
            project,
            place,
        };
        self.begin(clone, &name, window, cx);
    }

    /// Where a space with a folder of its own goes. The text is empty until there is a folder.
    fn own_folder(&self, cx: &App) -> Place {
        let beside = || self.hub.read(cx).beside.clone();
        Place::Folder(self.folder.clone().or_else(beside).unwrap_or_default())
    }

    /// Change where the new space of the dialog goes.
    fn put(&mut self, to: Place, cx: &mut Context<Self>) {
        if let Some(Dialog::New { place, .. } | Dialog::Clone { place, .. }) = &mut self.dialog {
            *place = to;
            self.refused = None;
            cx.notify();
        }
    }

    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(path) = paths.first() {
                    let path = path.to_string_lossy().into_owned();
                    this.folder = Some(path.clone());
                    this.put(Place::Folder(path), cx);
                }
            });
        })
        .detach();
    }

    /// Publish the folder of a space. The package has the files of the disk, so an editor with
    /// changes stops it.
    pub fn publish(
        &mut self,
        name: &str,
        path: String,
        project: Option<ProjectId>,
        cx: &mut Context<Self>,
    ) {
        if self.hub.read(cx).has_unsaved(&path) {
            return self.fail(
                format!(
                    "{name} has files with changes that are not saved. Save them, then publish it."
                ),
                cx,
            );
        }
        self.ask_publish(path, project, cx)
    }

    /// Ask for the version to publish. The one that is there fits the registry.
    pub fn ask_publish(
        &mut self,
        path: String,
        project: Option<ProjectId>,
        cx: &mut Context<Self>,
    ) {
        let op = WorkOp::Next { path: path.clone() };
        ask(
            &self.hub.clone(),
            project,
            op,
            cx,
            move |this, result, window, cx| match result {
                // The user opened another dialog in the meantime, and it stays.
                Ok(_) | Err(_) if this.asks() => {}
                Ok(WorkReply::Next { version, taken }) => {
                    let publish = Dialog::Publish {
                        path,
                        project,
                        taken,
                    };
                    this.begin(publish, &version, window, cx);
                }
                Ok(_) => this.fail(odd(), cx),
                Err(why) => this.fail(why, cx),
            },
        );
    }

    /// The host does what the dialog in front asked for, so the dialog stays until the answer comes.
    fn waits(&self) -> bool {
        self.busy && self.dialog.is_some()
    }

    /// The user leaves the dialog. A publish that runs is stopped, and the dialog goes with the
    /// answer. The host makes a new space at once, and nothing takes that back.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.waits() {
            return self.dismiss(cx);
        }
        if let Some(run) = self.run.as_mut().filter(|run| !run.stopping) {
            run.stopping = true;
            let ticket = run.ticket;
            self.hub.update(cx, |hub, _| hub.stop(ticket));
            cx.notify();
        }
    }

    /// Is a dialog in front?
    pub fn asks(&self) -> bool {
        self.dialog.is_some()
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        (self.dialog, self.refused, self.busy) = (None, None, false);
        self.run = None;
        cx.notify();
    }

    /// Do what the dialog in front asks for.
    pub fn confirm(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        if self.busy || name.is_empty() {
            return;
        }
        let front = self.hub.read(cx).project();
        let (project, op) = match &self.dialog {
            Some(Dialog::New { template, place }) => {
                if *place == Place::Folder(String::new()) {
                    return self.refuse_no_folder(cx);
                }
                let op = WorkOp::New {
                    name,
                    template: TEMPLATES[*template].into(),
                    place: place.clone(),
                };
                (front, op)
            }
            Some(Dialog::Clone {
                path,
                project,
                place,
            }) => {
                if *place == Place::Folder(String::new()) {
                    return self.refuse_no_folder(cx);
                }
                let op = WorkOp::Clone {
                    path: path.clone(),
                    name,
                    place: place.clone(),
                };
                // Into the project in front, and not the one that has the original.
                (front.or(*project), op)
            }
            Some(Dialog::Publish {
                path,
                project,
                taken,
            }) => {
                let op = WorkOp::Publish {
                    path: path.clone(),
                    version: name,
                    agreed: taken.as_ref().map(|t| t.id.clone()),
                };
                (*project, op)
            }
            None => return,
        };
        let publishes = matches!(self.dialog, Some(Dialog::Publish { .. }));
        (self.busy, self.refused) = (true, None);
        cx.notify();
        let ticket = ask(&self.hub.clone(), project, op, cx, |this, result, _, cx| {
            (this.busy, this.run) = (false, None);
            match result {
                Ok(WorkReply::Space { space, left_out }) => {
                    this.dismiss(cx);
                    this.notice = (!left_out.is_empty()).then(|| {
                        Notice::Note(format!(
                            "The copy has no {}. These are links that lead out of the space, or to a folder.",
                            left_out.join(", ")
                        ))
                    });
                    cx.emit(Did::Listed);
                    this.edit(space.name, space.path, cx);
                }
                Ok(WorkReply::Packed(packed)) => {
                    this.dismiss(cx);
                    this.notice = Some(Notice::Packed(packed));
                    cx.emit(Did::Listed);
                }
                Ok(WorkReply::Cancelled) => this.dismiss(cx),
                Ok(_) => this.refused = Some(odd()),
                Err(why) => this.refused = Some(why),
            }
            cx.notify();
        });
        if publishes {
            self.run = Some(Run {
                ticket,
                progress: None,
                stopping: false,
            });
            let this = cx.weak_entity();
            let heard = move |progress, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    if let Some(run) = this.run.as_mut().filter(|run| run.ticket == ticket) {
                        run.progress = Some(progress);
                        cx.notify();
                    }
                });
            };
            self.hub.update(cx, |hub, _| hub.hear(ticket, heard));
        }
    }

    /// How far the publish is that runs now: the part that is done, from 0 to 1.
    pub fn published(&self) -> Option<f32> {
        let run = self.run.as_ref()?;
        let part = |p: &Progress| p.done as f32 / p.total.max(1) as f32;
        Some(run.progress.as_ref().map(part).unwrap_or_default())
    }

    fn refuse_no_folder(&mut self, cx: &mut Context<Self>) {
        self.refused = Some("Choose the folder that the space goes into.".into());
        cx.notify();
    }
}

/// The strip over a page with what the last action did.
pub fn notice(code: &Entity<Code>, cx: &App) -> Option<AnyElement> {
    let notice = code.read(cx).notice.as_ref()?;
    let (edge, fill, icon) = match notice {
        Notice::Packed(_) => (
            theme::success(),
            theme::success_soft(),
            tone::icon("package-check").or_else(|| tone::icon("package")),
        ),
        Notice::Note(_) => (theme::info(), theme::info_soft(), None),
        Notice::Failed(_) => (
            theme::danger(),
            theme::danger_soft(),
            Some(Icon::new(IconName::TriangleAlert)),
        ),
    };
    let body = theme::font(Family::Chrome, Role::Body);
    let strip = div()
        .flex_none()
        .flex()
        .items_center()
        .gap_2()
        .pl_3()
        .pr_2()
        .py_1()
        .bg(fill)
        .border_l(px(theme::accent_edge()))
        .border_color(edge)
        .children(icon.map(|i| i.with_size(theme::icon_md()).flex_none().text_color(edge)));
    let words = |text: String| {
        div()
            .flex_1()
            .min_w(px(0.))
            .text_size(body)
            .text_color(theme::text())
            .child(text)
    };
    let strip = match notice {
        Notice::Note(text) | Notice::Failed(text) => strip.child(words(text.clone())),
        Notice::Packed(packed) => {
            let (open, path) = (packed.path.clone(), packed.path.clone());
            let opener = code.clone();
            strip
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(body)
                                .text_color(theme::text())
                                .child(format!(
                                    "{} {} is in the registry: {} files and {}, {}.",
                                    packed.name,
                                    packed.version,
                                    packed.files,
                                    bytes(packed.bytes),
                                    match &packed.signer {
                                        Some(key) => format!("signed with key {}", short(key)),
                                        None => "not signed".into(),
                                    }
                                )),
                        )
                        .child(kit::elided_middle(
                            "packed-path",
                            packed.path.clone(),
                            theme::text_muted(),
                            theme::font(Family::Content, Role::Meta),
                        ))
                        .child(
                            mono(format!("sha256 {}", packed.sha256), theme::text_faint())
                                .text_size(theme::font(Family::Content, Role::Meta))
                                .truncate(),
                        ),
                )
                .child(kit::secondary_button(
                    "packed-open",
                    None,
                    "Open it",
                    move |_, window, cx| {
                        opener.update(cx, |code, cx| {
                            code.notice = None;
                            let project = code.hub.read(cx).project();
                            code.open(open.clone(), project, window, cx)
                        })
                    },
                ))
                .child(ghost_button(
                    "packed-copy",
                    Some(IconName::Copy),
                    "Copy path",
                    move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(path.clone())),
                ))
        }
    };
    let code = code.clone();
    Some(
        strip
            .child(icon_button(
                "notice-close",
                IconName::Close,
                "Dismiss",
                false,
                move |_, _, cx| {
                    code.update(cx, |code, cx| {
                        code.notice = None;
                        cx.notify();
                    })
                },
            ))
            .into_any_element(),
    )
}

/// The dialog in front, over the whole of the window. Escape closes it.
pub fn overlay(code: &Entity<Code>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let dialog = dialog(code, window, cx)?;
    let (this, focus) = (code.clone(), code.read(cx).focus.clone());
    Some(
        div()
            .absolute()
            .inset_0()
            .key_context(DIALOG)
            .track_focus(&focus)
            .on_action(move |_: &CloseDialog, _, cx| this.update(cx, |code, cx| code.cancel(cx)))
            .child(dialog)
            .into_any_element(),
    )
}

/// What a publish under the id of another folder means.
fn same_space(taken: &Taken) -> String {
    let from = match &taken.folder {
        Some(folder) => format!(
            "The id `{}` was published from {folder}, and this is another folder.",
            taken.id
        ),
        None => format!(
            "The id `{}` was published before, from an unknown folder.",
            taken.id
        ),
    };
    format!(
        "{from} The package gets the data and the permissions of that space. Publish it only when it is the same space, for example after you moved it. Else change `id` in space.toml first."
    )
}

fn dialog(code: &Entity<Code>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let this = code.read(cx);
    let (confirm, dismiss) = (code.clone(), code.clone());
    let confirm =
        move |_: &mut Window, cx: &mut App| confirm.update(cx, |code, cx| code.confirm(cx));
    let dismiss =
        move |_: &mut Window, cx: &mut App| dismiss.update(cx, |code, cx| code.cancel(cx));
    let ready = !this.busy && !this.name.read(cx).value().trim().is_empty();
    let refused = this.refused.clone();
    let note = |text: &str| Some(refused.clone().unwrap_or_else(|| text.to_string()));
    match this.dialog.as_ref()? {
        Dialog::Clone { place, .. } => {
            let place = place.clone();
            let body = div()
                .pt_3()
                .flex()
                .flex_col()
                .gap_3()
                .child(kit::modal_note(note("The copy has an id of its own, so it shares no data and no permissions with this one.").as_deref().unwrap_or_default()))
                .child(name_field(&this.name, window, cx))
                .child(place_field(code, &place, cx))
                .into_any_element();
            let footer = footer("Clone", ready, confirm, dismiss.clone());
            Some(kit::modal(
                "space-clone",
                theme::accent(),
                "Clone the space",
                body,
                footer,
                dismiss,
                window,
            ))
        }
        Dialog::Publish { .. } if this.run.is_some() => {
            let run = this.run.as_ref()?;
            Some(kit::modal(
                "space-publish",
                theme::accent(),
                "Publish the space",
                publish_progress(run),
                stop_button(run.stopping, dismiss.clone()),
                dismiss,
                window,
            ))
        }
        Dialog::Publish { taken, .. } => Some(kit::prompt_modal(
            "space-publish",
            "Publish the space",
            note(&match taken {
                Some(taken) => same_space(taken),
                None => "Kubiq checks and tests the space, writes the version into its manifest, and puts a signed package into your registry. A published version never changes.".to_string(),
            })
            .as_deref(),
            "Version",
            &this.name,
            match taken {
                Some(_) => "Publish as the same space",
                None => "Publish",
            },
            ready,
            confirm,
            dismiss,
            window,
            cx,
        )),
        Dialog::New { template, place } => {
            let (template, place) = (*template, place.clone());
            let pick = code.clone();
            let body = div()
                .pt_3()
                .flex()
                .flex_col()
                .gap_3()
                .children(refused.as_deref().map(kit::modal_note))
                .child(name_field(&this.name, window, cx))
                .child(field(
                    "Starts as",
                    kit::choice_group(
                        "space-new-template",
                        // In the order of `TEMPLATES`.
                        &[
                            ("Form", Some("Kubiq draws A2UI components")),
                            ("Canvas", Some("Nodes and edges that the user moves")),
                            ("Page", Some("HTML, CSS and a script of the page")),
                            ("NSH view", Some("TSX that Kubiq draws, on GPUI Fast only")),
                        ],
                        template,
                        true,
                        move |ix, _, cx| {
                            pick.update(cx, |code, cx| {
                                if let Some(Dialog::New { template, .. }) = &mut code.dialog {
                                    *template = ix;
                                    cx.notify();
                                }
                            })
                        },
                    ),
                ))
                .child(place_field(code, &place, cx))
                .into_any_element();
            let footer = footer("Create", ready, confirm, dismiss.clone());
            Some(kit::modal(
                "space-new",
                theme::accent(),
                "New space",
                body,
                footer,
                dismiss,
                window,
            ))
        }
    }
}

/// A row of a dialog: what it is, over its control.
fn field(label: &'static str, control: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(theme::text_muted())
                .child(label),
        )
        .child(control)
}

fn name_field(name: &Entity<InputState>, window: &Window, cx: &App) -> gpui::Div {
    let input = kit::text_field("space-new-name", name, Width::Fill, window, cx);
    field("Name", input)
}

/// Where a new space goes: into a folder of its own that opens as a project, or into the project in
/// front.
fn place_field(code: &Entity<Code>, place: &Place, cx: &App) -> gpui::Div {
    let in_project = code.read(cx).hub.read(cx).project().is_some();
    let (put, choose) = (code.clone(), code.clone());
    let group = kit::choice_group(
        "space-new-place",
        &[
            (
                "Its own folder",
                Some("A project of its own, that you can keep in Git"),
            ),
            (
                "This project",
                Some(match in_project {
                    true => "The folder `spaces/` of the project",
                    false => "No project is open",
                }),
            ),
        ],
        usize::from(*place == Place::Project),
        in_project,
        move |ix, _, cx| {
            put.update(cx, |code, cx| {
                let place = match ix {
                    0 => code.own_folder(cx),
                    _ => Place::Project,
                };
                code.put(place, cx);
            })
        },
    );
    let row = match place {
        Place::Folder(folder) => Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w(px(0.)).child(kit::elided_middle(
                    "space-new-folder",
                    match folder.is_empty() {
                        true => "No folder yet".to_string(),
                        false => format!("In {folder}"),
                    },
                    theme::text_muted(),
                    theme::font(Family::Content, Role::Meta),
                )))
                .children((!crate::IN_PAGE).then(|| {
                    ghost_button(
                        "space-new-choose",
                        Some(IconName::FolderOpen),
                        "Choose\u{2026}",
                        move |_, window, cx| {
                            choose.update(cx, |code, cx| code.choose_folder(window, cx))
                        },
                    )
                })),
        ),
        _ => None,
    };
    field("Goes into", group).children(row)
}

fn footer(
    label: &'static str,
    ready: bool,
    confirm: impl Fn(&mut Window, &mut App) + 'static,
    cancel: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(ghost_button(
            "space-new-cancel",
            None,
            "Cancel",
            move |_, window, cx| cancel(window, cx),
        ))
        .child(kit::primary_button_if(
            "space-new-create",
            None,
            label,
            ready,
            "Give the space a name",
            move |_, window, cx| confirm(window, cx),
        ))
        .into_any_element()
}

/// What the host does now for a publish, over a bar of the whole.
fn publish_progress(run: &Run) -> AnyElement {
    let words = match run.progress.as_ref().map(|p| p.step) {
        _ if run.stopping => "Stopping\u{2026}",
        None | Some(Step::Check) => "Checking the space\u{2026}",
        Some(Step::Test) => "Running the tests\u{2026}",
        Some(Step::Pack) => "Making the package\u{2026}",
        Some(Step::Sign) => "Signing the package\u{2026}",
    };
    let (done, total) = run.progress.as_ref().map_or((0, 0), |p| (p.done, p.total));
    let line = |ink, text: String| {
        div()
            .text_size(theme::font(Family::Chrome, Role::Body))
            .text_color(ink)
            .child(text)
    };
    div()
        .pt_3()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .justify_between()
                .child(line(theme::text(), words.into()))
                .children(
                    (total > 0).then(|| line(theme::text_faint(), format!("{done} of {total}"))),
                ),
        )
        .child(kit::meter(
            done as f32 / total.max(1) as f32,
            theme::accent(),
        ))
        .into_any_element()
}

fn stop_button(stopping: bool, stop: impl Fn(&mut Window, &mut App) + 'static) -> AnyElement {
    kit::ghost_button_if(
        "space-publish-stop",
        None,
        "Cancel",
        !stopping,
        "Stopping the publish",
        move |_, window, cx| stop(window, cx),
    )
    .into_any_element()
}
