//! The listing tab (`PanelKind::StoreListing`): one centre tab per opened folder of a storage
//! connection.
//!
//! From the top: the navigation row (back, forward, up, the breadcrumb, the prefix filter,
//! Refresh), the action row (Upload, Download, Open, New folder, Delete, Get link), the tab's
//! in-place question, the status line, the table (Name, Size, Modified, Type, folders first) with
//! Load more, the metadata line of a single selected object, and the transfer strip.
//!
//! The write controls are hidden when the connection is read-only or its driver cannot write.
//! This file draws. Every gesture is a method of [`AppState`] in `app/store.rs`.

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    px,
};
use gpui_component::{Icon, IconName, Sizable as _, Size};
use kubiq_proto::ids::StoreConnId;
use kubiq_proto::store::{Entry, EntryKind};

use crate::app::AppState;
use crate::state::settings::Status;
use crate::state::store::{
    ListingPrompt, StoreListingTab, StoreState, TransferState, human_size, human_time,
    store_listing_from_key,
};
use crate::theme::{self, Family, Role};
use crate::ui::dock::TabInfo;
use crate::ui::explorer::{DraggedPath, Ghost};
use crate::ui::kit::settings::{inline_confirm, status_line};
use crate::ui::kit::{
    Width, elided_with, ghost_button, ghost_button_if, icon_button_if, loading, meter,
    primary_button, text_field, type_tag,
};
use crate::ui::viewer::note;

/// The Size column's width at `ui_scale = 1.0`.
const SIZE_WIDTH: f32 = 90.0;
/// The Modified column's width at `ui_scale = 1.0`.
const MODIFIED_WIDTH: f32 = 130.0;
/// The Type column's width at `ui_scale = 1.0`.
const TYPE_WIDTH: f32 = 80.0;
/// The prefix filter's width at `ui_scale = 1.0`.
const FILTER_WIDTH: f32 = 180.0;
/// The ages a shared link can have: label and seconds.
const LINK_AGES: [(&str, u64); 3] = [("15 min", 900), ("1 hour", 3600), ("1 day", 86_400)];

/// What a drag from a listing row carries: the objects of one root of one connection. A project
/// folder in the IDE explorer takes it as a download (`ui/explorer.rs`).
#[derive(Clone)]
pub struct DraggedObjects {
    pub conn: StoreConnId,
    pub root: String,
    pub keys: Vec<String>,
}

/// The tab: the folder's name, and the root and prefix as the tooltip.
pub fn tab(app: &AppState, key: &str, cx: &App) -> TabInfo {
    if let Some(tab) = app.store(cx).and_then(|store| store.listing(key)) {
        return TabInfo {
            label: tab.label().into(),
            tooltip: Some(format!("{}/{}", tab.root, tab.prefix).into()),
            ..TabInfo::default()
        };
    }
    let label = store_listing_from_key(key)
        .map(|(_, root, prefix)| match prefix.is_empty() {
            true => root,
            false => crate::state::store::prefix_name(&prefix).to_string(),
        })
        .unwrap_or_else(|| "Storage".to_string());
    TabInfo {
        label: label.into(),
        ..TabInfo::default()
    }
}

/// The tab body.
pub fn render(
    app: &AppState,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(store) = app.store(cx) else {
        return note("No project", theme::text_faint());
    };
    let Some(tab) = store.listing(key) else {
        return note("This folder is not open", theme::text_faint());
    };
    let writes = store.writes(tab.conn);
    let mut body = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .min_w(px(0.))
        .child(nav_row(tab, key, window, cx))
        .child(action_row(store, tab, key, writes, cx));
    if let Some(prompt) = &tab.prompt {
        body = body.child(prompt_row(prompt, tab, key, window, cx));
    }
    if let Some(problem) = tab.notice.as_ref().or(tab.error.as_ref()) {
        let mut line = div().px_3().py_1().flex().items_center().gap_2().child(
            div()
                .flex_1()
                .child(status_line(Status::Error, &problem.message)),
        );
        if let Some(url) = problem.consent_url.clone() {
            line = line.child(primary_button(
                "store-consent",
                Some(IconName::ExternalLink),
                "Grant consent",
                cx.listener(move |this, _, _, cx| this.open_store_consent(url.clone(), cx)),
            ));
        }
        body = body.child(line);
    }
    body = body.child(table(store, tab, key, writes, cx));
    if let Some(line) = meta_line(tab) {
        body = body.child(line);
    }
    body = body.child(transfer_strip(store, tab, cx));
    body.into_any_element()
}

