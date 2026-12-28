//! The databases, the stores and the tabs of the user that the tools of Kubiq work with.
//!
//! A tool that takes one of these gets only what the user selected for the space. The application says
//! what there is, and this module checks who may ask.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::grants::tools_key;
use crate::picks::Kind;
use crate::powers::{CallError, Env};
use crate::services::{self, Caller};
use crate::workbench::Fake;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum InstanceKind {
    Database,
    Store,
    Tab,
}

impl InstanceKind {
    /// The servers whose tools take one. The first one can do the most.
    fn servers(self) -> &'static [&'static str] {
        match self {
            InstanceKind::Database => &["kubiq-sql-write", "kubiq-sql-read"],
            InstanceKind::Store => &["kubiq-store-write", "kubiq-store-read"],
            InstanceKind::Tab => &["kubiq-browser"],
        }
    }

    fn picked(self) -> Kind {
        match self {
            InstanceKind::Database => Kind::Database,
            InstanceKind::Store => Kind::Store,
            InstanceKind::Tab => Kind::Tab,
        }
    }

    /// What the dialog says about a yes.
    fn gives(self, server: &str) -> &'static str {
        match (self, server) {
            (InstanceKind::Database, "kubiq-sql-write") => {
                "Read the selected database. A connection without a database opens all databases of the server that the account can read. Each change needs your confirmation."
            }
            (InstanceKind::Database, _) => {
                "Read the selected database. A connection without a database opens all databases of the server that the account can read."
            }
            (InstanceKind::Store, "kubiq-store-write") => {
                "Read the selected store. Each change needs your confirmation."
            }
            (InstanceKind::Store, _) => "Read the selected store.",
            (InstanceKind::Tab, _) => {
                "Read and act in the selected tab with your sign-ins, until the space closes."
            }
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Instance {
    pub id: String,
    pub name: String,
    /// `postgres`, `s3` and so on.
    pub driver: String,
    /// The id of its project. Empty when it is of none.
    pub project: String,
    /// The address, the account or the page. Only the dialog shows it. The space never gets it.
    pub detail: String,
}

impl Instance {
    /// What the script gets. After a `#`, the id names the definition that the user selected, and that
    /// is for Kubiq alone. The title of a tab is text of a page, and nobody allowed its site yet.
    pub fn record(&self, kind: InstanceKind) -> Value {
        let id = self.id.split('#').next().unwrap_or_default();
        let name = match kind {
            InstanceKind::Tab => id,
            _ => &self.name,
        };
        json!({"id": id, "name": name, "driver": self.driver})
    }
}

/// The instances that the application has.
pub trait Instances: Send + Sync {
    /// Only the ones that the user lets agents use.
    fn list(&self, caller: &Caller, kind: InstanceKind) -> Result<Vec<Instance>, String>;
}

/// `kind` of the arguments of `tools.pick`.
pub(crate) fn kind(args: &Value) -> Result<InstanceKind, CallError> {
    let kind = args.get("kind").unwrap_or(&Value::Null);
    InstanceKind::deserialize(kind)
        .map_err(|_| CallError::fail("tools: `kind` must be `database`, `store` or `tab`."))
}

/// The consent row that a selection of this kind is bound to, and what a yes gives. It is the
/// strongest row that the user allowed, so one that was selected to read does not open a write.
pub(crate) fn row(env: &Env, kind: InstanceKind) -> Result<(String, &'static str), CallError> {
    let mut asked = false;
    for server in kind.servers() {
        for reads in [false, true] {
            let key = tools_key(server, reads);
            asked |= env.grants.asked(&key);
            if env.grants.allowed(&key) {
                return Ok((key, kind.gives(server)));
            }
        }
    }
    Err(match asked {
        true => CallError::denied("tools", "tools: denied by the user: these tools."),
        false => CallError::not_granted(
            "tools",
            format!(
                "tools: not allowed in the manifest: these tools. Add a `[[permissions.tools]]` row for `{}` to space.toml.",
                kind.servers().last().unwrap_or(&"")
            ),
        ),
    })
}

/// Every one of the projects that the space sees. Only the dialog sees it whole.
pub(crate) fn known(env: &Env, kind: InstanceKind) -> Result<Vec<Instance>, CallError> {
    let service = services::of(&env.services.instances, "tools")?;
    let list = service.list(&Caller::of(env), kind);
    let mut list = list.map_err(|why| CallError::fail(format!("tools: {why}")))?;
    let mut seen = std::collections::HashMap::new();
    list.retain(|one| {
        let sees = || one.project.is_empty() || crate::workbench::sees(env, &one.project);
        *seen.entry(one.project.clone()).or_insert_with(sees)
    });
    Ok(list)
}

/// The ones that the user selected and that are still there, the last one selected at the end.
fn selected(env: &Env, kind: InstanceKind) -> Result<Vec<Instance>, CallError> {
    let (row, _) = row(env, kind)?;
    let ids = env.live.picks.ids(&env.grants, kind.picked(), &row);
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut known = known(env, kind)?;
    let place = |one: &Instance| ids.iter().position(|id| *id == one.id);
    known.retain(|one| place(one).is_some());
    known.sort_by_key(place);
    Ok(known)
}

/// [`selected`], after a dialog when there is none.
pub(crate) fn need(env: &Env, kind: InstanceKind) -> Result<Vec<Instance>, CallError> {
    let args = json!({ "kind": kind });
    crate::picks::need(env, "tools.pick", &args, || {
        Ok(selected(env, kind)?.last().map(|one| one.record(kind)))
    })?;
    selected(env, kind)
}

/// `instances` of the scene of a test.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Scene {
    pub database: Vec<Instance>,
    pub store: Vec<Instance>,
    pub tab: Vec<Instance>,
}

impl Instances for Fake {
    fn list(&self, _: &Caller, kind: InstanceKind) -> Result<Vec<Instance>, String> {
        Ok(self.scene(|s| match kind {
            InstanceKind::Database => s.instances.database.clone(),
            InstanceKind::Store => s.instances.store.clone(),
            InstanceKind::Tab => s.instances.tab.clone(),
        }))
    }
}
