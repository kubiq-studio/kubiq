//! What the home page and the source editors share: which space has its code in view, the dialogs
//! that name a space, the copy, the package, and the split of a space with its code.
//!
//! The shell draws a [`Code`] in the place of the space in front, and puts [`overlay`] over
//! everything. A space has its code in view when the user asks for it. One that is put away stays,
//! with what is not saved in it.
//!
//! A space with a folder of its own is written as a project ([`Did::Project`]), so that an agent
//! works in the folder and may write into it.

use std::collections::HashMap;

use crate::theme::{self, Family, Role};
use crate::ui::kit::{self, ButtonStyle, Width, ghost_button, icon_button, mono};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    InteractiveElement, IntoElement, KeyBinding, ParentElement, PathPromptOptions, Pixels, Render,
    Styled, Subscription, Window, actions, canvas, div, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::resizable::{ResizableState, h_resizable, resizable_panel};
use gpui_component::{Icon, IconName, Sizable as _};
use kubiq_proto::ids::ProjectId;
use kubiq_spaces::permissions::short;
use kubiq_spaces::proto::InstanceId;
use kubiq_spaces::template::TEMPLATES;
use kubiq_spaces::work::{Kind, Packed, Place, Taken, WorkOp, WorkReply};

use crate::ui::spaces::editor::{After, SourceEditor, colour_tsx};
use crate::ui::spaces::hub::Hub;
use crate::ui::spaces::metrics::bytes;
use crate::ui::spaces::tone;

actions!(space_code, [SaveSource, CloseDialog]);

/// With less width than this the code stands alone, and the space behind it.
const NARROW: f32 = 760.;

/// What whoever holds a [`Code`] has to hear.
pub enum Did {
    /// A space came to the front.
    Opened,
    /// The list of spaces is another one.
    Listed,
    /// The folder of this space opens as a project, with its code beside it.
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
    File {
        instance: InstanceId,
    },
    Rename {
        instance: InstanceId,
        file: String,
    },
    Delete {
        instance: InstanceId,
        file: String,
    },
    /// A tab with changes is to close.
    Leave {
        instance: InstanceId,
        file: String,
    },
}

pub struct Code {
    pub hub: Entity<Hub>,
    /// The spaces with their code in view.
    editors: HashMap<InstanceId, Entity<SourceEditor>>,
    /// The spaces whose code the user put away.
    hidden: Vec<InstanceId>,
    /// The folder that the user picked last for a new space.
    folder: Option<String>,
    split: Entity<ResizableState>,
    /// The width that the last frame had. The docks of the window take some of it.
    width: Pixels,
    notice: Option<Notice>,
    dialog: Option<Dialog>,
    /// Why the dialog did not do it.
    refused: Option<String>,
    busy: bool,
    name: Entity<InputState>,
    focus: FocusHandle,
    _typed: Subscription,
}

impl EventEmitter<Did> for Code {}

/// The keys of the source editor and of the dialogs.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("secondary-s", SaveSource, Some("SpaceCode")),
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
) {
    let this = cx.weak_entity();
    hub.update(cx, |hub, _| {
        hub.ask(project, op, move |result, window, cx| {
            let _ = this.update(cx, |this, cx| then(this, result, window, cx));
        })
    });
}

/// Is a space of this kind written as a project of its own? One of the project in front, an example
/// and a package show their code where they are.
pub fn own_project(kind: Kind) -> bool {
    matches!(kind, Kind::Mine | Kind::Added)
}

/// An answer of another kind than the question has. The two halves are one build, so it is a fault.
pub fn odd() -> String {
    "The host gave an answer of another kind.".into()
}