/// Back, forward, up, the breadcrumb, the filter and Refresh.
fn nav_row(
    tab: &StoreListingTab,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let k = key.to_string();
    let back = icon_button_if(
        "store-back",
        IconName::ArrowLeft,
        "Back",
        !tab.back.is_empty(),
        cx.listener(move |this, _, _, cx| this.store_back(&k, cx)),
    );
    let k = key.to_string();
    let forward = icon_button_if(
        "store-forward",
        IconName::ArrowRight,
        "Forward",
        !tab.forward.is_empty(),
        cx.listener(move |this, _, _, cx| this.store_forward(&k, cx)),
    );
    let k = key.to_string();
    let up = icon_button_if(
        "store-up",
        IconName::ArrowUp,
        "Up one folder",
        !tab.prefix.is_empty(),
        cx.listener(move |this, _, _, cx| this.store_up(&k, cx)),
    );
    let meta = theme::font(Family::Chrome, Role::Meta);
    let mut crumbs = div()
        .flex()
        .flex_1()
        .min_w(px(0.))
        .items_center()
        .gap_1()
        .overflow_hidden();
    let all = tab.crumbs();
    let last = all.len().saturating_sub(1);
    for (ix, (label, prefix)) in all.into_iter().enumerate() {
        if ix > 0 {
            crumbs = crumbs.child(
                div()
                    .flex_none()
                    .text_size(meta)
                    .text_color(theme::text_faint())
                    .child("/"),
            );
        }
        let k = key.to_string();
        let colour = match ix == last {
            true => theme::text(),
            false => theme::text_muted(),
        };
        crumbs = crumbs.child(
            div()
                .id(("store-crumb", ix))
                .flex_none()
                .cursor_pointer()
                .text_size(meta)
                .text_color(colour)
                .hover(|style| style.text_color(theme::text()))
                .child(label)
                .on_click(
                    cx.listener(move |this, _, _, cx| this.store_enter(&k, prefix.clone(), cx)),
                ),
        );
    }
    let k = key.to_string();
    let refresh = icon_button_if(
        "store-refresh",
        IconName::RefreshCw,
        "Refresh",
        true,
        cx.listener(move |this, _, _, cx| this.store_refresh(&k, cx)),
    );
    let mut row = div()
        .h(px(34.))
        .px_2()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .border_b_1()
        .border_color(theme::border())
        .child(back)
        .child(forward)
        .child(up)
        .child(crumbs);
    if let Some(widgets) = &tab.widgets {
        row = row.child(text_field(
            "store-filter",
            &widgets.filter,
            Width::Fixed(px(FILTER_WIDTH)),
            window,
            cx,
        ));
    }
    row.child(refresh).into_any_element()
}

