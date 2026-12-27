//! What the user can select for the tools of a space: a database, a store or a tab of the browser.
//!
//! Only what the user lets agents use may be in a list. The address and the account go into `detail`,
//! which only the dialog shows. The id holds the definition of a connection, so one that a script
//! changed in a file of the project is not the one that the user selected.

use std::sync::Arc;

use kubiq_proto::bus::ClientId;
use kubiq_spaces::instances::{Instance, InstanceKind, Instances};
use kubiq_spaces::manifest::hidden;
use kubiq_spaces::services::Caller;

use super::bench::Bench;
use super::{Shared, SpacesAsk};
use crate::mcp::space_user::one_line;

/// The longest title and address in the dialog.
const TEXT_CHARS: usize = 200;

pub struct Lists {
    pub shared: Arc<Shared>,
    pub bench: Arc<Bench>,
    pub window: ClientId,
}

impl Lists {
    /// The connections of each project on this machine, through `of`: the id, the name, the driver and
    /// the address.
    fn connections(
        &self,
        of: impl Fn(kubiq_proto::ids::ProjectId, &std::path::Path) -> Vec<[String; 4]>,
    ) -> Result<Vec<Instance>, String> {
        let mut out = Vec::new();
        for project in self.shared.ask(SpacesAsk::Projects)? {
            let id = project.record.id;
            // A folder on another machine is not reached by the tools.
            let Some(folder) = self.shared.place(id, None).and_then(|p| p.folder) else {
                continue;
            };
            for [one, name, driver, address] in of(id, &folder) {
                out.push(Instance {
                    id: one,
                    name,
                    driver,
                    project: id.to_string(),
                    detail: format!("{address} · {}", one_line(&project.record.name)),
                });
            }
        }
        Ok(out)
    }

    #[cfg(feature = "db")]
    fn databases(&self) -> Result<Vec<Instance>, String> {
        use crate::mcp::sql::space::{address, instance_id, opens};
        let Some(db) = self.shared.desk().and_then(|desk| desk.databases()) else {
            return Ok(Vec::new());
        };
        self.connections(|project, folder| {
            let all = db.definitions(project, folder);
            let row = |c: &crate::db::store::StoredConnection| {
                let driver = format!("{:?}", c.config.kind).to_lowercase();
                let place = opens(c).into_iter().chain([address(c)]);
                [
                    instance_id(project, c),
                    c.config.name.clone(),
                    driver,
                    place.collect::<Vec<_>>().join(" · "),
                ]
            };
            all.iter().map(row).collect()
        })
    }

    #[cfg(feature = "data")]
    fn stores(&self) -> Result<Vec<Instance>, String> {
        use crate::mcp::store::space::{address, instance_id};
        let Some(data) = self.shared.stores.get() else {
            return Ok(Vec::new());
        };
        self.connections(|project, _| {
            let all = data.connections(project);
            let row = |c: &kubiq_proto::store::StoreConnection| {
                [
                    instance_id(project, c),
                    c.name.clone(),
                    c.driver.clone(),
                    address(c),
                ]
            };
            all.iter().map(row).collect()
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
                project: String::new(),
                detail: plain(&url),
            })
            .collect())
    }
}

impl Instances for Lists {
    fn list(&self, _: &Caller, kind: InstanceKind) -> Result<Vec<Instance>, String> {
        match kind {
            #[cfg(feature = "db")]
            InstanceKind::Database => self.databases(),
            #[cfg(feature = "data")]
            InstanceKind::Store => self.stores(),
            InstanceKind::Tab => self.tabs(),
            #[allow(unreachable_patterns)]
            _ => Ok(Vec::new()),
        }
    }
}
