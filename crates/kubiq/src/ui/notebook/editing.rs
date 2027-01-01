//! The one open cell editor: it opens where the cell's text was, sends what is typed after a
//! pause (`AppState::notebook_typed`), and closes when the keyboard leaves it.

use super::*;

/// The cell's text rows an editor is at least as tall as, for a markdown cell.
const MARKDOWN_ROWS: usize = 3;

/// The code block's own insets (`output::code_block`), which the open editor keeps, so a cell does
/// not move when its editor opens.
const PAD_Y: f32 = 0.375;
const PAD_X: f32 = 0.5;

/// The editor's line height: the editor's mono size at the Markdown code line height.
fn line() -> f32 {
    f32::from(theme::font(Family::Content, Role::Body)) * theme::MD_CODE_LINE_HEIGHT
}

/// What a cell is highlighted as: the kernel's language for code, markdown, plain for raw.
pub(super) fn language(key: &Key, kind: CellKind, cx: &mut Context<AppState>) -> FileLanguage {
    match kind {
        CellKind::Code => {
            let tab = notebooks(cx).tabs.get(key);
            language_of(tab.and_then(|t| t.language.as_deref()))
        }
        CellKind::Markdown => FileLanguage::Markdown,
        CellKind::Raw => FileLanguage::Plain,
    }
}

/// Open the editor on `cell`. The one that was open sends its text and closes first. `caret` is
/// where the click that opens it was.
pub(super) fn open(
    this: &mut AppState,
    key: &Key,
    cell: &str,
    caret: Option<gpui::Point<gpui::Pixels>>,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    if let Some(edit) = view(cx, key).edit.as_ref().filter(|e| e.cell == cell) {
        let input = edit.input.clone();
        input.update(cx, |s, cx| s.focus(window, cx));
        return;
    }
    close(this, key, window, cx);
    let Some(held) = notebooks(cx)
        .tabs
        .get(key)
        .and_then(|t| t.cell(cell))
        .cloned()
    else {
        return;
    };
    let language = ui::editor::highlighter_language(language(key, held.kind, cx));
    let source = held.source.clone();
    let input = cx.new(|cx| {
        EditorState::new(window, cx)
            .language(language)
            .line_number(false)
            .folding(false)
            .soft_wrap(true)
            .scroll_beyond_last_line(Some(0))
            .cursor_surrounding_lines(Some(0))
            .default_value(source.clone())
    });
    input.update(cx, |s, cx| s.focus(window, cx));
    let (k, of) = (key.clone(), cell.to_string());
    let events = cx.subscribe_in(
        &input,
        window,
        move |this: &mut AppState, input, event: &InputEvent, window, cx| {
            let open = view(cx, &k)
                .edit
                .as_ref()
                .is_some_and(|e| e.cell == of && e.input == *input);
            if !open {
                return;
            }
            match event {
                InputEvent::Change => {
                    this.notebook_typed(&k, cx);
                    cx.notify();
                }
                // The window going to the back takes the keyboard too: the field stays then.
                InputEvent::Blur if window.is_window_active() => close(this, &k, window, cx),
                _ => {}
            }
        },
    );
    let view = view(cx, key);
    view.select(cell);
    view.result = None;
    if view.shut.remove(cell) {
        view.serial += 1;
    }
    view.edit = Some(Edit {
        cell: cell.to_string(),
        kind: held.kind,
        input,
        sent: source,
        seen: held.foreign,
        typed: false,
        note: None,
        caret,
        timer: None,
        _events: events,
    });
    cx.notify();
}

/// Send the open editor's text and close it. The list takes the keyboard when the editor had it.
pub(super) fn close(
    this: &mut AppState,
    key: &Key,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    if view(cx, key).edit.is_none() {
        return;
    }
    let had = in_editor(key, window, cx);
    this.notebook_flush(key, cx);
    view(cx, key).edit = None;
    if had {
        focus_list(key, window, cx);
    }
    cx.notify();
}

/// The open cell editor has the keyboard.
pub(super) fn in_editor(key: &Key, window: &Window, cx: &mut Context<AppState>) -> bool {
    let input = view(cx, key).edit.as_ref().map(|e| e.input.clone());
    input.is_some_and(|i| gpui::Focusable::focus_handle(i.read(cx), cx).is_focused(window))
}

/// Another field of the tab has the keyboard: a question, the standard input, the server form.
pub(super) fn in_field(key: &Key, window: &Window, cx: &mut Context<AppState>) -> bool {
    let v = view(cx, key);
    let fields: Vec<Entity<InputState>> = v
        .ask
        .iter()
        .map(|(_, f)| f.clone())
        .chain(v.prompt_field.iter().map(|(_, f)| f.clone()))
        .chain(
            v.server
                .iter()
                .flat_map(|s| [s.address.clone(), s.token.clone()]),
        )
        .collect();
    fields
        .iter()
        .any(|f| gpui::Focusable::focus_handle(f.read(cx), cx).is_focused(window))
}