/// Upload, Download, Open, New folder, Delete and Get link.
fn action_row(
    store: &StoreState,
    tab: &StoreListingTab,
    key: &str,
    writes: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let objects = tab.selected_objects().len();
    let picked = tab.selected_refs().len();
    let single = tab.single_object().is_some();
    let mut row = div()
        .h(px(34.))
        .px_2()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .border_b_1()
        .border_color(theme::border());
    if writes {
        let k = key.to_string();
        row = row.child(ghost_button(
            "store-upload",
            Some(IconName::ArrowUp),
            "Upload",
            cx.listener(move |this, _, window, cx| this.store_upload(&k, window, cx)),
        ));
    }
    let k = key.to_string();
    row = row.child(ghost_button_if(
        "store-download",
        Some(IconName::ArrowDown),
        "Download",
        objects > 0,
        "Select one or more files.",
        cx.listener(move |this, _, window, cx| this.store_download(&k, window, cx)),
    ));
    let k = key.to_string();
    row = row.child(ghost_button_if(
        "store-open",
        Some(IconName::File),
        "Open",
        single,
        "Select one file.",
        cx.listener(move |this, _, _, cx| this.store_open_selected(&k, cx)),
    ));
    let k = key.to_string();
    row = row.child(ghost_button_if(
        "store-preview",
        Some(IconName::Eye),
        "Preview",
        single,
        "Select one file.",
        cx.listener(move |this, _, _, cx| this.store_open_preview(&k, cx)),
    ));
    if writes {
        let k = key.to_string();
        row = row.child(ghost_button(
            "store-new-folder",
            Some(IconName::Plus),
            "New folder",
            cx.listener(move |this, _, window, cx| {
                this.store_prompt(&k, Some(ListingPrompt::NewFolder), window, cx)
            }),
        ));
        let k = key.to_string();
        row = row.child(ghost_button_if(
            "store-delete",
            Some(IconName::Delete),
            "Delete",
            picked > 0,
            "Select what to delete.",
            cx.listener(move |this, _, window, cx| {
                this.store_prompt(&k, Some(ListingPrompt::Delete), window, cx)
            }),
        ));
    }
    if store.presigns(tab.conn) {
        let k = key.to_string();
        row = row.child(ghost_button_if(
            "store-link",
            Some(IconName::Copy),
            "Get link",
            single,
            "Select one file.",
            cx.listener(move |this, _, window, cx| {
                this.store_prompt(&k, Some(ListingPrompt::Link), window, cx)
            }),
        ));
    }
    if picked > 0 {
        row = row.child(
            div()
                .ml_auto()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_muted())
                .child(format!("{picked} selected")),
        );
    }
    row.into_any_element()
}

/// The tab's in-place question: a folder name, a delete confirm, or a link age.
fn prompt_row(
    prompt: &ListingPrompt,
    tab: &StoreListingTab,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let k = key.to_string();
    let cancel = cx.listener(move |this, _, window, cx| this.store_prompt(&k, None, window, cx));
    let row = div()
        .px_3()
        .py_1p5()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(theme::border());
    match prompt {
        ListingPrompt::NewFolder => {
            let mut row = row.child(
                div()
                    .text_size(theme::font(Family::Chrome, Role::Meta))
                    .text_color(theme::text_muted())
                    .child("Folder name"),
            );
            if let Some(widgets) = &tab.widgets {
                row = row.child(text_field(
                    "store-folder-name",
                    &widgets.folder,
                    Width::Grow,
                    window,
                    cx,
                ));
            }
            let k = key.to_string();
            row.child(primary_button(
                "store-folder-create",
                None,
                "Create",
                cx.listener(move |this, _, _, cx| this.store_mkdir_confirm(&k, cx)),
            ))
            .child(ghost_button("store-folder-cancel", None, "Cancel", cancel))
            .into_any_element()
        }
        ListingPrompt::Delete => {
            let count = tab.selected_refs().len();
            let text = match count {
                1 => "Delete 1 item? This cannot be undone.".to_string(),
                n => format!("Delete {n} items? This cannot be undone."),
            };
            let k = key.to_string();
            row.child(div().flex_1().child(inline_confirm(
                "store-delete-confirm",
                &text,
                "Delete",
                "Keep",
                true,
                cx.listener(move |this, _, _, cx| this.store_delete_confirm(&k, cx)),
                cancel,
            )))
            .into_any_element()
        }
        ListingPrompt::Link => {
            let mut row = row.child(
                div()
                    .text_size(theme::font(Family::Chrome, Role::Meta))
                    .text_color(theme::text_muted())
                    .child("Link valid for"),
            );
            for (ix, (label, secs)) in LINK_AGES.iter().enumerate() {
                let k = key.to_string();
                let secs = *secs;
                row = row.child(ghost_button(
                    ("store-link-age", ix),
                    None,
                    *label,
                    cx.listener(move |this, _, _, cx| this.store_presign(&k, secs, cx)),
                ));
            }
            row.child(ghost_button("store-link-cancel", None, "Cancel", cancel))
                .into_any_element()
        }
    }
}