impl Code {
    pub fn new(hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        colour_tsx();
        cx.observe_in(&hub, window, |this, hub, window, cx| {
            let (open, closing) = {
                let hub = hub.read(cx);
                let open: Vec<InstanceId> = hub.open.iter().map(|(id, _)| *id).collect();
                (open, hub.closing)
            };
            this.editors.retain(|id, _| open.contains(id));
            this.hidden.retain(|id| open.contains(id));
            if closing.is_some() && !this.focus.is_focused(window) {
                this.focus.focus(window, cx);
            }
            cx.notify();
        })
        .detach();
        let name = cx.new(|cx| InputState::new(window, cx));
        let typed = cx.subscribe_in(&name, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => this.confirm(window, cx),
            InputEvent::Change => {
                this.refused = None;
                cx.notify();
            }
            _ => {}
        });
        Code {
            hub,
            editors: HashMap::new(),
            hidden: Vec::new(),
            folder: None,
            split: cx.new(|_| ResizableState::default()),
            width: window.viewport_size().width,
            notice: None,
            dialog: None,
            refused: None,
            busy: false,
            name,
            focus: cx.focus_handle(),
            _typed: typed,
        }
    }

    pub fn shows(&self, instance: InstanceId) -> bool {
        self.editors.contains_key(&instance) && !self.hidden.contains(&instance)
    }

    /// The source editor of an open space. It is made when the code first comes into view.
    pub fn editor(&self, instance: InstanceId) -> Option<&Entity<SourceEditor>> {
        self.editors.get(&instance)
    }

    /// The mode came on the screen. The files may have changed while nobody looked.
    pub fn look_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let front = self.hub.read(cx).active;
        if let Some(id) = front.filter(|id| self.shows(*id)) {
            self.show(id, true, window, cx);
        }
    }

    /// Put the code of an open space beside it, or away. A hidden editor keeps its changes.
    pub fn show(
        &mut self,
        instance: InstanceId,
        shown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hidden.retain(|id| *id != instance);
        if !shown {
            self.hidden.push(instance);
        } else if let Some(editor) = self.editors.get(&instance) {
            editor.update(cx, |editor, cx| editor.refresh(cx));
        } else {
            let view = self
                .hub
                .read(cx)
                .open
                .iter()
                .find(|(id, _)| *id == instance);
            if let Some((_, view)) = view.cloned() {
                let (hub, code) = (self.hub.clone(), cx.weak_entity());
                let editor = cx.new(|cx| SourceEditor::new(hub, code, view, window, cx));
                self.editors.insert(instance, editor);
            }
        }
        cx.notify();
    }

    /// Open a space under the project in front and bring it forward. `code` puts its code beside it.
    pub fn open(&mut self, path: String, code: bool, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.hub.update(cx, |hub, cx| {
            let project = hub.project();
            hub.open(path, project, window, cx).read(cx).instance
        });
        if code {
            self.show(id, true, window, cx);
        }
        cx.emit(Did::Opened);
        cx.notify();
    }

    /// Show the code of a space where it is written: in its own project, or here.
    pub fn edit(
        &mut self,
        kind: Kind,
        name: String,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match own_project(kind) {
            true => cx.emit(Did::Project { name, path }),
            false => self.open(path, true, window, cx),
        }
    }

    /// Put a folder or a package of this machine on the list, and open it.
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
                    this.open(space.path, false, window, cx);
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
            Dialog::File { .. } | Dialog::Rename { .. } => "src/view.tsx",
            Dialog::Publish { .. } => "0.1.0",
            _ => "My space",
        };
        (self.dialog, self.refused, self.busy) = (Some(dialog), None, false);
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

    /// Publish from the list. The package has the files of the disk, so an open editor with changes
    /// stops it.
    pub fn publish_card(&mut self, name: &str, path: String, cx: &mut Context<Self>) {
        let hub = self.hub.read(cx);
        let mut of_path = hub.open.iter().filter(|(_, s)| s.read(cx).path == path);
        if of_path.any(|(id, _)| hub.unsaved(*id) > 0) {
            return self.fail(
                format!("The editor of {name} has changes that are not saved. Save them, then publish it."),
                cx,
            );
        }
        let project = hub.project();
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
                Ok(_) | Err(_) if this.asks() || this.hub.read(cx).closing.is_some() => {}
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

    /// Ask for the name of a new file, in the folder of the file that is open.
    pub fn ask_file(
        &mut self,
        instance: InstanceId,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begin(Dialog::File { instance }, folder, window, cx);
    }

    pub fn ask_rename(
        &mut self,
        instance: InstanceId,
        file: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = file.clone();
        self.begin(Dialog::Rename { instance, file }, &name, window, cx);
    }

    pub fn ask_delete(
        &mut self,
        instance: InstanceId,
        file: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.waits() {
            return;
        }
        self.dialog = Some(Dialog::Delete { instance, file });
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub fn ask_leave(
        &mut self,
        instance: InstanceId,
        file: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.waits() {
            return;
        }
        self.dialog = Some(Dialog::Leave { instance, file });
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// The host does what the dialog in front asked for. Nothing takes that back, so the dialog
    /// stays until the answer comes.
    fn waits(&self) -> bool {
        self.busy
            && matches!(
                self.dialog,
                Some(Dialog::New { .. } | Dialog::Clone { .. } | Dialog::Publish { .. })
            )
    }

    /// The user leaves the dialog. The question about a space that closes is over the one that
    /// waits.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        match self.waits() {
            true => self.hub.update(cx, |hub, cx| {
                hub.closing = None;
                cx.notify();
            }),
            false => self.dismiss(cx),
        }
    }

    /// Is a dialog in front?
    pub fn asks(&self) -> bool {
        self.dialog.is_some()
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        (self.dialog, self.refused, self.busy) = (None, None, false);
        self.hub.update(cx, |hub, cx| {
            hub.closing = None;
            cx.notify();
        });
        cx.notify();
    }

    /// Do what the dialog in front asks for.
    pub fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
            Some(Dialog::Rename { instance, file }) => {
                if let Some(editor) = self.editors.get(instance).cloned() {
                    self.busy = true;
                    let file = file.clone();
                    editor.update(cx, |editor, cx| editor.rename(file, name, cx));
                }
                return;
            }
            Some(Dialog::File { instance }) => {
                if let Some(editor) = self.editors.get(instance).cloned() {
                    self.busy = true;
                    editor.update(cx, |editor, cx| editor.create(name, window, cx));
                }
                return;
            }
            _ => return,
        };
        self.busy = true;
        cx.notify();
        ask(
            &self.hub.clone(),
            project,
            op,
            cx,
            |this, result, window, cx| {
                this.busy = false;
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
                        match own_project(space.kind) {
                            true => cx.emit(Did::Project {
                                name: space.name,
                                path: space.path,
                            }),
                            false => this.open(space.path, true, window, cx),
                        }
                    }
                    Ok(WorkReply::Packed(packed)) => {
                        this.dismiss(cx);
                        this.notice = Some(Notice::Packed(packed));
                        cx.emit(Did::Listed);
                    }
                    Ok(_) => this.refused = Some(odd()),
                    Err(why) => this.refused = Some(why),
                }
                cx.notify();
            },
        );
    }

    fn refuse_no_folder(&mut self, cx: &mut Context<Self>) {
        self.refused = Some("Choose the folder that the space goes into.".into());
        cx.notify();
    }

    /// The file was made or renamed, or why not.
    pub fn made(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        match result {
            Ok(()) => self.dismiss(cx),
            Err(why) => (self.busy, self.refused) = (false, Some(why)),
        }
        cx.notify();
    }
}