/// Before each draw: the selection stays on a cell that is there, a cell this window added opens
/// its editor when it comes, and the open editor meets what somebody else did to its cell.
pub(super) fn settle(key: &Key, window: &mut Window, cx: &mut Context<AppState>) {
    enum Next {
        Open(String),
        Put(Entity<EditorState>, String),
        Gone,
        Kind(String),
    }
    let typed = view(cx, key)
        .edit
        .as_ref()
        .map(|e| e.input.clone())
        .map(|i| i.read(cx).value().to_string());
    let next = with_both(cx, key, |tab, view| {
        let arrived = view
            .awaited
            .clone()
            .filter(|(id, edit)| *edit && tab.index_of(id).is_some());
        if let Some((id, _)) = arrived {
            view.awaited = None;
            view.settle(tab);
            return Some(Next::Open(id));
        }
        view.settle(tab);
        let (id, kind) = view.edit.as_ref().map(|e| (e.cell.clone(), e.kind))?;
        let Some(held) = tab.cell(&id).cloned() else {
            return Some(Next::Gone);
        };
        if held.kind != kind {
            return Some(Next::Kind(id));
        }
        let text = view.meet_foreign(&held, typed.as_deref().unwrap_or_default())?;
        Some(Next::Put(view.edit.as_ref()?.input.clone(), text))
    })
    .flatten();
    match next {
        None => {}
        Some(Next::Open(id)) => {
            let k = key.clone();
            // Opening sends the text of the one before, which needs the whole `AppState`: this
            // runs inside its draw.
            cx.defer_in(window, move |this, window, cx| {
                open(this, &k, &id, None, window, cx);
                body::reveal(&k, &id, cx);
            });
        }
        Some(Next::Put(input, text)) => {
            input.update(cx, |s, cx| s.set_value(text, window, cx));
            // Setting the text is not typing.
            if let Some(edit) = view(cx, key).edit.as_mut() {
                edit.typed = false;
                edit.timer = None;
            }
        }
        Some(Next::Gone) => {
            let had = in_editor(key, window, cx);
            view(cx, key).edit = None;
            if had {
                focus_list(key, window, cx);
            }
        }
        // The cell became another kind: its editor opens again with the kind's language.
        Some(Next::Kind(id)) => {
            let had = in_editor(key, window, cx);
            view(cx, key).edit = None;
            if had {
                let k = key.clone();
                cx.defer_in(window, move |this, window, cx| {
                    open(this, &k, &id, None, window, cx)
                });
            }
        }
    }
}

