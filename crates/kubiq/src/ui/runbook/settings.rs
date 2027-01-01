//! The runbook settings dialog: Environment, Secrets and Connections (Linux hosts).
//!
//! Save writes `env:`, `secrets:` and `connections:` into the buffer's frontmatter, which applies
//! when the tab is saved, like the gate. A secret value is write-only: its field is empty on open,
//! the value goes to the host with `SetSecret` and never into the buffer. A connection's SSH
//! profile is this machine's binding and goes to the host with `SetConnection`.

use super::*;

use kubiq_proto::settings::SshProfile;

use crate::state::navigator::subsequence;
use crate::state::runbook::{
    ConnRow, EnvRow, SecretRow, SettingsMenu, connection_slug, secret_field, unique_name,
};
use crate::ui::kit::{Width, text_field};
use gpui::Focusable as _;

const NAME_WIDTH: f32 = 170.;
const STATE_WIDTH: f32 = 140.;

/// The header's settings button.
pub(super) fn settings_button(key: &Key, book: &Runbook, cx: &mut Context<AppState>) -> AnyElement {
    let k = key.clone();
    let front = book.front.clone();
    let enabled = editable_doc(key, cx);
    button(
        eid("rb-settings", &key.1),
        IconName::Settings,
        "Runbook settings: environment, secrets and connections",
        enabled,
        cx,
        move |this, window, cx| this.runbook_open_settings(&k, &front, window, cx),
    )
}

/// Change the open form, then draw again.
fn with_form(
    key: &Key,
    f: impl FnOnce(&mut crate::state::runbook::SettingsForm, &mut Window, &mut Context<AppState>)
    + 'static,
) -> impl Fn(&mut AppState, &mut Window, &mut Context<AppState>) + 'static {
    let key = key.clone();
    let f = std::cell::Cell::new(Some(f));
    move |_this, window, cx| {
        let Some(f) = f.take() else {
            return;
        };
        let Some(mut form) = runbooks(cx)
            .tabs
            .get_mut(&key)
            .and_then(|t| t.settings.take())
        else {
            return;
        };
        f(&mut form, window, cx);
        with_tab(cx, &key, |t| t.settings = Some(form));
        cx.notify();
    }
}

/// Open a picker of the form (or close it when it is open), with an empty filter.
fn toggle_menu(
    key: &Key,
    menu: SettingsMenu,
) -> impl Fn(&mut AppState, &mut Window, &mut Context<AppState>) + 'static {
    let key = key.clone();
    move |_this, window, cx| {
        let Some(form) = runbooks(cx)
            .tabs
            .get_mut(&key)
            .and_then(|t| t.settings.as_mut())
        else {
            return;
        };
        let opening = form.open != Some(menu);
        form.open = opening.then_some(menu);
        let search = form.search.clone();
        if opening {
            search.update(cx, |s, cx| {
                s.set_value("", window, cx);
                s.focus(window, cx);
            });
        }
        cx.notify();
    }
}

fn close_menu(key: &Key) -> impl Fn(&mut AppState, &mut Window, &mut Context<AppState>) + 'static {
    let key = key.clone();
    move |_this, _w, cx| {
        if let Some(form) = runbooks(cx)
            .tabs
            .get_mut(&key)
            .and_then(|t| t.settings.as_mut())
        {
            form.open = None;
        }
        cx.notify();
    }
}

fn field(
    input: &Entity<InputState>,
    width: Option<f32>,
    window: &Window,
    cx: &gpui::App,
) -> AnyElement {
    let width = match width {
        Some(w) => Width::Fixed(px(w)),
        None => Width::Grow,
    };
    let id = ("rb-field", input.entity_id().as_u64() as usize);
    text_field(id, input, width, window, cx).into_any_element()
}

fn word(text: impl Into<gpui::SharedString>, colour: gpui::Rgba) -> AnyElement {
    div()
        .flex_none()
        .w(px(STATE_WIDTH))
        .truncate()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(colour)
        .child(text.into())
        .into_any_element()
}

