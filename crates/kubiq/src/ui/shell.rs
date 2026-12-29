//! The window's skeleton: titlebar, rail, the dock, and the status bar.
//!
//! Everything between the chrome is the **dock** — a tree of tabbed groups the user rearranges by
//! dragging. The window no longer fixes an arrangement: which panels exist is `AppState`'s answer,
//! where each sits is the user's, and what any of it looks like is `ui::dock::skin`'s.
//!
//! The chrome does not move. The titlebar, the rail and the status bar are the frame the dock is
//! drawn inside, and `D18`'s window edge is theirs rather than the dock's.

use gpui::prelude::FluentBuilder as _;
use gpui::{App, Context, InteractiveElement, IntoElement, ParentElement, Styled, Window, div, px};

use crate::app::{
    AppState, FocusFileFilter, ImageRedo, ImageUndo, ImportRemoteTasks, OpenHelp, PointAtSomething,
    ProjectSlot1, ProjectSlot2, ProjectSlot3, ProjectSlot4, ProjectSlot5, ProjectSlot6,
    ProjectSlot7, ProjectSlot8, ProjectSlot9, RailSlot1, RailSlot2, RailSlot3, RailSlot4,
    RailSlot5, RailSlot6, RailSlot7, RailSlot8, RailSlot9, StartNewAgent, StartNewMission,
    SubmitSearch, SyncTasksNow, ZoomIn, ZoomOut,
};
use crate::state::RailMode;
use crate::state::git::GitConfirm;
use crate::state::ui_id;
use crate::theme;
use crate::ui::ident::Identified as _;
use crate::ui::sink::project as project_settings;
use crate::ui::{
    git, handler, kit, new_agent, new_mission, rail, remote_connect, remote_hosts, ribbon,
    settings, status_bar, titlebar,
};
use kubiq_proto::git::GitResetMode;