/// The header, the rows and Load more. Where the connection writes, a project file dragged from
/// the IDE explorer and dropped here uploads into the folder on screen.
fn table(
    store: &StoreState,
    tab: &StoreListingTab,
    key: &str,
    writes: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let font = theme::font(Family::Content, Role::Dense);
    let meta = theme::font(Family::Chrome, Role::Meta);
    let head = |label: &'static str| {
        div()
            .text_size(meta)
            .text_color(theme::text_muted())
            .child(label)
    };
    let header = div()
        .h(px(26.))
        .px_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(theme::border())
        .child(head("Name").flex_1().min_w(px(0.)))
        .child(head("Size").w(px(SIZE_WIDTH)).flex_none())
        .child(head("Modified").w(px(MODIFIED_WIDTH)).flex_none())
        .child(head("Type").w(px(TYPE_WIDTH)).flex_none());
    let mut rows = div()
        .id("store-rows")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll();
    for (ix, entry) in tab.entries.iter().enumerate() {
        let selected = tab.selected.contains(&entry.key);
        let keys = store.drag_objects(key, &entry.key);
        let drag = (!keys.is_empty()).then(|| DraggedObjects {
            conn: tab.conn,
            root: tab.root.clone(),
            keys,
        });
        rows = rows.child(entry_row(
            ix,
            entry,
            selected,
            key,
            drag,
            f32::from(font),
            cx,
        ));
    }
    if tab.entries.is_empty() && !tab.loading && tab.error.is_none() {
        let text = match tab.filter.is_empty() {
            true => "This folder is empty.",
            false => "Nothing starts with this filter.",
        };
        rows = rows.child(
            div()
                .p_3()
                .text_size(meta)
                .text_color(theme::text_faint())
                .child(text),
        );
    }
    if tab.loading {
        rows = rows.child(
            div()
                .p_3()
                .child(loading("store-listing-loading", Some("Loading\u{2026}"))),
        );
    } else if tab.cursor.is_some() {
        let k = key.to_string();
        rows = rows.child(div().p_2().child(ghost_button(
            "store-more",
            None,
            "Load more",
            cx.listener(move |this, _, _, cx| this.store_load_more(&k, cx)),
        )));
    }
    let frame = div()
        .id("store-table")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .child(header)
        .child(crate::ui::kit::scroll_area("store-rows-bar", rows));
    if !writes {
        return frame.into_any_element();
    }
    let k = key.to_string();
    frame
        .drag_over::<DraggedPath>(|style, _, _, _| style.bg(theme::accent_soft()))
        .on_drop(cx.listener(move |this, dragged: &DraggedPath, _, cx| {
            this.store_drop_upload(&k, dragged.0.clone(), cx);
        }))
        .into_any_element()
}