fn row() -> gpui::Div {
    div().flex().items_center().gap_2()
}

/// The open settings dialog, if any.
pub(super) fn settings_dialog(
    key: &Key,
    profiles: &[SshProfile],
    buffer: &Entity<EditorState>,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let tab = runbooks(cx).tabs.get(key)?;
    let form = tab.settings.as_ref()?;
    let (env, secrets, connections) = (
        form.env.clone(),
        form.secrets.clone(),
        form.connections.clone(),
    );
    let (open, search, error) = (form.open, form.search.clone(), form.error.clone());
    let filed = tab.filed.clone();
    let entity = cx.entity();
    let mut body = div().flex().flex_col().gap_3().pt_1();

    // ── Environment
    let mut env_col = div().flex().flex_col().gap_1().child(kit::heading(
        "Environment",
        "Variables set for every cell. The values are text in the file.",
    ));
    for (n, r) in env.iter().enumerate() {
        env_col = env_col.child(
            row()
                .child(field(&r.key, Some(NAME_WIDTH), window, cx))
                .child(field(&r.value, None, window, cx))
                .child(remove(key, ("rb-set-env-rm", n), cx, move |f| {
                    if n < f.env.len() {
                        f.env.remove(n);
                    }
                })),
        );
    }
    env_col = env_col.child(add(
        key,
        "rb-set-env-add",
        "Add variable",
        cx,
        |f, window, cx| {
            f.env.push(EnvRow {
                key: input(window, cx, "NAME"),
                value: input(window, cx, "value"),
            })
        },
    ));
    body = body.child(env_col);

    // ── Secrets
    let mut sec_col = div().flex().flex_col().gap_1().child(kit::heading(
        "Secrets",
        "Variables whose values this host keeps outside the file. A run gets them in its \
         environment and masks them in its output. The file holds only the names.",
    ));
    for (n, r) in secrets.iter().enumerate() {
        let name = r.name.read(cx).value().trim().to_string();
        let saved = filed.as_ref().is_some_and(|f| f.secrets.contains(&name));
        let typed = !r.value.read(cx).value().is_empty();
        let state = match (typed, r.forget, saved) {
            (true, _, _) => word("Saved on Save", theme::text_faint()),
            (false, true, _) => word("Forgotten on Save", theme::warning()),
            (false, false, true) => word("Saved", theme::text_faint()),
            (false, false, false) => word("Not saved", theme::warning()),
        };
        let mut line = row()
            .child(field(&r.name, Some(NAME_WIDTH), window, cx))
            .child(field(&r.value, None, window, cx))
            .child(state);
        if saved && !r.forget && !typed {
            let forget = ui::handler(
                &entity,
                with_form(key, move |f, _w, _cx| {
                    if let Some(r) = f.secrets.get_mut(n) {
                        r.forget = true;
                    }
                }),
            );
            line = line.child(kit::ghost_button(
                ("rb-set-sec-forget", n),
                None,
                "Forget",
                move |_, window, cx| forget(window, cx),
            ));
        }
        sec_col = sec_col.child(line.child(remove(key, ("rb-set-sec-rm", n), cx, move |f| {
            if n < f.secrets.len() {
                f.secrets.remove(n);
            }
        })));
    }
    sec_col = sec_col.child(add(
        key,
        "rb-set-sec-add",
        "Add secret",
        cx,
        |f, window, cx| {
            f.secrets.push(SecretRow {
                name: input(window, cx, "NAME"),
                value: secret_field(window, cx),
                forget: false,
            })
        },
    ));
    body = body.child(sec_col);

    // ── Connections
    let needle = search.read(cx).value().trim().to_lowercase();
    let focused = search.read(cx).focus_handle(cx).is_focused(window);
    let shown = |menu: SettingsMenu| -> Vec<usize> {
        (0..profiles.len())
            .filter(|&i| {
                open != Some(menu) || needle.is_empty() || subsequence(&needle, &profiles[i].name)
            })
            .collect()
    };
    let hosts = shown(SettingsMenu::Hosts);
    let ticked: Vec<usize> = hosts
        .iter()
        .enumerate()
        .filter(|(_, i)| {
            connections
                .iter()
                .any(|c| c.profile == Some(profiles[**i].id))
        })
        .map(|(n, _)| n)
        .collect();
    let host_ids: Vec<(kubiq_proto::ids::SshProfileId, String)> = hosts
        .iter()
        .map(|&i| (profiles[i].id, profiles[i].name.clone()))
        .collect();
    let mut hosts_picker = kit::MultiPicker::new(eid("rb-set-hosts", &key.1), "No hosts")
        .icon(IconName::Globe)
        .items(hosts.iter().map(|&i| profiles[i].name.clone()))
        .selected(ticked)
        .open(open == Some(SettingsMenu::Hosts))
        .style(kit::PickerStyle::Field)
        .search(&search, focused)
        .above_modal()
        .on_toggle(ui::handler(&entity, toggle_menu(key, SettingsMenu::Hosts)))
        .on_dismiss(ui::handler(&entity, close_menu(key)));
    {
        let k = key.clone();
        hosts_picker =
            hosts_picker.on_pick(ui::indexed(&entity, move |this, index, window, cx| {
                let Some((id, name)) = host_ids.get(index).cloned() else {
                    return;
                };
                with_form(&k, move |f, window, cx| {
                    if f.connections.iter().any(|c| c.profile == Some(id)) {
                        f.connections.retain(|c| c.profile != Some(id));
                        f.open = Some(SettingsMenu::Hosts);
                        return;
                    }
                    let taken: Vec<String> = f
                        .connections
                        .iter()
                        .map(|c| c.name.read(cx).value().trim().to_string())
                        .collect();
                    let name = unique_name(&connection_slug(&name), &taken);
                    let field = input(window, cx, "name");
                    field.update(cx, |s, cx| s.set_value(name, window, cx));
                    f.connections.push(ConnRow {
                        name: field,
                        profile: Some(id),
                        touched: true,
                    });
                })(this, window, cx)
            }));
    }
    let mut conn_col = div()
        .flex()
        .flex_col()
        .gap_1()
        .child(kit::heading(
            "Connections",
            "Linux hosts a cell can run on, with target=<name>. The file holds the names. Each \
             host binds a name to one of its SSH profiles (Settings, SSH hosts).",
        ))
        .child(row().child(div().flex_1().min_w(px(0.)).child(hosts_picker)));
    if profiles.is_empty() {
        conn_col = conn_col.child(word(
            "No SSH profiles: add one in Settings",
            theme::text_faint(),
        ));
    }
    for (n, r) in connections.iter().enumerate() {
        let name = r.name.read(cx).value().trim().to_string();
        let menu = SettingsMenu::Row(n);
        let rows = shown(menu);
        let label = match r.profile {
            None => "Choose a profile".to_string(),
            Some(id) => profiles
                .iter()
                .find(|p| p.id == id)
                .map_or_else(|| "Missing profile".to_string(), |p| p.name.clone()),
        };
        let ids: Vec<kubiq_proto::ids::SshProfileId> =
            rows.iter().map(|&i| profiles[i].id).collect();
        let mut picker = kit::Picker::new(eid2("rb-set-conn-p", &key.1, n.to_string()), label)
            .items(rows.iter().map(|&i| profiles[i].name.clone()))
            .open(open == Some(menu))
            .style(kit::PickerStyle::Field)
            .search(&search, focused)
            .above_modal()
            .on_toggle(ui::handler(&entity, toggle_menu(key, menu)))
            .on_dismiss(ui::handler(&entity, close_menu(key)));
        if let Some(sel) = ids.iter().position(|id| Some(*id) == r.profile) {
            picker = picker.selected(sel);
        }
        {
            let k = key.clone();
            picker = picker.on_pick(ui::indexed(&entity, move |this, index, window, cx| {
                let Some(id) = ids.get(index).copied() else {
                    return;
                };
                with_form(&k, move |f, _w, _cx| {
                    if let Some(r) = f.connections.get_mut(n) {
                        r.profile = Some(id);
                        r.touched = true;
                    }
                    f.open = None;
                })(this, window, cx)
            }));
        }
        let bound = filed
            .as_ref()
            .and_then(|f| f.connections.get(&name).copied());
        let state = match (r.profile, bound) {
            (None, _) => word("Not bound on this host", theme::warning()),
            (Some(p), Some(b)) if p == b => word("Bound", theme::text_faint()),
            (Some(_), _) => word("Bound on Save", theme::text_faint()),
        };
        conn_col = conn_col.child(
            row()
                .child(field(&r.name, Some(NAME_WIDTH), window, cx))
                .child(div().flex_1().min_w(px(0.)).child(picker))
                .child(state)
                .child(remove(key, ("rb-set-conn-rm", n), cx, move |f| {
                    if n < f.connections.len() {
                        f.connections.remove(n);
                    }
                    f.open = None;
                })),
        );
    }
    body = body.child(conn_col);

    // ── Footer
    let problem = error.or_else(|| filed.as_ref().and_then(|f| f.error.clone()));
    let (k_save, k_cancel, b) = (key.clone(), key.clone(), buffer.clone());
    let cancel = {
        let k = k_cancel.clone();
        ui::handler(&entity, move |_this, _w, cx| {
            with_tab(cx, &k, |t| t.settings = None);
            cx.notify();
        })
    };
    let save = ui::handler(&entity, move |this, window, cx| {
        this.runbook_save_settings(&k_save, &b, window, cx)
    });
    let footer = div()
        .flex()
        .flex_1()
        .min_w(px(0.))
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w(px(0.)).when_some(problem, |d, p| {
            d.child(kit::elided(
                "rb-set-error",
                p,
                theme::danger(),
                theme::font(Family::Chrome, Role::Meta),
            ))
        }))
        .child(kit::ghost_button(
            "rb-set-cancel",
            None,
            "Cancel",
            move |_, window, cx| cancel(window, cx),
        ))
        .child(kit::primary_button(
            "rb-set-save",
            None,
            "Save",
            move |_, window, cx| save(window, cx),
        ))
        .into_any_element();
    let dismiss = ui::handler(&entity, move |_this, _w, cx| {
        with_tab(cx, &k_cancel, |t| t.settings = None);
        cx.notify();
    });
    Some(kit::modal_sized(
        "rb-settings",
        theme::accent(),
        680.,
        None,
        "Runbook settings",
        None,
        body.into_any_element(),
        footer,
        dismiss,
        window,
    ))
}