pub fn render(app: &AppState, window: &mut Window, cx: &mut Context<AppState>) -> impl IntoElement {
    // Nothing about size is pushed in here any more. Appearance is one setting for all of Kubiq
    // (`D151`), so the thread-local the theme already is carries the whole of it, written when a
    // size changes rather than at the top of every paint.
    //
    // The frame's `.ui_id(...)` collection starts here, before any child is built: element
    // construction finishes before layout begins, so every rectangle this frame records arrives
    // after this line. See `ui::ident`.
    crate::ui::ident::begin_frame(window);
    div()
        .id("workbench-root")
        .flex()
        .flex_col()
        .size_full()
        .relative()
        .key_context("Workbench")
        // A fallback keyboard rest: see [`AppState::take_editor_focus`] for why a tab with
        // nothing focusable of its own hands the keyboard here rather than leaving it on
        // whatever the previous tab left behind.
        .track_focus(&app.workbench_focus)
        .on_modifiers_changed(cx.listener(|this, event, window, cx| {
            crate::ui::code_nav::modifiers_changed(this, event, window, cx)
        }))
        .on_action(cx.listener(AppState::save_active_file))
        .on_action(cx.listener(AppState::new_untitled_file))
        .on_action(cx.listener(AppState::capture_window))
        .on_action(cx.listener(AppState::paste_clipboard_image))
        .on_action(cx.listener(AppState::close_active_editor))
        .on_action(cx.listener(AppState::open_search))
        .on_action(cx.listener(AppState::open_outline))
        .on_action(cx.listener(AppState::open_references))
        .on_action(cx.listener(AppState::go_to_symbol))
        .on_action(
            cx.listener(|this, _: &crate::ui::code_nav::ReferencesNext, _, cx| {
                this.step_references(true, cx)
            }),
        )
        .on_action(
            cx.listener(|this, _: &crate::ui::code_nav::ReferencesPrev, _, cx| {
                this.step_references(false, cx)
            }),
        )
        .on_action(cx.listener(|this, _: &OpenHelp, window, cx| this.reveal_help(window, cx)))
        .on_action(cx.listener(|this, _: &PointAtSomething, _, cx| this.open_help_target(cx)))
        .on_action(cx.listener(AppState::back))
        .on_action(cx.listener(AppState::forward))
        .on_action(cx.listener(AppState::toggle_bookmark))
        .on_action(cx.listener(AppState::open_navigator))
        .on_action(cx.listener(
            |this, _: &crate::ui::project_menu::OpenProjectPicker, window, cx| {
                this.open_project_picker(window, cx)
            },
        ))
        .on_action(cx.listener(
            |this, _: &crate::ui::project_menu::OpenAllProjects, window, cx| {
                this.open_all_projects(window, cx)
            },
        ))
        // Task sync. Both no-op on an unbound project, so neither chord is taken from anything
        // else on a board that is nobody's mirror.
        .on_action(
            cx.listener(|this, _: &SyncTasksNow, window, cx| this.sync_task_source_now(window, cx)),
        )
        .on_action(cx.listener(|this, _: &ImportRemoteTasks, _, cx| this.open_task_import(cx)))
        // ⌘⌥Y and ⌘⌥N answer the permission prompt the conversation being read is blocked on.
        // Both no-op when nothing is asking, so neither key is taken from anything else.
        .on_action(cx.listener(AppState::allow_permission))
        .on_action(cx.listener(AppState::reject_permission))
        // ⌘⇧⏎ puts the chat panel holding the keyboard in focus mode, or takes it out.
        .on_action(cx.listener(AppState::toggle_chat_focus_key))
        // ⌘⏎ is the search itself, whether the navigator is up or not. With a request tab in front
        // and the keyboard outside the search field, it is that tab's Send.
        .on_action(cx.listener(|this, _: &SubmitSearch, window, cx| {
            if this.updating_agent() {
                this.confirm_new_agent_form(window, cx);
                return;
            }
            if this.send_active_api(window, cx) {
                return;
            }
            this.close_navigator(cx);
            this.submit_header_search(window, cx);
        }))
        .on_action(cx.listener(AppState::refresh_screen))
        .on_action(cx.listener(|this, _: &FocusFileFilter, window, cx| {
            this.reveal_explorer_filter(window, cx)
        }))
        // Undo and redo on the capture behind the active tab. Both no-op on anything else,
        // so neither key is taken from a buffer with its own stack.
        .on_action(cx.listener(|this, _: &ImageUndo, window, cx| {
            this.undo_image_action(&ImageUndo, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ImageRedo, window, cx| {
            this.redo_image_action(&ImageRedo, window, cx)
        }))
        // Enter and Escape answer the file question that is up. Both propagate when none is, so
        // the explorer's Escape and every field's Enter are untouched.
        .on_action(cx.listener(AppState::confirm_dialog))
        .on_action(cx.listener(AppState::cancel_dialog))
        .on_action(cx.listener(|this, _: &ZoomIn, window, cx| this.nudge_text_ratio(1, window, cx)))
        .on_action(
            cx.listener(|this, _: &ZoomOut, window, cx| this.nudge_text_ratio(-1, window, cx)),
        )
        // ⇧⌘N and ⇧⌘M start work from anywhere. Ignored while any dialog or overlay is up.
        .on_action(cx.listener(|this, _: &StartNewAgent, window, cx| {
            if this.top_layer().is_none() {
                this.open_new_agent_direct(window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &StartNewMission, window, cx| {
            if this.top_layer().is_none() {
                this.open_new_mission(window, cx);
            }
        }))
        // ⌘1..⌘9 jump to the Nth project the rail's badges show; ⌃1..⌃9 jump to the Nth rail
        // mode enabled for the current project. Both no-op past the last one.
        .on_action(cx.listener(|this, _: &ProjectSlot1, window, cx| {
            this.activate_project_slot(1, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ProjectSlot2, window, cx| {
            this.activate_project_slot(2, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ProjectSlot3, window, cx| {
            this.activate_project_slot(3, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ProjectSlot4, window, cx| {
            this.activate_project_slot(4, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ProjectSlot5, window, cx| {
            this.activate_project_slot(5, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ProjectSlot6, window, cx| {
            this.activate_project_slot(6, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ProjectSlot7, window, cx| {
            this.activate_project_slot(7, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ProjectSlot8, window, cx| {
            this.activate_project_slot(8, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ProjectSlot9, window, cx| {
            this.activate_project_slot(9, window, cx)
        }))
        .on_action(cx.listener(|this, _: &RailSlot1, _, cx| this.activate_rail_mode_slot(1, cx)))
        .on_action(cx.listener(|this, _: &RailSlot2, _, cx| this.activate_rail_mode_slot(2, cx)))
        .on_action(cx.listener(|this, _: &RailSlot3, _, cx| this.activate_rail_mode_slot(3, cx)))
        .on_action(cx.listener(|this, _: &RailSlot4, _, cx| this.activate_rail_mode_slot(4, cx)))
        .on_action(cx.listener(|this, _: &RailSlot5, _, cx| this.activate_rail_mode_slot(5, cx)))
        .on_action(cx.listener(|this, _: &RailSlot6, _, cx| this.activate_rail_mode_slot(6, cx)))
        .on_action(cx.listener(|this, _: &RailSlot7, _, cx| this.activate_rail_mode_slot(7, cx)))
        .on_action(cx.listener(|this, _: &RailSlot8, _, cx| this.activate_rail_mode_slot(8, cx)))
        .on_action(cx.listener(|this, _: &RailSlot9, _, cx| this.activate_rail_mode_slot(9, cx)))
        .bg(theme::app_bg())
        .text_color(theme::text())
        .map(|root| match app.presented().map(str::to_string) {
            // A page that fills the window is drawn in place of the dock and everything around
            // it. The dock itself does not change (`app/present.rs`).
            Some(key) => root.child(crate::ui::browser::presented(app, &key, cx)),
            None => furniture(root, app, window, cx),
        })
        // Project settings is a form with a nav, not the kit's one-question modal, so it is
        // painted here — over the window — rather than from the picker that asked for it.
        .children(
            app.workbench
                .project_settings
                .as_ref()
                .map(|_| project_settings::overlay(app, window, cx)),
        )
        // The password a database connection asked for, over the settings page.
        .children(
            app.db(cx)
                .is_some_and(|db| db.password_prompt.is_some())
                .then(|| crate::ui::db::explorer::password_prompt(app, window, cx)),
        )
        // The Maintenance dialog of an advanced PostgreSQL connection.
        .children(
            app.db(cx)
                .is_some_and(|db| db.maintenance.is_some())
                .then(|| crate::ui::db::maintenance::render(app, window, cx)),
        )
        // The Import / Export dialog, in `Layer`'s order after the Maintenance dialog.
        .children(
            app.db(cx)
                .is_some_and(|db| db.copy.is_some())
                .then(|| crate::ui::db::copy::render(app, window, cx)),
        )
        // The Backup or Restore dialog, in `Layer`'s order after the Import / Export dialog.
        .children(
            app.db(cx)
                .is_some_and(|db| db.utility.is_some())
                .then(|| crate::ui::db::utility::render(app, window, cx)),
        )
        // The "Analyze a plan" dialog, in `Layer`'s order after the Backup or Restore dialog.
        .children(
            app.db(cx)
                .is_some_and(|db| db.plan_dialog.is_some())
                .then(|| crate::ui::db::analyzer::dialog(app, window, cx)),
        )
        // The name question of a new database or schema, in `Layer`'s order after the plan
        // dialog.
        .children(
            app.db(cx)
                .is_some_and(|db| db.create.is_some())
                .then(|| crate::ui::db::object::create_prompt(app, window, cx)),
        )
        // A question of the API mode, in `Layer`'s order after the new database's name.
        .children(crate::ui::api::dialogs::render(app, window, cx))
        // The password a protected wiki asks for, in `Layer`'s order after the database's.
        .children(
            app.kb(cx)
                .is_some_and(|kb| {
                    kb.password
                        .as_ref()
                        .is_some_and(|dialog| app.kb_password_is_modal(dialog))
                })
                .then(|| crate::ui::kb::password::render(app, window, cx)),
        )
        // Application settings is a page with a nav, not the kit's one-question modal, so it is
        // painted here — over the window — the same way project settings is.
        .children(
            app.workbench
                .settings
                .open
                .then(|| settings::overlay(app, window, cx)),
        )
        // The New agent modal, over the settings page and the forms it raises: it is opened from
        // the workbench rather than from settings, and a start question left under an open page
        // would be a modal the user cannot see.
        .children(
            app.workbench
                .new_agent
                .as_ref()
                .map(|_| new_agent::render(app, window, cx)),
        )
        // The new-mission dialog, raised from the tasks board's toolbar rather than from
        // anything drawn here — painted at the window root the same way the New agent modal is.
        .children(
            app.workbench
                .new_mission
                .as_ref()
                .map(|_| new_mission::render(app, window, cx)),
        )
        // The extra-folders dialog of the agent definition editor (a drill-in page in either
        // settings dialog), painted over the dialog that holds the page.
        .children(
            app.workbench
                .settings
                .definition_form
                .clone()
                .filter(|form| form.folders_open)
                .map(|form| new_agent::folders_modal(app, &form, window, cx)),
        )
        // The clone modal, over the picker that raised it and over the settings page, since the
        // omni search can raise it from anywhere.
        .children(
            app.workbench
                .clone_project
                .as_ref()
                .map(|_| crate::ui::clone::render(app, window, cx)),
        )
        // The workspace dialogs, on `Layer::Workspace`'s rung just above the clone modal. Raised
        // from the workspace menu, which is a window-root menu.
        .children(
            app.workbench
                .new_workspace
                .as_ref()
                .map(|_| crate::ui::workspace::new_dialog(app, window, cx)),
        )
        .children(
            app.workbench
                .remove_workspace
                .as_ref()
                .map(|_| crate::ui::workspace::remove_dialog(app, window, cx)),
        )
        // The dialogs of the spaces. The mode of spaces raises them, and so does the menu of a space
        // in the IDE.
        .children({
            let shell = app.spaces.shell().filter(|_| app.spaces.asking);
            let code = shell.map(|shell| shell.read(cx).code.clone());
            code.and_then(|code| crate::ui::spaces::code::overlay(&code, window, cx))
        })
        // The task-import dialog, over the project settings page that raises it and over the board
        // that raises it too.
        .children(
            app.tasksrc
                .import
                .as_ref()
                .map(|_| crate::ui::tasksrc::import_dialog(app, window, cx)),
        )
        .children(
            app.providers
                .adding
                .map(|picked| crate::ui::providers::add_dialog(app, picked, window, cx)),
        )
        // The Explore dialog, over the project settings page that raises it.
        .children(
            app.providers
                .explore
                .as_ref()
                .map(|_| crate::ui::providers::explore_dialog(app, window, cx)),
        )
        // The dialogs of the work items and the pull requests.
        .children(crate::ui::items::dialogs::render(app, window, cx))
        // The discovery start dialog, on `Layer::Discovery`'s rung.
        .children(
            app.discovery
                .form
                .as_ref()
                .map(|_| crate::ui::discovery::dialog(app, window, cx)),
        )
        // A chat panel in focus mode: the panel's own conversation view, drawn near full-window.
        .children(crate::ui::chat::focus_modal(app, window, cx))
        // The feedback modal, over the clone modal on the same terms: raised from the titlebar,
        // from anywhere, and over whatever is already on screen — which is the window it just
        // photographed.
        .children(
            app.workbench
                .feedback
                .as_ref()
                // Out of the picture while the window is photographed.
                .filter(|form| !form.capturing)
                .map(|_| crate::ui::feedback::render(app, window, cx)),
        )
        // The picture editor, over the feedback modal that opened it.
        .children(
            app.workbench
                .feedback
                .as_ref()
                .filter(|form| !form.capturing && form.shot_edit.is_some())
                .map(|_| crate::ui::feedback::edit_dialog(app, window, cx)),
        )
        // The About modal, after feedback on the same terms: both are raised from the titlebar.
        .children(
            app.workbench
                .about
                .as_ref()
                .map(|_| crate::ui::about::render(app, window, cx)),
        )
        // The Tools dialog, after About on the same terms: both are raised from the titlebar.
        .children(
            app.workbench
                .devtools
                .as_ref()
                .map(|_| crate::ui::devtools::overlay(app, window, cx)),
        )
        // An agent's question, over the feedback modal on the same terms — except that it is
        // never actually raised over anything: an ask arriving while any layer is up leaves a
        // notification and a transcript entry instead, and the entry's button is what raises it
        // once the screen is clear. See `app::ask`.
        .children(
            app.workbench
                .ask
                .as_ref()
                .map(|_| crate::ui::ask::render(app, window, cx)),
        )
        // The "All projects" modal, raised from the picker's History group — painted here on the
        // same terms as the clone modal just above.
        .children(
            app.workbench
                .all_projects
                .as_ref()
                .map(|_| crate::ui::all_projects::render(app, window, cx)),
        )
        // One mission's full view, framed as a modal — raised from the side panel's `⤢` outside
        // IDE mode. Painted under the plan, which its *Plan & docs* tab raises over it.
        .children(
            app.workbench
                .mission
                .map(|task_id| crate::ui::mission::full::modal(app, task_id, window, cx)),
        )
        // The mission note dialog: reject, fail, replan, redo.
        .children(
            app.workbench
                .mission_note
                .map(|note| crate::ui::mission::note::render(app, note, window, cx)),
        )
        // The image/diagram zoom modal (T-185), over the plan on the same terms it can be raised
        // from either the standard viewer's tab or the plan surface's own rendered markdown.
        .children(
            app.workbench
                .image_zoom
                .as_ref()
                .map(|_| crate::ui::viewer::zoom_modal::render(app, window, cx)),
        )
        // What one ACP harness said it can do (T-207) — raised from the harnesses settings section
        // and from a conversation's info modal, so it is painted at the window root over both
        // rather than from either.
        .children(
            app.workbench
                .capabilities
                .as_ref()
                .map(|_| crate::ui::acp_capabilities::dialog(app, window, cx)),
        )
        // A permission request read in full, with the same answers as the inline prompt.
        .children(
            app.permission_dialog_target()
                .map(|(agent, pending, call)| {
                    crate::ui::conversation::permission_dialog(agent, pending, call, window, cx)
                }),
        )
        // The file question a gesture in the explorer or a save on an untitled buffer asked —
        // painted here rather than from either, because both raise the same one.
        .children(
            app.workbench
                .file_dialog
                .as_ref()
                .map(|_| crate::ui::file_dialog::render(app, window, cx)),
        )
        // The size preset's name prompt. At the window root because two places raise the same
        // one — the status bar's popover and the Size settings section — and neither is where it
        // is drawn.
        .children(
            app.workbench
                .size_prompt
                .as_ref()
                .map(|_| crate::ui::size::name_prompt(app, window, cx)),
        )
        // The browser tab's custom width, raised from its `⋯` menu.
        .children(
            app.browser_width_prompt
                .as_ref()
                .map(|_| crate::ui::browser::width_prompt(app, window, cx)),
        )
        // A browser page's HTTP sign-in question, raised by the page itself.
        .children(
            app.browser_auth_prompt
                .as_ref()
                .map(|_| crate::ui::browser::auth_prompt(app, window, cx)),
        )
        // The theme name prompt, raised by the Appearance section's New theme… and the editor's
        // Rename. At the window root for the reason the size prompt is.
        .children(
            app.workbench
                .theme_prompt
                .as_ref()
                .map(|_| crate::ui::themes::name_prompt(app, window, cx)),
        )
        // The terminal tab's Close, asked before it is done. Painted at the window root rather
        // than from the pane it names, because the answer is what takes that pane off the screen
        // — a question drawn inside the thing it is about to destroy has nowhere to be.
        .children(
            app.workbench
                .confirm_close_pane
                .map(|_| close_pane_confirm(app, window, cx)),
        )
        // An origin carrier's question, raised while a project is opened.
        .children(crate::ext::origin::confirm(app, window, cx))
        // The chat tab's Close, asked before it is done — and painted here for exactly the reason
        // the pane's is. It used to hang off the conversation panel, which works for the
        // three-dots menu (the panel is still up) but not for the tab's own ×: that path takes
        // the panel down *first*, so the question was drawn by nothing and the conversation was
        // quietly not closed. The confirm needs only the agent's id, so the window root is where
        // it can always be answered.
        .children(
            app.workbench
                .confirm_end_conversation
                .map(|_| end_conversation_confirm(app, window, cx)),
        )
        // The Control screen's Stop confirm, on the same footing as the conversation's Close.
        .children(
            app.stats
                .confirm_stop
                .map(|_| crate::ui::stats::stop_confirm(app, window, cx)),
        )
        // A doc ownership conflict: an agent asked for a document another owns.
        .children(
            app.workbench
                .doc_conflict
                .as_ref()
                .map(|conflict| doc_conflict_confirm(app, conflict, window, cx)),
        )
        // The Git screen's destructive-write confirm, on `Layer::GitConfirm`'s rung just above the
        // two confirms just painted — see `git_confirm`.
        .children(git_confirm(app, window, cx))
        // The file picker, raised by a composer's `+`, by an explorer gesture or by a remote
        // project's Open — painted here for the reason every dialog above it is: one may be up at
        // a time, and where it is asked for is not where it is drawn. A picker raised from inside
        // a dock panel and painted from that panel would be a picker with no element in the tree,
        // because the panel that raised it is not what the window puts on top.
        .children(
            app.file_picker
                .as_ref()
                .map(|picker| crate::ui::file_picker::render(app, picker, window, cx)),
        )
        // The tab context menu, named a panel and a point by a right-click in the dock. It lives
        // at the window root rather than in a panel, so it stays on screen whether a tab closes or
        // a panel moves.
        .children(
            (app.workbench.open_menu == Some(crate::state::MenuId::Tab))
                .then(|| crate::ui::tab_menu::overlay(app, window, cx)),
        )
        // The hidden-unsaved list, opened from the mark on a tab strip.
        .children(
            app.workbench
                .hidden_tabs
                .is_some()
                .then(|| crate::ui::tab_menu::hidden_overlay(app, window, cx)),
        )
        // The new-pane control's chevron menu, named a point by a click on the bottom region's tab
        // bar. It is painted here for the same reason the file tab's menu is: the skin that drew
        // the chevron does not know what there is to offer.
        .children(
            (app.workbench.open_menu == Some(crate::state::MenuId::NewPane))
                .then(|| crate::ui::new_pane_menu::overlay(app, window, cx)),
        )
        // The titlebar's More panel is not painted here: the strip that owns the chevron draws it
        // (`ui::titlebar::app_strip`, `kit::ToolStrip`), because it holds the strip's hidden
        // controls as well as the overflow menu's rows.
        // The workspace menu, named a point by whichever of its three triggers was clicked.
        .children(
            (app.workbench.open_menu == Some(crate::state::MenuId::Workspace))
                .then(|| crate::ui::workspace::menu_overlay(app, window, cx)),
        )
        // The Copy and Save menus of an agent's figure, which its card and the dialog both open.
        .children(crate::ui::conversation::figure::menu_overlay(app, cx))
        // The titlebar's remote-host chevron menu, painted here for the same reason.
        .children(
            (app.workbench.open_menu == Some(crate::state::MenuId::Remote))
                .then(|| crate::ui::overflow_menu::remote_overlay(app, window, cx)),
        )
        // The titlebar's new-project chevron menu, named a point by a click on the chevron beside
        // the `+`. Painted here for the same reason the overflow menu just above is.
        .children(
            (app.workbench.open_menu == Some(crate::state::MenuId::NewProject))
                .then(|| crate::ui::new_project_menu::overlay(app, window, cx)),
        )
        // The titlebar's run chevron menu, named a point by a click on the chevron beside the
        // play triangle. Painted here for the same reason the new-project menu just above is.
        .children(
            (app.workbench.open_menu == Some(crate::state::MenuId::RunTool))
                .then(|| crate::ui::run_tool_menu::overlay(app, window, cx)),
        )
        // The hidden-agents chevron menu, named a point by a click on the narrow half of the New
        // agent split button. Painted here for the same reason the run menu just above is.
        .children(
            (app.workbench.open_menu == Some(crate::state::MenuId::HiddenAgents))
                .then(|| crate::ui::hidden_agents_menu::overlay(app, window, cx)),
        )
        // The `+` menu, named a point by whichever surface asked — the agents screen's control,
        // the IDE chat strip's `+`, or the sink's bench. It is painted here rather than from any
        // of them, so all three get it: the state it reads is the window's.
        .children(
            app.workbench
                .new_agent_menu
                .is_some()
                .then(|| crate::ui::agents::new_agent_menu(app, window, cx)),
        )
        // The remote-hosts manager, raised from the titlebar — painted here on the same terms
        // as the clone modal just above. The connect modal paints after it, so "New
        // connection" from the panel lands on top, and Escape peels them the other way up.
        .children(
            app.workbench
                .remote_manager
                .open
                .then(|| remote_hosts::render(app, window, cx)),
        )
        // The remote-connect modal, raised from the titlebar rather than from settings — painted
        // here on the same terms as the clone modal just above.
        .children(
            app.workbench
                .remote_connect
                .as_ref()
                .map(|_| remote_connect::render(app, window, cx)),
        )
        // The drone-mode dialog, raised from the remote menu and painted on the same terms.
        .children(
            app.workbench
                .drone_modes
                .open
                .then(|| crate::ui::drone_modes::render(app, window, cx)),
        )
        // The bell's list, painted last of the overlays: it is reached from the titlebar, which
        // is above every screen, so it has to be above every dialog a screen raised.
        .child(crate::ui::notifications::render(app, window, cx))
        // Toasts: fire-and-forget results, above every dialog and taking no mouse.
        .children(crate::ui::kit::overlay::toast_layer(
            &app.workbench.toasts.queue,
            window,
        ))
        // The onboarding wizard: its dialog, or — on a step that points at a place — the outline
        // and the callout beside it. After every dialog, because it is raised over whatever the
        // window was showing; under in-place help, which can point at the wizard's own controls.
        .child(crate::ui::onboarding::render(app, window, cx))
        // In-place help's targeting mode, painted after every other overlay — including the
        // bell's list, which is otherwise the last of them. It is the one layer that is not a
        // dialog: the reader is pointing at the window rather than answering it, and a dialog's
        // own controls are exactly the things they cannot otherwise ask about. `Layer::HelpTarget`
        // is the top rung for the same reason, so Escape peels this before anything under it.
        .child(crate::ui::help_target::overlay(app, window, cx))
        // The build-channel ribbon, over everything: the window always says which build it is.
        .child(ribbon::render())
        // Last child of the root, and it draws nothing: it prepaints after every panel and every
        // overlay above, which is the only moment at which the window knows which embedded
        // browsers were actually on screen this frame. See `crate::ui::web_view`.
        .child(crate::ui::web_view::sweeper(overlaid(app, cx)))
}

/// The question a terminal tab's Close asks before it ends the harness.
///
/// Named after what is lost rather than after the gesture: killing the harness is the part that
/// cannot be undone, and the screen it has been writing to goes with it. The message also says
/// what the user probably wanted instead — Hide, one row up in the same menu — because the two
/// rows read alike and only one of them is irreversible.
fn close_pane_confirm(
    app: &AppState,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> gpui::AnyElement {
    let entity = cx.entity();
    kit::confirm_modal(
        "close-pane-confirm",
        "Close terminal",
        &format!(
            "Close {}? Its harness is killed and the screen it has been writing to goes with it. \
             This cannot be undone \u{2014} use Hide to put the tab away and leave the harness \
             running.",
            app.workbench
                .confirm_close_pane
                .and_then(|pane_id| app.pane_label(pane_id))
                .map(|label| label.title.to_string())
                .unwrap_or_else(|| "this terminal".to_string()),
        ),
        "Close",
        true,
        handler(&entity, |this, _, cx| this.confirm_close_pane(cx)),
        handler(&entity, |this, _, cx| this.dismiss_close_pane_confirm(cx)),
        window,
    )
}

/// The conversation's Close, asked before it is done.
///
/// Destructive and irreversible — the transcript and the run directory go with it — so it is
/// confirmed rather than fired on the click. The wording names
/// Hide, the row above it in both menus that offer this, because the two read alike and only one
/// of them cannot be taken back.
fn end_conversation_confirm(
    app: &AppState,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> gpui::AnyElement {
    let entity = cx.entity();
    kit::confirm_modal(
        "conversation-delete-confirm",
        "Close conversation",
        &format!(
            "Close {}? Its transcript and run directory go with it. This cannot be undone \u{2014} use Hide to put the view away and \
             leave the conversation running.",
            app.workbench
                .confirm_end_conversation
                .and_then(|agent_id| {
                    app.work(cx)?
                        .agent(agent_id)
                        .map(|a| app.agent_label(a).title.to_string())
                })
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "this conversation".to_string()),
        ),
        "Close",
        true,
        handler(&entity, |this, _, cx| this.confirm_end_conversation(cx)),
        handler(&entity, |this, _, cx| {
            this.dismiss_end_conversation_confirm(cx)
        }),
        window,
    )
}

/// An agent tried to work on a document bound to another one (`D207`): reassign it?
fn doc_conflict_confirm(
    app: &AppState,
    conflict: &crate::state::workbench::DocConflict,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> gpui::AnyElement {
    let entity = cx.entity();
    let owner = app
        .work(cx)
        .and_then(|work| work.agent(conflict.owner))
        .map(|agent| app.agent_label(agent).title.to_string())
        .unwrap_or_else(|| "another agent".to_string());
    let doc = conflict
        .doc
        .rel_path()
        .map(str::to_string)
        .unwrap_or_else(|| "this document".to_string());
    kit::confirm_modal(
        "doc-conflict-confirm",
        "Reassign document",
        &format!(
            "{} wants to work on {doc}, owned by {owner}. Reassign?",
            conflict.requester_name
        ),
        "Reassign",
        false,
        handler(&entity, |this, _, cx| this.confirm_doc_conflict(cx)),
        handler(&entity, |this, _, cx| this.dismiss_doc_conflict(cx)),
        window,
    )
}

/// The Git screen's destructive-write confirm — a forced checkout, a discard, a reset, deleting a
/// ref or reverting a file to a commit — over the window on `Layer::GitConfirm`'s rung, the same
/// footing the pane's and the
/// conversation's confirms sit on just above it.
///
/// Painted here rather than from the Git toolbar (`ui::git::toolbar`) that used to raise it, so
/// Escape and the shared overlay stack both know about it (`T-270`).
fn git_confirm(
    app: &AppState,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Option<gpui::AnyElement> {
    let confirm = app.git_view(cx)?.confirm.clone()?;
    let entity = cx.entity();
    let (title, message, label) = match &confirm {
        GitConfirm::Checkout { rev } => (
            "Checkout",
            format!(
                "Checking out {rev} was refused: uncommitted changes would be overwritten. Check \
                 it out anyway? Those changes are discarded. This cannot be undone."
            ),
            "Checkout",
        ),
        GitConfirm::Discard { rel_path } => (
            "Discard changes",
            format!(
                "Discard changes to {rel_path}? Its worktree and index changes are dropped; an \
                 untracked file is removed. This cannot be undone."
            ),
            "Discard",
        ),
        GitConfirm::Reset { sha, mode } => {
            let short = sha.chars().take(9).collect::<String>();
            let extent = match mode {
                GitResetMode::Soft => "soft",
                GitResetMode::Mixed => "mixed",
                GitResetMode::Hard => "hard, discarding the working tree",
            };
            (
                "Reset",
                format!("Reset HEAD to {short} ({extent})? This cannot be undone."),
                "Reset",
            )
        }
        GitConfirm::DeleteRef { name } => (
            "Delete",
            format!(
                "Delete {name}? A branch that is not fully merged goes with the commits only it \
                 holds. This cannot be undone."
            ),
            "Delete",
        ),
        GitConfirm::RestoreFile { rel_path, rev } => {
            let short = rev.chars().take(9).collect::<String>();
            (
                "Revert to commit",
                format!(
                    "Overwrite {rel_path} with its content at {short}? Uncommitted changes to it \
                     are discarded, and they are in no commit. This cannot be undone."
                ),
                "Revert",
            )
        }
    };
    Some(kit::confirm_modal(
        "git-confirm",
        title,
        &message,
        label,
        true,
        handler(&entity, |this, _, cx| this.confirm_git_action(cx)),
        handler(&entity, |this, _, cx| this.cancel_git_confirm(cx)),
        window,
    ))
}

/// The window's own furniture around the dock: the titlebar, the rail, the dock and the status bar.
fn furniture(
    root: gpui::Stateful<gpui::Div>,
    app: &AppState,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> gpui::Stateful<gpui::Div> {
    root
        // The window wears its project's colour down its whole left edge.
        .border_l(px(theme::accent_edge() * 2.0))
        .border_color(app.project_tint(cx))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .child(rail::mark(app, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .child(titlebar::render(app, window, cx)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_1()
                .min_h(px(0.))
                .child(rail::render(app, window, cx))
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.))
                        .min_h(px(0.))
                        .children(
                            (app.workbench.rail_mode == RailMode::GIT && app.project(cx).is_some())
                                .then(|| git::toolbar(app, cx)),
                        )
                        .children(
                            (app.workbench.rail_mode == RailMode::GIT)
                                .then(|| crate::ui::workspace::handoff_row(app, cx))
                                .flatten(),
                        )
                        .children(crate::ui::trust::strip(app, cx))
                        .child(app.dock().clone())
                        .ui_id(ui_id::WORKSPACE),
                ),
        )
        .child(status_bar::render(app, window, cx))
}

/// Whether anything is painted over the dock this frame.
///
/// A child webview is a native view the platform stacks over the whole window, so it cannot be
/// covered by a modal the way an element can — the window has to take it off screen instead. The
/// list is the overlays above, and a new one belongs here as well as there.
pub(crate) fn overlaid(app: &AppState, cx: &App) -> bool {
    let workbench = &app.workbench;
    workbench.project_settings.is_some()
        || workbench.settings.open
        || workbench.new_agent.is_some()
        || workbench.clone_project.is_some()
        || app.discovery.form.is_some()
        || workbench.new_workspace.is_some()
        || workbench.remove_workspace.is_some()
        || workbench.workspace_menu.is_some()
        || workbench.all_projects.is_some()
        || workbench.file_dialog.is_some()
        || workbench.size_prompt.is_some()
        || app.browser_width_prompt.is_some()
        || app.browser_auth_prompt.is_some()
        || workbench.theme_prompt.is_some()
        || workbench.confirm_close_pane.is_some()
        || workbench.origin_confirm.is_some()
        || workbench.confirm_end_conversation.is_some()
        || app.stats.confirm_stop.is_some()
        || workbench.doc_conflict.is_some()
        || workbench.remote_manager.open
        || workbench.remote_connect.is_some()
        || workbench.drone_modes.open
        || app.permission_dialog_target().is_some()
        || workbench.new_agent_menu.is_some()
        || workbench.teams_create_menu.is_some()
        || workbench.open_menu.is_some()
        // A child webview is stacked over the window by the platform, so it would sit on top of
        // the targeting overlay and take the mouse moves it lives on.
        || workbench.help_target.is_some()
        // The wizard's dialog and its callout alike: a child webview would sit over either.
        || workbench.onboarding.is_some()
        || app.file_picker.is_some()
        // Anchored lists are drawn by GPUI and a child webview would cover them.
        || app.navigator.is_some()
        // The address list only counts once it has rows: an empty one draws nothing, and focusing
        // the field must not hide the page under it.
        || app
            .browser_dropdown
            .as_ref()
            .is_some_and(|drop| !app.browser_suggestions(&drop.key, cx).is_empty())
}