impl Render for Code {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let front = self.hub.read(cx).front().cloned();
        let id = self.hub.read(cx).active;
        let editor = id
            .filter(|id| self.shows(*id))
            .and_then(|id| self.editors.get(&id));
        let (width, this) = (self.width, cx.weak_entity());
        let measure = canvas(
            move |bounds, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    let width = bounds.size.width;
                    if std::mem::replace(&mut this.width, width) != width {
                        cx.notify();
                    }
                });
            },
            |_, _, _, _| {},
        );
        let measure = measure.absolute().size_full();
        div()
            .relative()
            .size_full()
            .child(measure)
            .map(|this| match (front, editor.cloned()) {
                (Some(_), Some(editor)) if width < px(NARROW) => this.child(editor),
                (Some(front), Some(editor)) => this.child(
                    h_resizable("space-split")
                        .with_state(&self.split)
                        .child(
                            resizable_panel()
                                .size(width * 0.5)
                                .size_range(px(340.)..px(4000.))
                                .child(editor),
                        )
                        .child(
                            resizable_panel()
                                .size_range(px(280.)..px(4000.))
                                .child(front),
                        ),
                ),
                (front, _) => this.children(front),
            })
    }
}

/// The strip under the tabs with what the last action did.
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
                            code.open(open.clone(), false, window, cx)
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

/// The dialog in front, over the whole of the mode. Escape closes it.
pub fn overlay(code: &Entity<Code>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let dialog = dialog(code, window, cx)?;
    let (this, focus) = (code.clone(), code.read(cx).focus.clone());
    Some(
        div()
            .absolute()
            .inset_0()
            .key_context("SpaceDialog")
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
            "The id `{}` was published before, and Kubiq does not know from which folder.",
            taken.id
        ),
    };
    format!(
        "{from} The package gets the data and the permissions of that space. Publish it only when it is the same space, for example after you moved it. Else change `id` in space.toml first."
    )
}