fn input(window: &mut Window, cx: &mut Context<AppState>, hint: &str) -> Entity<InputState> {
    let hint = hint.to_string();
    cx.new(|cx| InputState::new(window, cx).placeholder(hint))
}

fn remove(
    key: &Key,
    id: (&'static str, usize),
    cx: &mut Context<AppState>,
    f: impl FnOnce(&mut crate::state::runbook::SettingsForm) + 'static,
) -> AnyElement {
    button(
        id.into(),
        IconName::Close,
        "Remove",
        true,
        cx,
        with_form(key, move |form, _w, _cx| f(form)),
    )
}

fn add(
    key: &Key,
    id: &'static str,
    label: &'static str,
    cx: &mut Context<AppState>,
    f: impl Fn(&mut crate::state::runbook::SettingsForm, &mut Window, &mut Context<AppState>) + 'static,
) -> AnyElement {
    let (entity, k, f) = (cx.entity(), key.clone(), Rc::new(f));
    div()
        .child(kit::ghost_button(
            id,
            Some(IconName::Plus),
            label,
            move |_, window, cx| {
                let f = f.clone();
                ui::handler(
                    &entity,
                    with_form(&k, move |form, window, cx| f(form, window, cx)),
                )(window, cx)
            },
        ))
        .into_any_element()
}
