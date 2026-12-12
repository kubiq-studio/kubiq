//! The "Cells" settings section (App > System): the preferences of the cell documents, notebooks
//! and runbooks, in one place (`state::cells::CellsSettings`, kept in the interface's settings
//! blob). Each kind contributes its rows to [`render`]; the runbook's are [`runbook_rows`].

use gpui::{AnyElement, Context, IntoElement, Window};
use gpui_component::{Icon, IconName};
use kubiq_proto::notebook::RunPolicy;

use crate::app::AppState;
use crate::ext::settings::{SectionCtx, SectionGate, SettingsContainer, SettingsSectionSpec};
use crate::ext::{Registry, ids};
use crate::state::cells::OUTPUT_LINES;
use crate::ui::indexed;
use crate::ui::kit::{check_box, choice_group, section_bar, section_page, setting_row};

pub fn register(reg: &mut Registry<SettingsSectionSpec>) {
    crate::ext::settings::register(
        reg,
        SettingsSectionSpec {
            id: ids::CELLS_SETTINGS,
            container: SettingsContainer::App,
            group: ids::SETTINGS_APP_SYSTEM,
            label: "Cells",
            icon: || Icon::new(IconName::GalleryVerticalEnd),
            gate: SectionGate::Always,
            tier: crate::ext::settings::Tier::Stable,
            keywords: &[
                "notebook",
                "jupyter",
                "kernel",
                "runbook",
                "cells",
                "outputs",
                "agent policy",
            ],
            on_show: None,
            render,
        },
    );
}

fn render(ctx: &SectionCtx<'_>, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let settings = ctx.app.cells_settings().clone();
    let view = cx.entity();
    let policy_values = [RunPolicy::Ask, RunPolicy::Allow, RunPolicy::Deny];
    let policy = choice_group(
        "cells-policy",
        &[("Ask", None), ("Allow", None), ("Deny", None)],
        policy_values
            .iter()
            .position(|value| *value == settings.notebook_policy)
            .unwrap_or(0),
        true,
        indexed(&view, move |app, ix, _, cx| {
            let value = policy_values[ix];
            app.update_cells_settings(|s| s.notebook_policy = value, cx);
        }),
    );
    let labels: Vec<String> = OUTPUT_LINES.iter().map(|n| n.to_string()).collect();
    let line_options: Vec<(&str, Option<&str>)> =
        labels.iter().map(|label| (label.as_str(), None)).collect();
    let lines = choice_group(
        "cells-lines",
        &line_options,
        OUTPUT_LINES
            .iter()
            .position(|n| *n == settings.output_lines)
            .unwrap_or(0),
        true,
        indexed(&view, |app, ix, _, cx| {
            let n = OUTPUT_LINES[ix];
            app.update_cells_settings(|s| s.output_lines = n, cx);
        }),
    );
    let mut rows = vec![
        setting_row(
            "Notebook agent policy",
            "What a notebook allows an agent's runs until it has its own policy. A harness's \
             permission mode never implies Allow.",
            policy.into_any_element(),
        ),
        setting_row(
            "Save notebooks without outputs",
            "Writes cells without outputs and execution counts. Files are smaller and diffs are \
             clean. The open notebook keeps its outputs.",
            check_box(
                "cells-strip",
                settings.strip_outputs,
                cx.listener(|app, _, _window, cx| {
                    app.update_cells_settings(|s| s.strip_outputs = !s.strip_outputs, cx);
                }),
            )
            .into_any_element(),
        ),
        setting_row(
            "Output lines in a cell",
            "Lines of a text output drawn in place. The zoom shows all of it.",
            lines.into_any_element(),
        ),
    ];
    rows.extend(runbook_rows(ctx, window, cx));
    section_page(
        "cells",
        section_bar("cells", "Cells", None, None, None, None),
        rows,
    )
}

/// The runbook's rows (`CellsSettings::runbook`). They reach the host with each run
/// (`RunOptions`); a document's own `timeout=` wins over the default timeout.
pub fn runbook_rows(
    ctx: &SectionCtx<'_>,
    _window: &Window,
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    let runbook = ctx.app.cells_settings().runbook.clone();
    let view = cx.entity();
    const CAPS: [(&str, Option<u32>); 4] = [
        ("Default (16 MiB)", None),
        ("4 MiB", Some(4)),
        ("64 MiB", Some(64)),
        ("256 MiB", Some(256)),
    ];
    const TIMEOUTS: [(&str, Option<u64>); 4] = [
        ("None", None),
        ("1 min", Some(60)),
        ("10 min", Some(600)),
        ("1 h", Some(3600)),
    ];
    let caps = choice_group(
        "cells-rb-cap",
        &CAPS.map(|(label, _)| (label, None)),
        CAPS.iter()
            .position(|(_, value)| *value == runbook.log_cap_mib)
            .unwrap_or(0),
        true,
        indexed(&view, |app, ix, _, cx| {
            let value = CAPS[ix].1;
            app.update_cells_settings(|s| s.runbook.log_cap_mib = value, cx);
        }),
    );
    let timeouts = choice_group(
        "cells-rb-timeout",
        &TIMEOUTS.map(|(label, _)| (label, None)),
        TIMEOUTS
            .iter()
            .position(|(_, value)| *value == runbook.timeout_secs)
            .unwrap_or(0),
        true,
        indexed(&view, |app, ix, _, cx| {
            let value = TIMEOUTS[ix].1;
            app.update_cells_settings(|s| s.runbook.timeout_secs = value, cx);
        }),
    );
    vec![
        setting_row(
            "Runbook log cap",
            "How much of one run's output is kept in its log. Past the cap the log says so and \
             the run goes on.",
            caps.into_any_element(),
        ),
        setting_row(
            "Runbook cell timeout",
            "How long a cell that names no timeout= may run before it stops.",
            timeouts.into_any_element(),
        ),
    ]
}
