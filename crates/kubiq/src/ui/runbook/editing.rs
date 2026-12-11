//! The in-place editor: open, commit, cancel, and its view.

use super::*;

pub(super) fn editing(key: &Key, cx: &mut Context<AppState>) -> bool {
    runbooks(cx).tabs.get(key).is_some_and(|t| t.edit.is_some())
}

/// The editor's line height: the editor's mono size at the Markdown code line height.
fn editor_line() -> f32 {
    f32::from(theme::font(Family::Content, Role::Body)) * theme::MD_CODE_LINE_HEIGHT
}

/// What the editor highlights: a cell's fence language (a bare fence is the default shell, `sh`),
/// markdown for prose and an example fence.
fn editor_language(key: &Key, target: &Target, cx: &mut Context<AppState>) -> FileLanguage {
    let fence = match target {
        Target::Code { block, .. } => runbooks(cx)
            .tabs
            .get(key)
            .and_then(|t| t.parsed.as_ref())
            .and_then(|p| p.book.cells.iter().find(|c| c.block == *block))
            .map(|c| c.lang.clone()),
        Target::NewCode { lang, .. } => Some(lang.clone()),
        Target::Block(_) | Target::NewProse { .. } => None,
    };
    match fence {
        None => FileLanguage::Markdown,
        Some(lang) if lang.is_empty() => FileLanguage::Bash,
        Some(lang) => FileLanguage::of(&format!("cell.{lang}")),
    }
}

/// Open an editor on `target`, seeded with `seed`. An editor already open commits first; one that
/// refuses keeps its place and no new one opens.
pub(super) fn open_edit(
    key: &Key,
    buffer: &Entity<EditorState>,
    target: Target,
    seed: String,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    if editing(key, cx) && !commit_edit(key, buffer, window, cx) {
        return;
    }
    let rows = seed.lines().count().clamp(3, 24);
    let height = rows as f32 * editor_line() + 10.;
    let language = ui::editor::highlighter_language(editor_language(key, &target, cx));
    let input = cx.new(|cx| {
        EditorState::new(window, cx)
            .language(language)
            .line_number(false)
            .soft_wrap(true)
            .default_value(seed)
    });
    input.update(cx, |s, cx| s.focus(window, cx));
    let (k, b) = (key.clone(), buffer.clone());
    let blur = cx.subscribe_in(
        &input,
        window,
        move |_this: &mut AppState, _s, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Blur) {
                commit_edit(&k, &b, window, cx);
            }
        },
    );
    with_tab(cx, key, |t| {
        t.edit = Some(Edit {
            target,
            input,
            height,
            refused: None,
            _blur: blur,
        })
    });
    cx.notify();
}

