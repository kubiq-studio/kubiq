//! The section `⋯` menu, the shell menu, the delete and rename dialogs, and the structural verbs.

use super::*;

/// The `⋯` of a section: opens its menu where the pointer went down.
pub(super) fn more_button(
    key: &Key,
    section: Section,
    id: gpui::ElementId,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let (entity, k) = (cx.entity(), key.clone());
    kit::icon_button_tip(
        id,
        IconName::EllipsisVertical,
        "More",
        true,
        move |event, window, cx| {
            let at = event.position();
            let at: (f32, f32) = (at.x.into(), at.y.into());
            let (k, section) = (k.clone(), section.clone());
            handler(&entity, move |_this, _w, cx| {
                with_tab(cx, &k, |t| t.menu = Some((section.clone(), at)));
                cx.notify();
            })(window, cx)
        },
    )
    .into_any_element()
}

/// What a section menu row does.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Verb {
    AddCode,
    AddMarkdown,
    MoveUp,
    MoveDown,
    Rename,
    DeleteRuns,
    Delete,
}

/// The open `⋯` menu of a section, if any.
pub(super) fn section_menu(
    key: &Key,
    book: &Runbook,
    buffer: &Entity<EditorState>,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let (section, at) = runbooks(cx).tabs.get(key)?.menu.clone()?;
    let cell = matches!(section, Section::Cell(_));
    let mut rows: Vec<(kit::ContextItem, Option<Verb>)> = vec![
        (
            kit::ContextItem::new("Code after").icon(IconName::Plus),
            Some(Verb::AddCode),
        ),
        (
            kit::ContextItem::new("Markdown after").icon(IconName::Plus),
            Some(Verb::AddMarkdown),
        ),
        (kit::ContextItem::separator(), None),
        (
            kit::ContextItem::new("Move up").icon(IconName::ArrowUp),
            Some(Verb::MoveUp),
        ),
        (
            kit::ContextItem::new("Move down").icon(IconName::ArrowDown),
            Some(Verb::MoveDown),
        ),
    ];
    if cell {
        rows.push((
            kit::ContextItem::new("Rename…").icon(kit::KubiqIcon::ActionEdit),
            Some(Verb::Rename),
        ));
    }
    rows.push((kit::ContextItem::separator(), None));
    if cell {
        rows.push((
            kit::ContextItem::new("Delete all runs").icon(kit::KubiqIcon::ActionDelete),
            Some(Verb::DeleteRuns),
        ));
    }
    rows.push((
        kit::ContextItem::new("Delete").icon(kit::KubiqIcon::ActionDelete),
        Some(Verb::Delete),
    ));
    let verbs: Vec<Option<Verb>> = rows.iter().map(|(_, v)| *v).collect();
    let items: Vec<kit::ContextItem> = rows.into_iter().map(|(i, _)| i).collect();
    let head = match &section {
        Section::Prose(i) => Some(*i),
        Section::Cell(id) => book.cell(id).map(|c| c.block),
    };
    let entity = cx.entity();
    let (k1, k2, b) = (key.clone(), key.clone(), buffer.clone());
    Some(
        kit::context_menu(
            eid("rb-menu", &key.1),
            gpui::point(px(at.0), px(at.1)),
            items,
            ui::indexed(&entity, move |this, index, window, cx| {
                with_tab(cx, &k1, |t| t.menu = None);
                if let Some(Some(verb)) = verbs.get(index) {
                    section_verb(this, &k1, &b, &section, head, *verb, window, cx);
                }
                cx.notify();
            }),
            handler(&entity, move |_this, _w, cx| {
                with_tab(cx, &k2, |t| t.menu = None);
                cx.notify();
            }),
        )
        .into_any_element(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn section_verb(
    _this: &mut AppState,
    key: &Key,
    buffer: &Entity<EditorState>,
    section: &Section,
    head: Option<usize>,
    verb: Verb,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    match verb {
        Verb::AddCode | Verb::AddMarkdown => {
            open_new(key, buffer, head, verb == Verb::AddCode, window, cx)
        }
        Verb::Delete => {
            with_tab(cx, key, |t| {
                t.delete = Some(Delete::Section(section.clone()))
            });
        }
        Verb::DeleteRuns => {
            if let Section::Cell(id) = section {
                with_tab(cx, key, |t| {
                    t.delete = Some(Delete::Runs { cell: id.clone() })
                });
            }
        }
        Verb::Rename => {
            if let Section::Cell(id) = section {
                let field = cx.new(|cx| InputState::new(window, cx).default_value(id.clone()));
                field.update(cx, |s, cx| s.focus(window, cx));
                with_tab(cx, key, |t| t.rename = Some((id.clone(), field)));
            }
        }
        Verb::MoveUp | Verb::MoveDown => {
            move_section(key, buffer, section, verb == Verb::MoveUp, window, cx);
        }
    }
}

/// The open shell menu, if any: the interpreters a cell's fence may name.
pub(super) fn shell_menu(
    key: &Key,
    buffer: &Entity<EditorState>,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let (cell, at) = runbooks(cx).tabs.get(key)?.shell_menu.clone()?;
    let items = edit::SHELLS
        .iter()
        .map(|(label, _)| kit::ContextItem::new(*label))
        .collect();
    let entity = cx.entity();
    let (k1, k2, b) = (key.clone(), key.clone(), buffer.clone());
    Some(
        kit::context_menu(
            eid("rb-shell-menu", &key.1),
            gpui::point(px(at.0), px(at.1)),
            items,
            ui::indexed(&entity, move |_this, index, window, cx| {
                with_tab(cx, &k1, |t| t.shell_menu = None);
                if let Some((_, lang)) = edit::SHELLS.get(index) {
                    let text = b.read(cx).value().to_string();
                    if let Some(new) = edit::set_cell_lang(&text, &cell, lang)
                        && new != text
                    {
                        b.update(cx, |s, cx| s.replace_all(new, window, cx));
                    }
                }
                cx.notify();
            }),
            handler(&entity, move |_this, _w, cx| {
                with_tab(cx, &k2, |t| t.shell_menu = None);
                cx.notify();
            }),
        )
        .into_any_element(),
    )
}

/// The open delete confirmation or rename prompt, if any.
pub(super) fn dialogs(
    key: &Key,
    buffer: &Entity<EditorState>,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let (delete, rename) = {
        let tab = runbooks(cx).tabs.get(key)?;
        (tab.delete.clone(), tab.rename.clone())
    };
    let entity = cx.entity();
    if let Some(delete) = delete {
        let (title, message) = match &delete {
            Delete::Section(Section::Cell(id)) => (
                "Delete cell",
                format!("Delete #{id} from the document? Its runs stay in the evidence."),
            ),
            Delete::Section(Section::Prose(_)) => (
                "Delete section",
                "Delete this markdown section from the document?".to_string(),
            ),
            Delete::Run { cell, attempt } => (
                "Delete run",
                format!("Delete run {attempt} of #{cell}, its output and its log?"),
            ),
            Delete::Runs { cell } => (
                "Delete all runs",
                format!("Delete every run of #{cell}, their outputs and their logs?"),
            ),
        };
        let (k1, k2, b) = (key.clone(), key.clone(), buffer.clone());
        return Some(kit::confirm_modal(
            "rb-delete",
            title,
            &message,
            "Delete",
            true,
            handler(&entity, move |this, window, cx| {
                with_tab(cx, &k1, |t| t.delete = None);
                confirm_delete(this, &k1, &b, &delete, window, cx);
                cx.notify();
            }),
            handler(&entity, move |_this, _w, cx| {
                with_tab(cx, &k2, |t| t.delete = None);
                cx.notify();
            }),
            window,
        ));
    }
    let (from, field) = rename?;
    let to = field.read(cx).value().trim().to_string();
    let valid = to != from && structure::valid_id(&to);
    let (k1, k2, f) = (key.clone(), key.clone(), field.clone());
    Some(kit::prompt_modal(
        "rb-rename",
        "Rename cell",
        Some(
            "A new id for the cell. Its runs, and every needs= and check-of= that names it, follow.",
        ),
        "Id",
        &field,
        "Rename",
        valid,
        handler(&entity, move |this, _w, cx| {
            let to = f.read(cx).value().trim().to_string();
            with_tab(cx, &k1, |t| t.rename = None);
            rename_cell(this, &k1, &from, &to, cx);
            cx.notify();
        }),
        handler(&entity, move |_this, _w, cx| {
            with_tab(cx, &k2, |t| t.rename = None);
            cx.notify();
        }),
        window,
        cx,
    ))
}

/// A section's head block in the buffer as it reads now.
pub(super) fn head_of(text: &str, section: &Section) -> Option<usize> {
    match section {
        Section::Prose(i) => Some(*i),
        Section::Cell(id) => Runbook::parse(text).cell(id).map(|c| c.block),
    }
}

/// Write a structural edit of the buffer. An open editor saves first, so the block indices hold.
pub(super) fn restructure(
    key: &Key,
    buffer: &Entity<EditorState>,
    section: &Section,
    what: &str,
    f: impl Fn(&str, usize) -> Option<String>,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    if !commit_edit(key, buffer, window, cx) {
        return;
    }
    let text = buffer.read(cx).value().to_string();
    match head_of(&text, section).and_then(|h| f(&text, h)) {
        Some(new) if new != text => buffer.update(cx, |s, cx| s.replace_all(new, window, cx)),
        Some(_) => {}
        None => {
            with_tab(cx, key, |t| {
                t.notice = Some((format!("{what}: not possible here"), true))
            });
        }
    }
}

pub(super) fn move_section(
    key: &Key,
    buffer: &Entity<EditorState>,
    section: &Section,
    up: bool,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    let dir = if up {
        structure::Direction::Up
    } else {
        structure::Direction::Down
    };
    restructure(
        key,
        buffer,
        section,
        if up { "Move up" } else { "Move down" },
        |text, head| structure::move_section(text, head, dir),
        window,
        cx,
    );
}

pub(super) fn confirm_delete(
    this: &mut AppState,
    key: &Key,
    buffer: &Entity<EditorState>,
    delete: &Delete,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    match delete {
        Delete::Section(section) => restructure(
            key,
            buffer,
            section,
            "Delete",
            structure::delete_section,
            window,
            cx,
        ),
        // Runs are the host's evidence: an output block deleted in the text comes back.
        Delete::Run { cell, attempt } => this.runbook_delete_runs(key, cell, Some(*attempt), cx),
        Delete::Runs { cell } => this.runbook_delete_runs(key, cell, None, cx),
    }
}

/// A rename moves the cell's evidence too, so the host does it on the saved file.
pub(super) fn rename_cell(
    this: &mut AppState,
    key: &Key,
    from: &str,
    to: &str,
    cx: &mut Context<AppState>,
) {
    this.runbook_rename_cell(key, from, to, cx);
}
