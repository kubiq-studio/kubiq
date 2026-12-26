//! The kitchen sink's own demo registrations — invariant 9 (`X11`), M4.
//!
//! Every other item on the settings and rail containers is a conversion of something that used to
//! be a closed enum's variant (`X4`): the base's own screens, moved rather than added. **These two
//! are not that.** They are the first items on either container that arrive as a genuine
//! contribution — registered exactly the way a second edition registers its own, through
//! [`crate::ext::settings::register`] and [`crate::ext::rail::register`], with nothing in
//! `crates/kubiq/src/ext/settings.rs`, `crates/kubiq/src/ext/rail.rs`, `ui/settings.rs` or
//! `ui/rail.rs` touched to add them.
//!
//! **Why this module rather than either of those.** The demo needs no project and no host call —
//! exactly the sink's own rule — so its code lives beside the sink's, the one screen already built
//! to have nothing behind it. The switch that gates the demo mode is
//! [`crate::state::sink::SinkState::ext_demo_on`], toggled from the demo settings section below and
//! read by the demo rail mode's [`Availability::When`] predicate: turning it off drops the mode out
//! of the rail entirely, in place, which is what "a broken container shows as broken" means for a
//! `When` contribution — break the predicate or the resolve step and the mode's presence stops
//! tracking the switch, or vanishes outright.
//!
//! **Two more, for the `D265` containers.** The demo mode's page opens a demo extension panel
//! ([`panel`], `ext::panel`), whose home is the bottom dock, and sends a demo `Message::Ext`. The
//! base host has no handler under the demo id, so it answers with a refusal envelope, and the demo
//! receiver ([`receiver`], `ext::message`) takes it and shows it. These two do call the host: the
//! refusal is the round trip the receiver container exists for.

use gpui::{
    AnyElement, App, Context, IntoElement, ParentElement, SharedString, Styled, Window, div,
};
use kubiq_proto::ext::ExtMessage;

use crate::app::AppState;
use crate::ext::message::{ExtReceiverSpec, register as register_receiver};
use crate::ext::panel::{ExtPanelSpec, register as register_panel};
use crate::ext::rail::{Availability, RailModeSpec, register as register_rail};
use crate::ext::settings::{
    SectionCtx, SectionGate, SettingsContainer, SettingsSectionSpec, register as register_settings,
};
use crate::ext::{Registry, ids};
use crate::state::Region;
use crate::state::ui_id;
use crate::theme::{Family, Role};
use crate::ui::empty;
use crate::ui::kit::{
    KubiqIcon, check_box, ghost_button, section_bar, section_note, section_page, setting_row,
};

/// Registers the demo settings section into the application overlay.
///
/// Lands in the same group the base's own system-level sections do (`ids::SETTINGS_APP_SYSTEM`) —
/// a contribution picks one of the container's declared groups, it never invents one.
pub fn settings_section(reg: &mut Registry<SettingsSectionSpec>) {
    register_settings(
        reg,
        SettingsSectionSpec {
            id: ids::EXT_DEMO_SETTINGS,
            container: SettingsContainer::App,
            group: ids::SETTINGS_APP_SYSTEM,
            label: "Extensions demo",
            icon: || gpui_component::IconName::Frame.into(),
            gate: SectionGate::Always,
            tier: crate::ext::settings::Tier::Dev,
            keywords: &["extensions", "demo", "sink", "contribution", "example"],
            on_show: None,
            render: render_section,
        },
    );
}

fn render_section(
    ctx: &SectionCtx<'_>,
    _window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let on = ctx.app.sink.ext_demo_on;
    section_page(
        "ext-demo",
        section_bar("ext-demo", "Extensions demo", None, None, None, None),
        vec![
            section_note(
                "This section and the rail mode its switch controls come from an extension. \
                 They were added without a change to the settings dialog or the rail.",
            ),
            setting_row(
                "Demo rail mode",
                "Shows a demo mode on the app row of the rail. Turn it off and the mode leaves the rail.",
                check_box(
                    "ext-demo-toggle",
                    on,
                    cx.listener(|this, _, _, cx| this.toggle_ext_demo(cx)),
                )
                .into_any_element(),
            ),
        ],
    )
}

