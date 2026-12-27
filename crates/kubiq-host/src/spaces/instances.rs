//! What the user can select for the tools of a space: a database, a store or a tab of the browser.
//!
//! Only what the user lets agents use may be in a list. The address and the account go into `detail`,
//! which only the dialog shows.

use std::sync::Arc;

use kubiq_proto::bus::ClientId;
use kubiq_spaces::instances::{Instance, InstanceKind, Instances};
use kubiq_spaces::manifest::hidden;
use kubiq_spaces::services::Caller;

use super::Shared;
use super::bench::Bench;

/// The longest title and address in the dialog.
const TEXT_CHARS: usize = 200;

pub struct Lists {
    pub shared: Arc<Shared>,
    pub bench: Arc<Bench>,
    pub window: ClientId,
}

impl Instances for Lists {
    fn list(&self, _: &Caller, kind: InstanceKind) -> Result<Vec<Instance>, String> {
        Ok(match kind {
            InstanceKind::Database => Vec::new(),
            InstanceKind::Store => Vec::new(),
            InstanceKind::Tab => self.tabs()?,
        })
    }
}

impl Lists {
    /// The tabs of the project that the window shows, with their titles, which are text of the pages.
    fn tabs(&self) -> Result<Vec<Instance>, String> {
        let Some(project) = self.bench.seen().project else {
            return Ok(Vec::new());
        };
        let desk = self.shared.desk.get().and_then(|desk| desk.upgrade());
        let desk = desk.ok_or("the tools of Kubiq are not available.")?;
        let plain = |text: &str| -> String {
            let shown = text.chars().filter(|c| !hidden(*c));
            shown.take(TEXT_CHARS).collect()
        };
        let all = desk.browser_tabs(self.window, project)?.into_iter();
        Ok(all
            .map(|(id, title, url)| Instance {
                name: match plain(&title) {
                    empty if empty.trim().is_empty() => "No title".into(),
                    title => title,
                },
                id,
                driver: "tab".into(),
                detail: plain(&url),
            })
            .collect())
    }
}
