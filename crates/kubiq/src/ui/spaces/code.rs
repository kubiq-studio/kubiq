//! What the home page and the source editors share: which space has its code in view, the dialogs
//! that name a space, the copy, the package, and the split of a space with its code.
//!
//! The shell draws a [`Code`] in the place of the space in front, and puts [`overlay`] over
//! everything. Only the Space IDE has the code in view. In Spaces the editors stay, with what is not
//! saved in them.

use std::collections::HashMap;

use crate::theme::{self, Family, Role};
use crate::ui::kit::{self, ButtonStyle, Width, ghost_button, icon_button, mono};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    InteractiveElement, IntoElement, KeyBinding, ParentElement, Pixels, Render, Styled,
    Subscription, Window, actions, canvas, div, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::resizable::{ResizableState, h_resizable, resizable_panel};
use gpui_component::{Icon, IconName, Sizable as _};
use kubiq_proto::ids::ProjectId;
use kubiq_spaces::proto::InstanceId;
use kubiq_spaces::template::TEMPLATES;
use kubiq_spaces::work::{Packed, Place, WorkOp, WorkReply};

use crate::ui::spaces::editor::{After, SourceEditor, colour_tsx};
use crate::ui::spaces::hub::Hub;
use crate::ui::spaces::metrics::bytes;
use crate::ui::spaces::tone;

actions!(space_code, [SaveSource, CloseDialog]);

/// With less width than this the code stands alone, and the space behind it.
const NARROW: f32 = 760.;

