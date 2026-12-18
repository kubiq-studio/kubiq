//! A host-written `output` block, drawn as a run box.

use super::*;

/// Whether the run in block `i` of `cell` opens by default: the cell's latest run does, an
/// earlier one does not.
pub(super) fn open_by_default(latest: &HashMap<String, usize>, cell: &str, i: usize) -> bool {
    latest.get(cell).is_none_or(|l| *l == i)
}

/// What a run box shows under its header.
pub(super) enum Shown {
    /// The box is shut, or the block has no body.
    Nothing,
    /// The excerpt was asked of the host and has not arrived.
    Loading,
    /// The block's summary line, as written.
    Plain(String),
    /// An excerpt, drawn with its line numbers (`excerpt::lines`).
    Numbered(String),
}

impl Shown {
    /// The text the find searches: what is drawn, the numbered lines without their notes.
    pub(super) fn searchable(&self) -> Option<String> {
        match self {
            Shown::Plain(text) => Some(
                text.lines()
                    .take(output::inline_lines())
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            // Only the lines the box draws: numbered ones, up to the inline cap.
            Shown::Numbered(text) => Some(
                kubiq_runbook::excerpt::lines(text)
                    .into_iter()
                    .filter(|(n, _)| n.is_some())
                    .take(output::inline_lines())
                    .map(|(_, l)| l)
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            Shown::Nothing | Shown::Loading => None,
        }
    }
}

/// The key a run box's open state is kept by: `<cell>:<attempt>`.
fn run_key(attrs: &kubiq_runbook::format::Attrs, cell: &str, i: usize) -> String {
    format!(
        "{cell}:{}",
        attrs
            .get("attempt")
            .or(attrs.get("at"))
            .map_or_else(|| i.to_string(), str::to_string)
    )
}

/// Whether the run box of block `i` is open, and what it shows. An earlier run's block is one
/// summary line (`collapsed`): opened, it shows the recorded excerpt, asked of the host the first
/// time (`Tab::excerpts`).
pub(super) fn run_shown(
    tab: Option<&Tab>,
    i: usize,
    f: &kubiq_runbook::format::Fence,
    open_default: bool,
) -> (bool, Shown) {
    let attrs = f.attrs.clone().unwrap_or_default();
    let cell = attrs.get("cell").unwrap_or("?");
    let open = tab
        .and_then(|t| t.runs_open.get(&run_key(&attrs, cell, i)).copied())
        .unwrap_or(open_default);
    if !open {
        return (false, Shown::Nothing);
    }
    let summary = attrs.flags.iter().any(|f| f == "collapsed");
    let attempt: Option<u64> = attrs.get("attempt").and_then(|a| a.parse().ok());
    let asked = attempt.filter(|_| summary).map(|a| (cell.to_string(), a));
    let fetched = asked
        .as_ref()
        .and_then(|k| tab.and_then(|t| t.excerpts.get(k).cloned()));
    let waiting = asked
        .as_ref()
        .is_some_and(|k| tab.is_some_and(|t| in_flight(t, k)));
    let has_body = !f.body.trim().is_empty();
    let shown = match fetched {
        Some(Some(text)) => Shown::Numbered(text),
        Some(None) if waiting => Shown::Loading,
        // Not asked yet, failed (the answer removed the request) or never answered: the summary
        // line itself.
        _ if has_body && summary => Shown::Plain(f.body.clone()),
        // A verdict or a decision (no attempt) is a note, not a log: no line numbers.
        _ if has_body && attempt.is_none() => Shown::Plain(f.body.clone()),
        _ if has_body => Shown::Numbered(f.body.clone()),
        _ => Shown::Nothing,
    };
    (true, shown)
}

/// How long an excerpt request may wait for its answer before the box gives up on it.
const EXCERPT_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Whether the excerpt of `run` was asked for and its answer may still come.
fn in_flight(tab: &Tab, run: &(String, u64)) -> bool {
    matches!(tab.excerpts.get(run), Some(None))
        && tab
            .excerpts_asked
            .get(run)
            .is_some_and(|at| at.elapsed() < EXCERPT_WAIT)
}

/// Whether opening the run box must ask the host for the excerpt of `run`: nothing has it and no
/// request is in flight (never asked, failed, or asked too long ago).
fn needs_excerpt(tab: Option<&Tab>, run: &(String, u64)) -> bool {
    tab.is_none_or(|t| !matches!(t.excerpts.get(run), Some(Some(_))) && !in_flight(t, run))
}

/// Opens or shuts the run box of block `i`, as a click on its header does: an earlier run's
/// excerpt is asked of the host when the box opens and nothing has it.
pub(super) fn set_run_open(
    this: &mut AppState,
    key: &Key,
    i: usize,
    attrs: &kubiq_runbook::format::Attrs,
    open: bool,
    cx: &mut Context<AppState>,
) {
    let cell = attrs.get("cell").unwrap_or("?").to_string();
    let rk = run_key(attrs, &cell, i);
    let attempt: Option<u64> = attrs.get("attempt").and_then(|a| a.parse().ok());
    let summary = attrs.flags.iter().any(|f| f == "collapsed");
    with_tab(cx, key, |t| t.runs_open.insert(rk, open));
    if let Some(attempt) = attempt.filter(|_| open && summary)
        && needs_excerpt(runbooks(cx).tabs.get(key), &(cell.clone(), attempt))
    {
        with_tab(cx, key, |t| {
            t.excerpts_asked
                .insert((cell.clone(), attempt), std::time::Instant::now())
        });
        this.runbook_open_excerpt(key, &cell, attempt, cx);
    }
    cx.notify();
}

/// A host-written `output` block as a box like the chat's tool calls: one header line (a chevron,
/// the cell, the run's facts, the full output) and the excerpt under it while open. The latest
/// run of a cell is open by default; a click on the header opens or shuts it, as view state only.
/// The format's own `collapsed` flag marks an earlier run the host wrote as one summary line.
/// A run is drawn inside its cell; `standalone` is a run outside its cell's section, which takes
/// the cell's inset itself. `picked` is the result the keys stand on.
#[allow(clippy::too_many_arguments)] // The arguments are independent inputs of one draw.
pub(super) fn output_block(
    key: &Key,
    i: usize,
    f: &kubiq_runbook::format::Fence,
    open_default: bool,
    can_edit: bool,
    standalone: bool,
    picked: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let attrs = f.attrs.clone().unwrap_or_default();
    let cell = attrs.get("cell").unwrap_or("?").to_string();
    // The run's place among the document's runs, as `#n`: the host's word, else the block's.
    let ordinal = attrs
        .get("attempt")
        .and_then(|a| a.parse::<u64>().ok())
        .and_then(|a| {
            runbooks(cx)
                .tabs
                .get(key)
                .and_then(|t| t.snapshot.as_ref())
                .and_then(|s| s.attempts.iter().find(|x| x.attempt == a))
                .map(|x| x.ordinal)
        })
        .filter(|n| *n > 0)
        .or_else(|| attrs.get("ordinal").and_then(|o| o.parse().ok()));
    let mut facts: Vec<String> = ordinal.map(|n| format!("#{n}")).into_iter().collect();
    facts.extend(
        attrs
            .pairs
            .iter()
            .filter(|(k, _)| !matches!(k.as_str(), "cell" | "log" | "hash" | "attempt" | "ordinal"))
            .map(|(k, v)| format!("{k} {v}")),
    );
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
    let run_key = run_key(&attrs, &cell, i);
    let (open, shown) = run_shown(runbooks(cx).tabs.get(key), i, f, open_default);
    let summary = attrs.flags.iter().any(|f| f == "collapsed");
    let fetch = attempt.filter(|_| summary).map(|a| (cell.clone(), a));
    let needed = fetch
        .as_ref()
        .is_some_and(|f| needs_excerpt(runbooks(cx).tabs.get(key), f));
    let marks = find_marks(key, Spot::Run(i), cx);

    let (entity, k, rk) = (cx.entity(), key.clone(), run_key.clone());
    let ask = fetch.clone().filter(|_| !open && needed);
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
                        t.excerpts_asked
                            .insert((cell.clone(), *attempt), std::time::Instant::now())
                    });
                    // Marks the box pending and asks, or notes that an old drone cannot answer.
                    this.runbook_open_excerpt(&k, cell, *attempt, cx);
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
        .bg(if picked {
            theme::selected()
        } else {
            theme::surface()
        })
        .border_l_2()
        .border_color(theme::fade(tone, 0.5))
        .child(head);
    // The excerpt with each line's real number in a gutter; a skipped range is a dim separator.
    let id = format!("rb-out-{}-{i}", key.1);
    let title = format!("#{cell} — output");
    match shown {
        Shown::Nothing => {}
        Shown::Loading => {
            block = block.child(kit::loading(
                eid2("rb-out-wait", &key.1, i),
                Some("Loading the excerpt…"),
            ))
        }
        Shown::Plain(text) => {
            block = block.child(output::text_block_marked(
                id,
                title,
                facts.clone(),
                text,
                theme::text(),
                true,
                marks.as_ref(),
            ))
        }
        Shown::Numbered(text) => {
            block = block.child(output::numbered_block(
                id,
                title,
                facts.clone(),
                &kubiq_runbook::excerpt::lines(&text),
                theme::text(),
                marks.as_ref(),
            ))
        }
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
