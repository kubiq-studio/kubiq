//! What the application serves to the powers of API 0.5, and what one open space holds of them.
//!
//! Each trait is in the module of its power. A module makes every decision, and an implementation
//! only answers. A test gives the fakes ([`Services::fake`]) and never the real thing.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use crate::agent_runs::{AgentHost, Runs};
use crate::connections::Connections;
use crate::instances::Instances;
use crate::manifest::Space;
use crate::picks::Picks;
use crate::powers::{CallError, Env};
use crate::secrets::{Sent, Vault};
use crate::tools::{Gate, ToolHost};
use crate::workbench::Fake;

/// Without one of them each call of that power fails.
#[derive(Clone, Default)]
pub struct Services {
    pub connections: Option<Arc<dyn Connections>>,
    pub vault: Option<Arc<dyn Vault>>,
    pub agents: Option<Arc<dyn AgentHost>>,
    pub tools: Option<Arc<dyn ToolHost>>,
    pub instances: Option<Arc<dyn Instances>>,
}

impl fmt::Debug for Services {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Services")
    }
}

impl Services {
    /// Each service out of the scene of `fake`.
    pub fn fake(fake: &Arc<Fake>) -> Services {
        Services {
            connections: Some(fake.clone()),
            vault: Some(fake.clone()),
            agents: Some(fake.clone()),
            tools: Some(fake.clone()),
            instances: Some(fake.clone()),
        }
    }
}

/// The service, or the error of a host that has none.
pub(crate) fn of<'a, T: ?Sized>(
    service: &'a Option<Arc<T>>,
    power: &str,
) -> Result<&'a Arc<T>, CallError> {
    service.as_ref().ok_or_else(|| {
        CallError::fail(format!(
            "{power}: not available. No Kubiq behind this host."
        ))
    })
}

/// What one open space holds. It survives a reload of the same code, and goes when the space closes.
#[derive(Debug, Default)]
pub struct Live {
    pub picks: Picks,
    pub runs: Runs,
    pub gate: Gate,
    /// The values of secrets that went out.
    pub(crate) sent: Sent,
    /// How many sign-ins began. A newer one ends the one before.
    pub(crate) sign_ins: AtomicU64,
}

impl Live {
    /// `dir` is the folder of the answers of the user, beside `$data`.
    pub fn new(dir: PathBuf) -> Live {
        Live {
            picks: Picks::new(dir),
            ..Live::default()
        }
    }

    /// The space closes.
    pub fn close(&self, services: &Services) {
        self.runs.close(services);
    }
}

/// Who calls, for a service that keeps or shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    /// `space.id` of the manifest. Anybody can write one, so it opens nothing.
    pub space: String,
    /// What a person reads.
    pub name: String,
    /// The source of the code: [`crate::host::data_dir`] without its root. What is kept for a space
    /// is kept under it.
    pub identity: String,
}

impl Caller {
    pub fn of(env: &Env) -> Caller {
        Caller::at(&env.manifest.space, env.live.picks.dir())
    }

    /// The code with the data folder `dir`.
    pub(crate) fn at(space: &Space, dir: &Path) -> Caller {
        let last = dir.file_name().unwrap_or_default().to_string_lossy();
        Caller {
            space: space.id.clone(),
            name: space.name.clone(),
            identity: format!("{}/{last}", space.id),
        }
    }
}
