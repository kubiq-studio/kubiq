//! The `*.pgplan.md` viewer (`inbox-postgres-advanced.md` §11.7): a contributed viewer (`D204`)
//! that draws the document's first `pgplan` block in the plan analyzer.
//!
//! The file stays the editor's: the tab reads, watches and saves it, and `Source` is its buffer.
//! The viewer reads the buffer, builds a plan tab from it ([`crate::state::db::analyzer::doc_tab`]),
//! keeps it in the [`PlanDocs`] global by the project and the file tab's key, and draws it with
//! [`super::analyzer::body`]. The buffer is read again only when its text moved, so an edit in
//! `Split` re-runs the analysis and a plain draw does not. The analysis runs on the background
//! executor, never in the draw. A second `pgplan` block is what Compare shows the first one
//! against. Findings are never stored in the file.

use gpui::{AnyElement, Context, IntoElement as _, Window};

use crate::app::AppState;
use crate::ext::viewer::{self, Claim, ViewerCtx, ViewerSpec};
use crate::ext::{Registry, ids};
use crate::state::db::analyzer::{PlanDoc, doc_tab, plan_docs};
use crate::state::editor::{FileLanguage, ViewLayout};

const LAYOUTS: &[ViewLayout] = &[ViewLayout::Preview, ViewLayout::Split, ViewLayout::Source];

pub fn register(reg: &mut Registry<ViewerSpec>) {
    viewer::register(
        reg,
        ViewerSpec {
            id: ids::PGPLAN_VIEWER,
            label: "Plan analyzer",
            claims,
            layouts: LAYOUTS,
            default_layout: ViewLayout::Preview,
            language: Some(FileLanguage::Markdown),
            live_reload: true,
            render,
            menu: None,
            header_left: None,
            header_right: None,
        },
    );
}

/// `*.pgplan.md` opens here, over the Markdown view.
pub fn claims(path: &str, _head: Option<&str>) -> Claim {
    if kubiq_db::pg::plan::doc::is_plan_doc(path) {
        Claim::Specific
    } else {
        Claim::No
    }
}

fn render(ctx: &ViewerCtx<'_>, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(project) = ctx.app.project(cx) else {
        return gpui::div().into_any_element();
    };
    let file = ctx.file.key();
    let slot = (project, file.clone());
    // Taken out of the global while it draws: the body needs the context, and the handlers it
    // binds run later, when the tab is back.
    let previous = plan_docs(cx).tabs.remove(&slot);
    let doc = match previous {
        Some(doc) if crate::ui::runbook::holds(ctx.buffer, &doc.text, cx) => doc,
        previous => {
            // The text moved: the analysis runs on the background executor, and the tab keeps
            // the last plan on screen, marked as reading, until it answers.
            let text = ctx.buffer.read(cx).value().to_string();
            let (tab, job) = doc_tab(&file, &text, previous.map(|d| d.tab));
            if let Some((generation, job)) = job {
                let key = tab.key.clone();
                cx.defer_in(window, move |this, _, cx| {
                    this.db_plan_spawn(key, generation, job, cx)
                });
            }
            PlanDoc { text, tab }
        }
    };
    let key = doc.tab.key.clone();
    let body = super::analyzer::body(&doc.tab, &key, window, cx);
    plan_docs(cx).tabs.insert(slot, doc);
    body
}
