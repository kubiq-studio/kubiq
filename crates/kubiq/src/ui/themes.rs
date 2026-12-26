//! Author-made themes: the Appearance picker, the editor page, and the name prompt.
//!
//! A custom theme is a fork of a built-in palette plus a sparse override map (`D152`), so what is
//! drawn here is a list of overridable tokens and one colour picker — never a full palette. The
//! editable set is **grounds and ink**: `theme::EDITABLE_TOKENS` holds it, and status, ribbon,
//! terminal and project-swatch tokens are deliberately not in it.
//!
//! Three things are borrowed rather than written: the picker is `kit::colour_picker`, the naming
//! question is `kit::prompt_modal`, and the specimen strip is `ui/sink/style.rs`'s own `tokens()`.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, ElementId, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    px,
};
use gpui_component::IconName;

use crate::app::AppState;
use crate::state::{MenuId, ThemeEditor, ThemePrompt};
use crate::theme::{self, Family, Role, TokenGroup};
use crate::ui::kit::menu::{Picker, PickerStyle};
use crate::ui::kit::{
    Width, colour_picker, delete_control, detail_page, ghost_button, icon_button, inline_confirm,
    primary_button, primary_button_if, prompt_modal, section_label, state_chip, text_field,
};
use crate::ui::{handler, hsv, indexed};

/// The Appearance section's **Theme** control: one searchable picker over the palette families
/// and the themes the user made, an Edit for a theme that is one of theirs, and **New theme…**,
/// which forks whatever the window is wearing.
pub fn theme_picker(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let current = app.workbench.theme_id;
    let ground = current.mode();
    let view = cx.entity();
    let mut ids: Vec<theme::ThemeId> = theme::ThemeId::all()
        .filter(|id| id.mode() == ground)
        .collect();
    ids.extend(app.custom_themes().iter().map(|custom| custom.theme_id()));
    let names: Vec<SharedString> = ids.iter().map(|id| id.name()).collect();
    let selected = ids.iter().position(|id| *id == current);

    let mut picker = Picker::new("app-settings-theme", current.name())
        .above_modal()
        .icon(IconName::Palette)
        .style(PickerStyle::Field)
        .items(names)
        .open(app.workbench.open_menu == Some(MenuId::ThemePicker))
        .on_toggle(handler(&view, |this, _, cx| {
            this.open_menu(MenuId::ThemePicker, cx)
        }))
        .on_dismiss(handler(&view, |this, _, cx| this.close_menu(cx)))
        .on_pick(indexed(&view, move |this, index, _, cx| {
            this.close_menu(cx);
            if let Some(id) = ids.get(index) {
                this.set_palette(*id, cx);
            }
        }));
    if let Some(selected) = selected {
        picker = picker.selected(selected);
    }

    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(div().w(px(theme::scaled(200.))).child(picker))
        .when(current.is_known_custom(), |row| {
            row.child(icon_button(
                "app-settings-theme-edit",
                IconName::Settings,
                "Edit theme",
                false,
                cx.listener(move |this, _, window, cx| this.edit_custom_theme(current, window, cx)),
            ))
        })
        .child(ghost_button(
            "app-settings-theme-new",
            None,
            "New theme\u{2026}",
            cx.listener(|this, _, window, cx| this.ask_new_theme(window, cx)),
        ))
        .into_any_element()
}