/// Write the open editor's text into the buffer. `true` when no editor is left open. A refused
/// write keeps the editor and what was typed.
pub(super) fn commit_edit(
    key: &Key,
    buffer: &Entity<EditorState>,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> bool {
    let Some(mut open) = with_tab(cx, key, |t| t.edit.take()).flatten() else {
        return true;
    };
    let typed = open.input.read(cx).value().to_string();
    let text = buffer.read(cx).value().to_string();
    match edit::apply(&text, &open.target, &typed) {
        Ok(Some(new)) => buffer.update(cx, |s, cx| s.replace_all(new, window, cx)),
        Ok(None) => {}
        Err(why) => {
            open.refused = Some(why.to_string());
            with_tab(cx, key, |t| t.edit = Some(open));
            cx.notify();
            return false;
        }
    }
    if let Some(focus) = runbooks(cx).tabs.get(key).and_then(|t| t.focus.clone()) {
        window.focus(&focus, cx);
    }
    cx.notify();
    true
}

/// Close the open editor and write nothing.
pub(super) fn cancel_edit(key: &Key, window: &mut Window, cx: &mut Context<AppState>) {
    with_tab(cx, key, |t| t.edit = None);
    if let Some(focus) = runbooks(cx).tabs.get(key).and_then(|t| t.focus.clone()) {
        window.focus(&focus, cx);
    }
    cx.notify();
}

/// The open editor: the text field, Save, Cancel, the keys, and why the last save wrote nothing.
/// `label` names what is edited when the row does not say it.
pub(super) fn editor_view(
    key: &Key,
    buffer: &Entity<EditorState>,
    label: Option<&str>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(open) = runbooks(cx).tabs.get(key).and_then(|t| t.edit.as_ref()) else {
        return div().into_any_element();
    };
    let (input, height, refused) = (open.input.clone(), open.height, open.refused.clone());
    let what = label
        .map(str::to_string)
        .unwrap_or_else(|| match &open.target {
            Target::NewProse { .. } => "New markdown".into(),
            Target::NewCode { .. } => "New cell".into(),
            _ => "Section".into(),
        });
    let entity = cx.entity();
    let (k1, b1) = (key.clone(), buffer.clone());
    let (k2, b2) = (key.clone(), buffer.clone());
    let (k3, k4) = (key.clone(), key.clone());
    let (e1, e2) = (entity.clone(), entity.clone());
    let save = move |_this: &mut AppState, window: &mut Window, cx: &mut Context<AppState>| {
        commit_edit(&k1, &b1, window, cx);
    };
    kit::slab(theme::accent())
        .w_full()
        .pl_2()
        .py_1()
        .gap_1()
        // The cell keys bind over the field (`CellsView > Input`): ⌘⏎ saves here instead of
        // running, Shift-Enter types a newline, and Escape cancels.
        .on_action(cx.listener(move |_this, _: &keys::RunInPlace, window, cx| {
            commit_edit(&k2, &b2, window, cx);
        }))
        .on_action(cx.listener({
            let input = input.clone();
            move |_this, _: &keys::RunAdvance, window, cx| {
                input.update(cx, |s, cx| s.insert("\n", window, cx));
            }
        }))
        .on_action(
            cx.listener(move |_this, _: &keys::CommandMode, window, cx| {
                cancel_edit(&k3, window, cx);
            }),
        )
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(theme::text_muted())
                .child(what),
        )
        .child(
            div()
                .w_full()
                .h(px(height))
                .border_1()
                .border_color(theme::border_focus())
                .bg(theme::surface())
                .font_family(theme::MONO_FONT)
                .text_size(theme::font(Family::Content, Role::Body))
                .line_height(px(editor_line()))
                // Left to itself the editor is a few lines tall: it fills the box and scrolls.
                .child(Editor::new(&input).h(gpui::relative(1.))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_size(theme::font(Family::Chrome, Role::Label))
                .child(kit::primary_button(
                    eid("rb-edit-save", &key.1),
                    None,
                    "Save",
                    move |_, window, cx| handler(&e1, save.clone())(window, cx),
                ))
                .child(
                    kit::ghost_button(
                        eid("rb-edit-cancel", &key.1),
                        None,
                        "Cancel",
                        move |_, window, cx| {
                            let k = k4.clone();
                            handler(&e2, move |_this, window, cx| cancel_edit(&k, window, cx))(
                                window, cx,
                            )
                        },
                    )
                    // A mouse-down that reaches the tab's focus handle blurs the field, and blur
                    // saves: that would make Cancel a Save.
                    .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                        window.prevent_default()
                    }),
                )
                .child(
                    div()
                        .text_color(theme::text_faint())
                        .child("⌘⏎ save · esc cancel · the tab saves with ⌘S"),
                )
                .when_some(refused, |d, why| {
                    d.child(div().text_color(theme::warning()).child(why))
                }),
        )
        .into_any_element()
}

/// Open an editor on block `i` of the buffer as it reads now.
pub(super) fn open_block_edit(
    key: &Key,
    buffer: &Entity<EditorState>,
    i: usize,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    let text = buffer.read(cx).value().to_string();
    if let Some(anchor) = Anchor::new(&text, i) {
        let seed = edit::editable(&anchor.original).to_string();
        open_edit(key, buffer, Target::Block(anchor), seed, window, cx);
    }
}

/// Open an editor for a new block after the section block `head` heads (`None`: the end). A new
/// cell is a bare fence: the target's default shell, on any OS.
pub(super) fn open_new(
    key: &Key,
    buffer: &Entity<EditorState>,
    head: Option<usize>,
    code: bool,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    let text = buffer.read(cx).value().to_string();
    let after = head.and_then(|h| Anchor::new(&text, h));
    let target = if code {
        Target::NewCode {
            after,
            lang: String::new(),
        }
    } else {
        Target::NewProse { after }
    };
    open_edit(key, buffer, target, String::new(), window, cx);
}