/// What whoever holds a [`Code`] has to hear.
pub enum Did {
    /// A space came to the front, for its code or to run.
    Opened { code: bool },
    /// The list of spaces is another one.
    Listed,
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
    /// The Space IDE is on the screen.
    ide: bool,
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
            this.attend(window, cx);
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
            ide: false,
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
        self.ide && self.editors.contains_key(&instance) && !self.hidden.contains(&instance)
    }

    /// The source editor of an open space. It is made when the Space IDE first shows the space.
    pub fn editor(&self, instance: InstanceId) -> Option<&Entity<SourceEditor>> {
        self.editors.get(&instance)
    }

    /// The Space IDE came on the screen, or left it.
    pub fn set_ide(&mut self, ide: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.ide = ide;
        let front = self.hub.read(cx).active;
        if let Some(id) = front.filter(|id| self.shows(*id)) {
            // The files may have changed while nobody looked.
            self.show(id, true, window, cx);
        }
        self.attend(window, cx);
        cx.notify();
    }

    /// In the Space IDE the space in front has its code beside it, until the user puts it away.
    fn attend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let front = self.hub.read(cx).active.filter(|_| self.ide);
        let new = |id: &InstanceId| !self.editors.contains_key(id) && !self.hidden.contains(id);
        if let Some(id) = front.filter(new) {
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

    /// Open a space under the project in front and bring it forward. `code` takes the window to the
    /// Space IDE.
    pub fn open(&mut self, path: String, code: bool, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.hub.update(cx, |hub, cx| {
            let project = hub.project();
            hub.open(path, project, window, cx).read(cx).instance
        });
        if code {
            self.hidden.retain(|hidden| *hidden != id);
        }
        self.attend(window, cx);
        cx.emit(Did::Opened { code });
        cx.notify();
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

    pub fn pack(&mut self, path: String, project: Option<ProjectId>, cx: &mut Context<Self>) {
        self.say("Making the package\u{2026}".into(), cx);
        ask(
            &self.hub.clone(),
            project,
            WorkOp::Pack { path },
            cx,
            |this, result, _, cx| match result {
                Ok(WorkReply::Packed(packed)) => {
                    this.notice = Some(Notice::Packed(packed));
                    cx.emit(Did::Listed);
                    cx.notify();
                }
                Ok(_) => this.fail(odd(), cx),
                Err(why) => this.fail(format!("There is no package. {why}"), cx),
            },
        );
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
        let hint = match dialog {
            Dialog::File { .. } | Dialog::Rename { .. } => "src/view.tsx",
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
            place: Place::Library,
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
        self.begin(Dialog::Clone { path, project }, &name, window, cx);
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
        self.dialog = Some(Dialog::Leave { instance, file });
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        (self.dialog, self.refused, self.busy) = (None, None, false);
        self.hub.update(cx, |hub, cx| {
            hub.closing = None;
            cx.notify();
        });
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        if self.busy || name.is_empty() {
            return;
        }
        let front = self.hub.read(cx).project();
        let (project, op) = match &self.dialog {
            Some(Dialog::New { template, place }) => {
                let op = WorkOp::New {
                    name,
                    template: TEMPLATES[*template].into(),
                    place: *place,
                };
                (front, op)
            }
            Some(Dialog::Clone { path, project }) => {
                let op = WorkOp::Clone {
                    path: path.clone(),
                    name,
                    place: Place::Library,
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
                        this.open(space.path, true, window, cx);
                    }
                    Ok(_) => this.refused = Some(odd()),
                    Err(why) => this.refused = Some(why),
                }
                cx.notify();
            },
        );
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
                        .child(div().text_size(body).text_color(theme::text()).child(format!(
                            "{} is a package of {} files and {}. It opens and its hashes agree.",
                            packed.name,
                            packed.files,
                            bytes(packed.bytes)
                        )))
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
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
                    },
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
            .on_action(move |_: &CloseDialog, _, cx| this.update(cx, |code, cx| code.dismiss(cx)))
            .child(dialog)
            .into_any_element(),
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
        move |_: &mut Window, cx: &mut App| dismiss.update(cx, |code, cx| code.dismiss(cx));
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
        Dialog::Clone { .. } => Some(kit::prompt_modal(
            "space-clone",
            "Clone the space",
            note("The copy goes into your library. It has an id of its own, so it shares no data and no permissions with this one.").as_deref(),
            "Name",
            &this.name,
            "Clone",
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
            let (template, place) = (*template, *place);
            let in_project = this.hub.read(cx).project().is_some();
            let label = |text: &'static str| {
                div()
                    .text_size(theme::font(Family::Chrome, Role::Label))
                    .text_color(theme::text_muted())
                    .child(text)
            };
            let (pick, put) = (code.clone(), code.clone());
            let body = div()
                .pt_3()
                .flex()
                .flex_col()
                .gap_3()
                .children(refused.as_deref().map(kit::modal_note))
                .child(
                    div().flex().flex_col().gap_2().child(label("Name")).child(kit::text_field(
                        "space-new-name",
                        &this.name,
                        Width::Fill,
                        window,
                        cx,
                    )),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(label("Starts as"))
                        .child(kit::choice_group(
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
                                    code.dialog = Some(Dialog::New {
                                        template: ix,
                                        place,
                                    });
                                    cx.notify();
                                })
                            },
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(label("Goes into"))
                        .child(kit::choice_group(
                            "space-new-place",
                            &[
                                ("Your library", Some("Only on this machine")),
                                (
                                    "This project",
                                    Some(match in_project {
                                        true => "The folder `spaces/` of the project",
                                        false => "No project is open",
                                    }),
                                ),
                            ],
                            usize::from(place == Place::Project),
                            in_project,
                            move |ix, _, cx| {
                                put.update(cx, |code, cx| {
                                    code.dialog = Some(Dialog::New {
                                        template,
                                        place: match ix {
                                            0 => Place::Library,
                                            _ => Place::Project,
                                        },
                                    });
                                    cx.notify();
                                })
                            },
                        )),
                )
                .into_any_element();
            let cancel = dismiss.clone();
            let footer = div()
                .flex()
                .items_center()
                .gap_2()
                .child(ghost_button("space-new-cancel", None, "Cancel", move |_, window, cx| {
                    cancel(window, cx)
                }))
                .child(kit::primary_button_if(
                    "space-new-create",
                    None,
                    "Create",
                    ready,
                    "Give the space a name",
                    move |_, window, cx| confirm(window, cx),
                ))
                .into_any_element();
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
            move |_, _, cx| cancel.update(cx, |code, cx| code.dismiss(cx)),
        ))
        .child(kit::text_button(
            "unsaved-discard",
            ButtonStyle::Danger,
            None,
            "Discard",
            move |_, window, cx| {
                after.update(cx, |code, cx| code.dismiss(cx));
                discard(window, cx)
            },
        ))
        .child(kit::primary_button(
            "unsaved-save",
            None,
            "Save",
            move |_, window, cx| {
                after_save.update(cx, |code, cx| code.dismiss(cx));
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
        move |_, cx| dismiss.update(cx, |code, cx| code.dismiss(cx)),
        window,
    )
}