/// The editor, while it is up: a drill-in page of the Appearance section.
///
/// It edits in place — no draft, no Save — so Back is "Done". Delete sits in the footer and asks
/// in place. Rename edits the name at the top of the page, and a changed name asks before Back.
pub fn detail(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(editor) = app.workbench.theme_editor.clone() else {
        return div().into_any_element();
    };
    let id = editor.theme;
    let name = id.name();
    let confirming = app.workbench.settings.detail.confirm_delete;
    let renaming = matches!(app.workbench.theme_prompt, Some(ThemePrompt::Rename { .. }));
    let view = cx.entity();

    let mut body = Vec::new();
    if renaming {
        body.push(rename_row(app, window, cx));
    }
    body.extend([
        div()
            .flex()
            .flex_none()
            .h(px(theme::scaled(300.)))
            .gap_3()
            .child(token_list(app, &editor, cx))
            .child(picker(app, &editor, window, cx))
            .into_any_element(),
        specimen(),
    ]);

    let footer = div()
        .flex()
        .items_center()
        .gap_2()
        .child(delete_control(
            "theme-editor",
            "this theme",
            confirming,
            cx.listener(|this, _, _, cx| this.detail_ask_delete(cx)),
            cx.listener(move |this, _, _, cx| this.delete_custom_theme(id, cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        ))
        .when(!renaming, |footer| {
            footer.child(ghost_button(
                "theme-editor-rename",
                None,
                "Rename\u{2026}",
                cx.listener(move |this, _, window, cx| this.ask_rename_theme(id, window, cx)),
            ))
        })
        .child(div().flex_1())
        .child(primary_button(
            "theme-editor-done",
            None,
            "Done",
            cx.listener(|this, _, _, cx| this.theme_editor_back(cx)),
        ))
        .into_any_element();

    let banner = app.workbench.settings.detail.confirm_back.then(|| {
        inline_confirm(
            "theme-editor-discard",
            "Discard unsaved changes?",
            "Discard",
            "Keep editing",
            false,
            cx.listener(|this, _, _, cx| this.close_theme_editor(cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });

    detail_page(
        "theme-editor",
        &["Appearance", &name],
        move |_, _, cx| view.update(cx, |this, cx| this.theme_editor_back(cx)),
        banner,
        body,
        footer,
    )
}

/// The rename, in place on the editor page: the name field, Cancel and Save.
fn rename_row(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let value = app.theme_name_input.read(cx).value().to_string();
    let current = app
        .workbench
        .theme_editor
        .as_ref()
        .and_then(|editor| app.custom_theme(editor.theme))
        .map(|theme| theme.name.clone());
    let ready = app
        .workbench
        .theme_prompt
        .as_ref()
        .is_some_and(|prompt| crate::app::theme_name_valid(&value, prompt, current.as_deref()));
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(theme::text())
                .child("Name"),
        )
        .child(text_field(
            "theme-editor-name",
            &app.theme_name_input,
            Width::Fill,
            window,
            cx,
        ))
        .child(ghost_button(
            "theme-editor-name-cancel",
            None,
            "Cancel",
            cx.listener(|this, _, _, cx| this.cancel_theme_rename(cx)),
        ))
        .child(primary_button_if(
            "theme-editor-name-save",
            None,
            "Save",
            ready,
            "Type a new name first",
            cx.listener(|this, _, window, cx| this.confirm_theme_prompt(window, cx)),
        ))
        .into_any_element()
}

/// The editable set down the left, grouped the way `theme.rs` groups it.
fn token_list(app: &AppState, editor: &ThemeEditor, cx: &mut Context<AppState>) -> AnyElement {
    let palette = theme::Theme::current().palette;
    let written = app
        .custom_theme(editor.theme)
        .map(|custom| custom.overrides.clone())
        .unwrap_or_default();

    let mut list = div()
        .id("theme-editor-tokens")
        .flex()
        .flex_col()
        .flex_none()
        .w(px(theme::theme_token_list_width()))
        .gap_1()
        .pr_2()
        .overflow_y_scroll();

    for group in TokenGroup::ALL {
        list = list.child(div().pt_1().child(section_label(group.name())));
        for spec in theme::EDITABLE_TOKENS.iter().filter(|s| s.group == group) {
            let key = spec.key;
            let lit = editor.token == key;
            let colour = theme::token_colour(&palette, key);
            list = list.child(
                div()
                    .id(ElementId::Name(format!("theme-token-{key}").into()))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_1()
                    .py_0p5()
                    .cursor_pointer()
                    .when_lit(lit)
                    .child(
                        div()
                            .size(px(theme::scaled(12.)))
                            .flex_none()
                            .bg(colour)
                            .border_1()
                            .border_color(theme::border()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(theme::font(Family::Chrome, Role::Label))
                            .text_color(theme::text())
                            .child(spec.label),
                    )
                    // A dot marks a token the author wrote: the rest are the fork's, and the
                    // difference is the whole of what a sparse map means.
                    .when_written(written.contains_key(key))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_theme_token(key, window, cx)
                    })),
            );
        }
    }

    crate::ui::kit::scroll_area(list).into_any_element()
}

/// The picker, the contrast warning, and the one control that takes a token back.
fn picker(
    app: &AppState,
    editor: &ThemeEditor,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let current = app.theme_token_colour();
    let rgb = crate::state::sink::rgb_from_channels(current.r, current.g, current.b);
    let (hue, sat, val) = theme::rgb_to_hsv(rgb);
    let focused = app
        .theme_hex_input
        .read(cx)
        .focus_handle(cx)
        .is_focused(window);
    let token = editor.token;

    let mut column = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .gap_2()
        .child(colour_picker(
            "theme-editor",
            hue,
            sat,
            val,
            current,
            &app.theme_hex_input,
            focused,
            hsv(&view, |this, hue, sat, val, window, cx| {
                this.set_theme_token_hsv(hue, sat, val, window, cx)
            }),
        ));

    // The warning, never a block: a theme is taste, and `readable_on` already corrects the one
    // axis where Kubiq decides rather than the author.
    if let Some(warning) = contrast_warning(token) {
        column = column.child(state_chip(
            SharedString::from(warning),
            theme::warning(),
            1.0,
        ));
    }

    if app.theme_token_is_written() {
        column = column.child(div().child(ghost_button(
            "theme-editor-inherit",
            None,
            "Inherit from the base",
            cx.listener(|this, _, window, cx| this.clear_theme_token(window, cx)),
        )));
    }

    column.into_any_element()
}

/// What a token reads at against the surface it is paired with, when that is under WCAG's floor
/// for body text.
fn contrast_warning(token: &str) -> Option<String> {
    let spec = theme::token_spec(token)?;
    let against = spec.against?;
    let palette = theme::Theme::current().palette;
    let ratio = theme::contrast(
        theme::token_colour(&palette, token),
        theme::token_colour(&palette, against),
    );
    (ratio < theme::TEXT_MIN_CONTRAST).then(|| {
        let label = theme::token_spec(against).map_or(against, |spec| spec.label);
        format!("{ratio:.1}:1 against {label} \u{2014} under 4.5:1")
    })
}

/// The live specimen: every token the palette resolves to, drawn by the style reference's own
/// renderer so what an author sees is what the window is actually painting.
fn specimen() -> AnyElement {
    crate::ui::kit::scroll_area(
        div()
            .id("theme-editor-specimen")
            .flex_none()
            .h(px(theme::theme_specimen_height()))
            .overflow_y_scroll()
            .border_t_1()
            .border_color(theme::border())
            .child(crate::ui::sink::style::tokens()),
    )
    .into_any_element()
}

/// The name prompt **New theme…** raises. The editor renames a theme on its own page
/// ([`detail`]), so a rename draws nothing here.
pub fn name_prompt(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(prompt @ ThemePrompt::New { base }) = app.workbench.theme_prompt.clone() else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let value = app.theme_name_input.read(cx).value().to_string();
    let enabled = crate::app::theme_name_valid(&value, &prompt, None);

    prompt_modal(
        "theme-name",
        &format!("New theme from {}", base.name()),
        Some(
            "A theme is a fork of this palette plus the colours you change. Everything you do \
             not write stays the palette's \u{2014} including status, ribbon and terminal \
             colours, which carry meaning rather than taste.",
        ),
        "Name",
        &app.theme_name_input,
        "Create",
        enabled,
        handler(&view, |this, window, cx| {
            this.confirm_theme_prompt(window, cx)
        }),
        handler(&view, |this, _, cx| this.close_theme_prompt(cx)),
        window,
        cx,
    )
}

/// The two states a token row carries, as extensions rather than `when` chains at the call site.
trait TokenRow {
    fn when_lit(self, lit: bool) -> Self;
    fn when_written(self, written: bool) -> Self;
}

impl TokenRow for gpui::Stateful<gpui::Div> {
    fn when_lit(self, lit: bool) -> Self {
        if lit {
            self.bg(theme::selected())
        } else {
            self.hover(|row| row.bg(theme::hover()))
        }
    }

    fn when_written(self, written: bool) -> Self {
        if written {
            self.child(
                div()
                    .size(px(theme::scaled(5.)))
                    .flex_none()
                    .bg(theme::accent()),
            )
        } else {
            self
        }
    }
}
