//! A host-written `output` block, drawn as a run box.

use super::*;

/// Whether the run in block `i` of `cell` opens by default: the cell's latest run does, an
/// earlier one does not.
pub(super) fn open_by_default(latest: &HashMap<String, usize>, cell: &str, i: usize) -> bool {
    latest.get(cell).is_none_or(|l| *l == i)
}

/// A host-written `output` block as a box like the chat's tool calls: one header line (a chevron,
/// the cell, the run's facts, the full output) and the excerpt under it while open. The latest
/// run of a cell is open by default; a click on the header opens or shuts it, as view state only.
/// The format's own `collapsed` flag marks an earlier run the host wrote as one summary line.
/// A run is drawn inside its cell; `standalone` is a run outside its cell's section, which takes
/// the cell's inset itself.
pub(super) fn output_block(
    key: &Key,
    i: usize,
    f: &kubiq_runbook::format::Fence,
    open_default: bool,
    can_edit: bool,
    standalone: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let attrs = f.attrs.clone().unwrap_or_default();
    let cell = attrs.get("cell").unwrap_or("?").to_string();
    let mut facts: Vec<String> = attrs
        .pairs
        .iter()
        .filter(|(k, _)| k != "cell" && k != "log" && k != "hash")
        .map(|(k, v)| format!("{k} {v}"))
        .collect();
    facts.extend(attrs.flags.iter().filter(|f| *f != "collapsed").cloned());
    let facts = facts.join(" · ");
    let tone = match (
        attrs.get("exit"),
        attrs.get("verdict"),
        attrs.get("outcome"),
    ) {
        (Some("0"), _, _) | (_, Some("pass"), _) => theme::success(),
        (Some(_), _, _) | (_, Some("fail"), _) => theme::danger(),
        (_, _, Some(_)) => theme::warning(),
        _ => theme::text_muted(),
    };
    let attempt: Option<u64> = attrs.get("attempt").and_then(|a| a.parse().ok());
    let run_key = format!(
        "{cell}:{}",
        attrs
            .get("attempt")
            .or(attrs.get("at"))
            .map_or_else(|| i.to_string(), str::to_string)
    );
    let open = runbooks(cx)
        .tabs
        .get(key)
        .and_then(|t| t.runs_open.get(&run_key).copied())
        .unwrap_or(open_default);
    let has_body = !f.body.trim().is_empty();
    // An earlier run's block is one summary line: opened, it shows the recorded excerpt, asked
    // of the host the first time.
    let summary = attrs.flags.iter().any(|f| f == "collapsed");
    let fetch = attempt.filter(|_| summary).map(|a| (cell.clone(), a));
    let fetched: Option<Option<String>> = fetch.as_ref().and_then(|f| {
        runbooks(cx)
            .tabs
            .get(key)
            .and_then(|t| t.excerpts.get(f).cloned())
    });

    let (entity, k, rk) = (cx.entity(), key.clone(), run_key.clone());
    let ask = fetch.clone().filter(|_| !open && fetched.is_none());
    let mut head = div()
        .id(eid2("rb-run-head", &key.1, i))
        // The chat's tool-box header: one 24px row, Label text, an XSmall chevron.
        .min_h_6()
        .flex()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .hover(|s| s.bg(theme::hover()))
        .child(
            Icon::new(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .with_size(Size::XSmall)
            .text_color(theme::text_faint()),
        )
        .child(
            div()
                .flex_none()
                .font_family(theme::MONO_FONT)
                .text_size(theme::font(Family::Chrome, Role::Label))
                .child(jump_label(
                    key,
                    eid2("rb-run-cell", &key.1, i),
                    &cell,
                    format!("#{cell}"),
                    tone,
                    cx,
                )),
        )
        .child(
            div().flex_1().min_w(px(0.)).child(
                kit::elided(
                    eid2("rb-run-facts", &key.1, i),
                    facts.clone(),
                    theme::text_muted(),
                    theme::font(Family::Chrome, Role::Label),
                )
                .font_family(theme::MONO_FONT),
            ),
        )
        .on_click(move |_, window, cx| {
            let (k, rk, ask) = (k.clone(), rk.clone(), ask.clone());
            handler(&entity, move |this, _w, cx| {
                with_tab(cx, &k, |t| t.runs_open.insert(rk.clone(), !open));
                if let Some((cell, attempt)) = &ask {
                    with_tab(cx, &k, |t| {
                        t.excerpts.insert((cell.clone(), *attempt), None)
                    });
                    this.runbook_read_excerpt(&k, cell, *attempt);
                }
                cx.notify();
            })(window, cx)
        });
    if let Some(attempt) = attempt {
        let (k, c) = (key.clone(), cell.clone());
        head = head.child(button(
            eid2("rb-full", &key.1, i),
            IconName::FileText,
            "Open the full output",
            true,
            cx,
            move |this, _w, _cx| {
                this.runbook_full_output(&k, &c, attempt);
            },
        ));
        if can_edit {
            let (k, c) = (key.clone(), cell.clone());
            head = head.child(button(
                eid2("rb-run-delete", &key.1, i),
                kit::KubiqIcon::ActionDelete,
                "Delete this run",
                true,
                cx,
                move |_this, _w, cx| {
                    with_tab(cx, &k, |t| {
                        t.delete = Some(Delete::Run {
                            cell: c.clone(),
                            attempt,
                        })
                    });
                },
            ));
        }
    }
    // Indented one spacing step inside the cell: a run belongs to the cell, apart from its code.
    // The right edge stays the cell's (a flex child stretches to what the margin leaves).
    let mut block = div()
        .ml_3()
        .pl_2()
        .pr_1()
        .py_1()
        .flex()
        .flex_col()
        .gap_1()
        .bg(theme::surface())
        .border_l_2()
        .border_color(theme::fade(tone, 0.5))
        .child(head);
    // The excerpt with each line's real number in a gutter; a skipped range is a dim separator.
    let numbered = |text: &str| {
        output::numbered_block(
            format!("rb-out-{}-{i}", key.1),
            format!("#{cell} — output"),
            facts.clone(),
            &kubiq_runbook::excerpt::lines(text),
            theme::text(),
        )
    };
    match fetched {
        _ if !open => {}
        Some(Some(text)) => block = block.child(numbered(&text)),
        Some(None) => {
            block = block.child(kit::loading(
                eid2("rb-out-wait", &key.1, i),
                Some("Loading the excerpt…"),
            ))
        }
        // A summary line not asked for yet (opened before this view): the line itself.
        None if has_body && summary => {
            block = block.child(output::text_block_with(
                format!("rb-out-{}-{i}", key.1),
                format!("#{cell} — output"),
                facts.clone(),
                f.body.clone(),
                theme::text(),
                true,
            ))
        }
        None if has_body => block = block.child(numbered(&f.body)),
        None => {}
    }
    if !standalone {
        return block.into_any_element();
    }
    // Outside its cell: the cell's own inset — its edge and its padding — so the box starts where
    // a run inside a cell does. The edge takes the page's colour: it is spacing, not a mark.
    div()
        .border_l(px(theme::accent_edge()))
        .border_color(theme::pane_bg())
        .pl_2()
        .child(block)
        .into_any_element()
}
