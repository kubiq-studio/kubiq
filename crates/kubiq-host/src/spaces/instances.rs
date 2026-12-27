//! What the user can select for the tools of a space: a database, a store or a tab of the browser.
//!
//! Only what the user lets agents use may be in a list. The address and the account go into `detail`,
//! which only the dialog shows.

use kubiq_spaces::instances::{Instance, InstanceKind, Instances};
use kubiq_spaces::services::Caller;

pub struct Lists;

impl Instances for Lists {
    fn list(&self, _: &Caller, kind: InstanceKind) -> Result<Vec<Instance>, String> {
        Ok(match kind {
            InstanceKind::Database => Vec::new(),
            InstanceKind::Store => Vec::new(),
            InstanceKind::Tab => Vec::new(),
        })
    }
}