/// The open editor, in the place of the cell's text.
pub(super) fn editor_view(key: &Key, cx: &mut Context<AppState>) -> AnyElement {
    let Some((cell, kind, input, note, caret)) = view(cx, key).edit.as_ref().map(|e| {
        (
            e.cell.clone(),
            e.kind,
            e.input.clone(),
            e.note.clone(),
            e.caret,
        )
    }) else {
        return div().into_any_element();
    };
    let state = input.read(cx);
    // Wrapped rows once the editor was laid out, the text's own lines before.
    let rows = match state.line_height() {
        Some(_) => state.display_map().wrap_row_count(),
        None => state.value().matches('\n').count() + 1,
    };
    let least = if kind == CellKind::Markdown {
        MARKDOWN_ROWS
    } else {
        1
    };
    // The editor rounds its line height: its own once it is known, so the last line is whole.
    let height = state.line_height().map_or_else(line, f32::from);
    let drawn = rows.clamp(least, output::inline_lines().max(least));
    // The editor keeps an inset of its own left of the text: `Size::XSmall`'s.
    let inset = gpui_component::Size::XSmall.input_px();
    let after = {
        let (k, input) = (key.clone(), input.clone());
        let entity = cx.entity();
        gpui::canvas(
            |_, _, _| (),
            move |_, _, window, cx| {
                // Painted after the editor, so its first layout is known here.
                let state = input.read(cx);
                let wrapped =
                    state.line_height().is_some() && state.display_map().wrap_row_count() != rows;
                if !wrapped && caret.is_none() {
                    return;
                }
                let (k, input, entity) = (k.clone(), input.clone(), entity.clone());
                window.defer(cx, move |_, cx| {
                    if let Some(at) = caret {
                        let taken = entity.update(cx, |_, cx| {
                            view(cx, &k).edit.as_mut().and_then(|e| e.caret.take())
                        });
                        if taken.is_some() {
                            input.update(cx, |s, cx| {
                                let (ix, _) = s.index_for_mouse_position(at);
                                s.set_selected_range(ix..ix, cx);
                            });
                        }
                    }
                    entity.update(cx, |_, cx| cx.notify());
                });
            },
        )
        .absolute()
        .size_0()
    };
    let field = div()
        .relative()
        .w_full()
        .bg(theme::markdown().code_bg)
        .border_l_2()
        .border_color(theme::border_focus())
        .pl(gpui::rems(PAD_X))
        .pr(gpui::rems(1.))
        .py(gpui::rems(PAD_Y))
        .font_family(theme::MONO_FONT)
        .text_size(theme::font(Family::Content, Role::Body))
        .line_height(px(line()))
        // A press in the field types there: the cell's own click must not take it.
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div().ml(-(inset + px(2.))).child(
                gpui_component::Sizable::with_size(
                    Editor::new(&input),
                    gpui_component::Size::XSmall,
                )
                .gutter_style(gpui_component::input::GutterStyle::default().with_gap(px(0.)))
                .appearance(false)
                .bordered(false)
                .text_size(theme::font(Family::Content, Role::Body))
                .line_height(px(line()))
                .h(px((drawn as f32 * height).ceil())),
            ),
        )
        .child(after);
    let mut col = div().w_full().flex().flex_col().gap_1().child(field);
    if kind == CellKind::Markdown {
        let (entity, k) = (cx.entity(), key.clone());
        col = col.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_size(theme::font(Family::Chrome, Role::Label))
                .child(
                    kit::ghost_button(
                        eid2("nb-md-done", &key.1, &cell),
                        None,
                        "Done",
                        move |_, window, cx| {
                            let k = k.clone();
                            handler(&entity, move |this, window, cx| close(this, &k, window, cx))(
                                window, cx,
                            )
                        },
                    )
                    // The press would blur the field, and the button would go before its click.
                    .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                        window.prevent_default()
                    }),
                )
                .child(div().text_color(theme::text_faint()).child(
                    "esc or \u{21e7}\u{23ce} shows the text \u{b7} the tab saves with \u{2318}S",
                )),
        );
    }
    if let Some(theirs) = note {
        col = col.child(note_view(key, &cell, &input, theirs, cx));
    }
    col.into_any_element()
}

/// The cell changed elsewhere while the person typed in it: the field keeps the person's text, and
/// this row says so and gives the choice.
fn note_view(
    key: &Key,
    cell: &str,
    input: &Entity<EditorState>,
    theirs: String,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let keep = {
        let (entity, k) = (cx.entity(), key.clone());
        kit::ghost_button(
            eid2("nb-note-keep", &key.1, cell),
            None,
            "Keep my text",
            move |_, window, cx| {
                let k = k.clone();
                handler(&entity, move |this, _w, cx| {
                    if let Some(edit) = view(cx, &k).edit.as_mut() {
                        edit.note = None;
                    }
                    this.notebook_flush(&k, cx);
                    cx.notify();
                })(window, cx)
            },
        )
        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
            window.prevent_default()
        })
    };
    let take = {
        let (entity, k, input, text) = (cx.entity(), key.clone(), input.clone(), theirs.clone());
        kit::ghost_button(
            eid2("nb-note-take", &key.1, cell),
            None,
            "Use the new text",
            move |_, window, cx| {
                let (k, input, text) = (k.clone(), input.clone(), text.clone());
                handler(&entity, move |_this, window, cx| {
                    if let Some(edit) = view(cx, &k).edit.as_mut() {
                        edit.note = None;
                        edit.sent = text.clone();
                    }
                    input.update(cx, |s, cx| s.set_value(text.clone(), window, cx));
                    cx.notify();
                })(window, cx)
            },
        )
        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
            window.prevent_default()
        })
    };
    let (k, title) = (key.clone(), cell.to_string());
    let see = button(
        eid2("nb-note-see", &key.1, cell),
        IconName::Eye,
        "Show the new text",
        true,
        cx,
        move |_this, _w, cx| {
            let kind = view(cx, &k).edit.as_ref().map_or(CellKind::Raw, |e| e.kind);
            let name = cells::output::language_name(language(&k, kind, cx));
            let facts = "the new text".to_string();
            cells::zoom::open_text(
                cx,
                format!("Cell {title}"),
                facts,
                theirs.clone(),
                Some(name),
            );
        },
    );
    frame::band(
        "This cell changed elsewhere. The field keeps your text, and sends it when you run, save \
         or leave the cell."
            .into(),
        theme::warning(),
        theme::warning_soft(),
    )
    .child(
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(keep)
            .child(take)
            .child(see),
    )
    .into_any_element()
}