/// One entry of the table.
fn entry_row(
    ix: usize,
    entry: &Entry,
    selected: bool,
    key: &str,
    drag: Option<DraggedObjects>,
    font: f32,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let meta = theme::font(Family::Chrome, Role::Meta);
    let icon = match entry.kind {
        EntryKind::Dir => IconName::Folder,
        EntryKind::Object | EntryKind::Link => IconName::File,
    };
    let kind = match entry.kind {
        EntryKind::Dir => "Folder".to_string(),
        EntryKind::Link => "Link".to_string(),
        EntryKind::Object => entry
            .name
            .rsplit_once('.')
            .filter(|(stem, ext)| !stem.is_empty() && !ext.is_empty() && ext.len() <= 8)
            .map(|(_, ext)| ext.to_uppercase())
            .unwrap_or_else(|| "File".to_string()),
    };
    let cell = |text: String, width: f32| {
        div()
            .w(px(width))
            .flex_none()
            .text_size(meta)
            .text_color(theme::text_muted())
            .overflow_hidden()
            .child(text)
    };
    let k = key.to_string();
    let entry_key = entry.key.clone();
    let mut row = div()
        .id(("store-entry", ix))
        .h(px(font + 10.))
        .px_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .child(
            div()
                .flex()
                .flex_1()
                .min_w(px(0.))
                .items_center()
                .gap_1p5()
                .child(
                    Icon::new(icon)
                        .with_size(Size::XSmall)
                        .text_color(theme::text_muted()),
                )
                .child(elided_with(
                    ("store-entry-name", ix),
                    entry.name.clone(),
                    entry.key.clone(),
                    theme::text(),
                    px(font),
                )),
        )
        .child(cell(
            entry.size.map(human_size).unwrap_or_default(),
            SIZE_WIDTH,
        ))
        .child(cell(
            entry.modified.map(human_time).unwrap_or_default(),
            MODIFIED_WIDTH,
        ))
        .child(cell(kind, TYPE_WIDTH))
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            let mods = event.modifiers();
            this.click_store_entry(
                &k,
                entry_key.clone(),
                event.click_count(),
                mods.secondary(),
                mods.shift,
                cx,
            );
        }));
    row = match selected {
        true => row.bg(theme::selected()),
        false => row.hover(|style| style.bg(theme::hover())),
    };
    // An object drags onto a project folder: a download. A folder row does not drag.
    if let Some(drag) = drag {
        let ghost: SharedString = match drag.keys.len() {
            1 => entry.name.clone().into(),
            n => format!("{n} files").into(),
        };
        row = row.on_drag(drag, move |_, _, _, cx: &mut App| {
            let ghost = ghost.clone();
            cx.new(|_| Ghost(ghost))
        });
    }
    row.into_any_element()
}

/// The facts of the single selected object, from `StoreStat`.
fn meta_line(tab: &StoreListingTab) -> Option<AnyElement> {
    let (key, answer) = tab.meta.as_ref()?;
    let text = match answer {
        None => format!("{key}: reading\u{2026}"),
        Some(Err(failure)) => format!("{key}: {}", failure.message),
        Some(Ok(meta)) => {
            let mut parts = vec![key.clone(), human_size(meta.size)];
            if let Some(at) = meta.modified {
                parts.push(human_time(at));
            }
            if let Some(kind) = &meta.content_type {
                parts.push(kind.clone());
            }
            if let Some(etag) = &meta.etag {
                parts.push(format!("ETag {etag}"));
            }
            parts.extend(meta.extra.iter().map(|(k, v)| format!("{k}: {v}")));
            parts.join("  \u{00b7}  ")
        }
    };
    Some(
        div()
            .px_3()
            .py_1()
            .flex_none()
            .border_t_1()
            .border_color(theme::border())
            .text_size(theme::font(Family::Chrome, Role::Meta))
            .text_color(theme::text_muted())
            .overflow_hidden()
            .child(text)
            .into_any_element(),
    )
}

/// The running transfers of this tab's connection, each with a bar and Cancel.
fn transfer_strip(
    store: &StoreState,
    tab: &StoreListingTab,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let mut strip = div().flex().flex_col().flex_none();
    for (ix, transfer) in store
        .transfers
        .iter()
        .filter(|t| t.conn == tab.conn)
        .enumerate()
    {
        let verb = match transfer.upload {
            true => "Uploading",
            false => "Downloading",
        };
        let amount = match transfer.total {
            Some(total) => format!("{} of {}", human_size(transfer.done), human_size(total)),
            None => human_size(transfer.done),
        };
        let id = transfer.id;
        let cancelling = transfer.state == TransferState::Cancelling;
        let control = match cancelling {
            true => type_tag("Stopping"),
            false => ghost_button(
                ("store-transfer-cancel", ix),
                Some(IconName::Close),
                "Cancel",
                cx.listener(move |this, _, _, cx| this.store_cancel(id, cx)),
            )
            .into_any_element(),
        };
        strip = strip.child(
            div()
                .px_3()
                .py_1()
                .flex()
                .flex_col()
                .gap_1()
                .border_t_1()
                .border_color(theme::border())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .text_size(theme::font(Family::Chrome, Role::Meta))
                                .text_color(theme::text())
                                .child(format!("{verb} {} \u{2014} {amount}", transfer.label)),
                        )
                        .child(control),
                )
                .child(meter(transfer.fraction().unwrap_or(0.0), theme::accent())),
        );
    }
    strip.into_any_element()
}