/// Registers the demo rail mode.
///
/// `Availability::When` reads [`crate::state::sink::SinkState::ext_demo_on`] — the switch the
/// section above draws — so the mode is on the rail only while the switch is, and drops out
/// entirely rather than being drawn disabled: that is `Availability::When`'s whole point, and the
/// base's own ten never exercised it (`D184`).
pub fn rail_mode(reg: &mut Registry<RailModeSpec>) {
    register_rail(
        reg,
        RailModeSpec {
            id: ids::EXT_DEMO_RAIL,
            group: ids::RAIL_APP,
            label: "Extensions demo",
            note: "A rail mode contributed through `ext::rail`, on only while Settings \u{203a} \
                   System \u{203a} Extensions demo is switched on.",
            slug: "ext-demo",
            icon: || KubiqIcon::ModeSink.into(),
            ui_id: ui_id::RAIL_MODE_EXT_DEMO,
            availability: Availability::When(|app, _cx| {
                app.sink.ext_demo_on && app.offers(crate::state::settings::Tier::Dev)
            }),
            has_pane_region: false,
            needs_project: false,
            opens_left: false,
            opens_right: false,
            centre: Some(render_centre),
            default_layout: None,
            // Not a place: the sink it lives beside is not addressable either.
            destination: None,
            furniture: None,
            side_furniture: None,
            on_enter: None,
            lens: None,
            tab_of: None,
        },
    );
}

fn render_centre(app: &AppState, _window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    empty::empty_page(
        "Extensions demo",
        "A rail mode contributed through `ext::rail::register`, gated by `Availability::When` — \
         on only while Settings \u{203a} System \u{203a} Extensions demo is switched on. Turn it \
         off there and this mode drops out of the rail entirely, in place.",
        KubiqIcon::ModeSink,
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .items_center()
                .text_size(crate::theme::font(Family::Chrome, Role::Meta))
                .text_color(crate::theme::text_faint())
                .child("Contributed through ext::rail::register — invariant 9's proof.")
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .child(ghost_button(
                            "ext-demo-open-panel",
                            None,
                            "Open the demo panel",
                            cx.listener(|this, _, _, cx| {
                                this.open_ext_panel(ids::EXT_DEMO_PANEL.0, cx)
                            }),
                        ))
                        .child(ghost_button(
                            "ext-demo-send",
                            None,
                            "Send a demo message",
                            cx.listener(|this, _, _, cx| send_demo(this, cx)),
                        )),
                )
                .child(reply_line(app))
                .into_any_element(),
        ),
    )
    .into_any_element()
}

/// The demo receiver's last answer, or what the button does.
fn reply_line(app: &AppState) -> String {
    match &app.sink.ext_demo_reply {
        Some(reply) => format!("The receiver took: {reply}"),
        None => "Send a demo message: the host has no handler for it and answers with a refusal, \
                 which the demo receiver takes."
            .to_string(),
    }
}

/// Send the demo's `Message::Ext`. The base host has no handler under the demo id, so it answers
/// with a refusal envelope, which [`receive`] takes.
fn send_demo(app: &mut AppState, cx: &mut Context<AppState>) {
    match ExtMessage::new(
        ids::EXT_DEMO_RECEIVER.0,
        &serde_json::json!({ "demo": true }),
    ) {
        Ok(message) => {
            app.sink.ext_demo_reply = Some("nothing yet: the message is out.".into());
            app.send_ext(message);
        }
        Err(error) => app.sink.ext_demo_reply = Some(error),
    }
    cx.notify();
}

/// Registers the demo extension panel (`ext::panel`): a panel whose home is the bottom dock,
/// opened from the demo rail mode. Like every extension panel, it is drawn while a project is on
/// screen.
pub fn panel(reg: &mut Registry<ExtPanelSpec>) {
    register_panel(
        reg,
        ExtPanelSpec {
            id: ids::EXT_DEMO_PANEL,
            title: |_, _, _: &App| SharedString::from("Extensions demo"),
            render: render_panel,
            closed: None,
            home: Region::Bottom,
        },
    );
}

fn render_panel(
    app: &AppState,
    _key: &str,
    _window: &mut Window,
    _cx: &mut Context<AppState>,
) -> AnyElement {
    div()
        .size_full()
        .p_3()
        .flex()
        .flex_col()
        .gap_1()
        .text_size(crate::theme::font(Family::Chrome, Role::Body))
        .text_color(crate::theme::text_muted())
        .child(
            "An extension panel, contributed through ext::panel::register with its home in the \
             bottom dock. Drag it to any region.",
        )
        .child(reply_line(app))
        .into_any_element()
}

/// Registers the demo receiver (`ext::message`) under the demo extension id.
pub fn receiver(reg: &mut Registry<ExtReceiverSpec>) {
    register_receiver(
        reg,
        ExtReceiverSpec {
            id: ids::EXT_DEMO_RECEIVER,
            receive,
        },
    );
}

fn receive(app: &mut AppState, message: ExtMessage, cx: &mut Context<AppState>) {
    app.sink.ext_demo_reply = Some(match message.refused {
        Some(reason) => format!("a refusal: {reason}"),
        None => format!("an answer: {}", message.payload),
    });
    cx.notify();
}