fn dialog(code: &Entity<Code>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let this = code.read(cx);
    if let Some(instance) = this.hub.read(cx).closing {
        let editor = this.editors.get(&instance)?.clone();
        let count = this.hub.read(cx).unsaved(instance);
        let hub = this.hub.clone();
        return Some(unsaved(
            code,
            "Close the space?",
            match count {
                1 => "One file has changes that are not saved.".into(),
                n => format!("{n} files have changes that are not saved."),
            },
            move |window, cx| editor.update(cx, |e, cx| e.save_all(After::Close, window, cx)),
            move |_, cx| hub.update(cx, |hub, cx| hub.close_now(instance, cx)),
            window,
        ));
    }
    let (confirm, dismiss) = (code.clone(), code.clone());
    let confirm = move |window: &mut Window, cx: &mut App| {
        confirm.update(cx, |code, cx| code.confirm(window, cx))
    };
    let dismiss =
        move |_: &mut Window, cx: &mut App| dismiss.update(cx, |code, cx| code.cancel(cx));
    let ready = !this.busy && !this.name.read(cx).value().trim().is_empty();
    let refused = this.refused.clone();
    let note = |text: &str| Some(refused.clone().unwrap_or_else(|| text.to_string()));
    match this.dialog.as_ref()? {
        Dialog::Leave { instance, file } => {
            let editor = this.editors.get(instance)?.clone();
            let (discarding, saved, gone) = (editor.clone(), file.clone(), file.clone());
            Some(unsaved(
                code,
                "Close the file?",
                format!("`{file}` has changes that are not saved."),
                move |window, cx| {
                    editor.update(cx, |e, cx| e.save_and_leave(&saved, window, cx));
                },
                move |_, cx| discarding.update(cx, |e, cx| e.leave(&gone, cx)),
                window,
            ))
        }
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
        Dialog::Publish { taken, .. } => Some(kit::prompt_modal(
            "space-publish",
            "Publish the space",
            note(&match (this.busy, taken) {
                (true, _) => "The check and the tests run. The dialog closes when the package is in the registry\u{2026}".into(),
                (false, Some(taken)) => same_space(taken),
                (false, None) => "Kubiq checks and tests the space, writes the version into its manifest, and puts a signed package into your registry. A published version never changes.".to_string(),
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
        Dialog::File { .. } => Some(kit::prompt_modal(
            "space-file",
            "New file",
            note("The path starts at the folder of the space. Folders that are not there are made.").as_deref(),
            "Path",
            &this.name,
            "Create",
            ready,
            confirm,
            dismiss,
            window,
            cx,
        )),
        Dialog::Rename { file, .. } => Some(kit::prompt_modal(
            "space-rename",
            "Rename the file",
            note(&format!("`{file}` gets this path. Other files that import it do not change."))
                .as_deref(),
            "Path",
            &this.name,
            "Rename",
            ready,
            confirm,
            dismiss,
            window,
            cx,
        )),
        Dialog::Delete { instance, file } => {
            let editor = this.editors.get(instance)?.clone();
            let (code, gone) = (code.clone(), file.clone());
            Some(kit::confirm_modal(
                "space-delete",
                "Delete the file?",
                &format!("`{file}` is deleted from the disk."),
                "Delete",
                true,
                move |_, cx| {
                    code.update(cx, |code, cx| code.dismiss(cx));
                    editor.update(cx, |editor, cx| editor.delete(gone.clone(), cx));
                },
                dismiss,
                window,
            ))
        }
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
                .child(ghost_button(
                    "space-new-choose",
                    Some(IconName::FolderOpen),
                    "Choose\u{2026}",
                    move |_, window, cx| {
                        choose.update(cx, |code, cx| code.choose_folder(window, cx))
                    },
                )),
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

/// Changes would be lost: save them, throw them away, or stay.
fn unsaved(
    code: &Entity<Code>,
    title: &str,
    text: String,
    save: impl Fn(&mut Window, &mut App) + 'static,
    discard: impl Fn(&mut Window, &mut App) + 'static,
    window: &Window,
) -> AnyElement {
    let (cancel, dismiss, after_save, after) =
        (code.clone(), code.clone(), code.clone(), code.clone());
    let footer = div()
        .flex()
        .items_center()
        .gap_2()
        .child(ghost_button(
            "unsaved-cancel",
            None,
            "Cancel",
            move |_, _, cx| cancel.update(cx, |code, cx| code.cancel(cx)),
        ))
        .child(kit::text_button(
            "unsaved-discard",
            ButtonStyle::Danger,
            None,
            "Discard",
            move |_, window, cx| {
                after.update(cx, |code, cx| code.cancel(cx));
                discard(window, cx)
            },
        ))
        .child(kit::primary_button(
            "unsaved-save",
            None,
            "Save",
            move |_, window, cx| {
                after_save.update(cx, |code, cx| code.cancel(cx));
                save(window, cx)
            },
        ))
        .into_any_element();
    kit::modal(
        "space-unsaved",
        theme::warning(),
        title,
        div()
            .pt_3()
            .child(kit::modal_note(&text))
            .into_any_element(),
        footer,
        move |_, cx| dismiss.update(cx, |code, cx| code.cancel(cx)),
        window,
    )
}
