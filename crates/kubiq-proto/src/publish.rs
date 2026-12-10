//! HTTP publish: a project folder served over HTTP by a static file server on the host.
//!
//! The host owns every server. The interface asks for one, and it reads the list of live ones from
//! the messages the host broadcasts. A publish is runtime state: nothing here is written to disk,
//! and a host that restarts has no publishes.

use serde::{Deserialize, Serialize};

use crate::ids::{ProjectId, PublishId};

/// The first port of the range a suggested port comes from.
pub const PORT_BASE: u16 = 9000;

/// How many ports the suggested range holds: `PORT_BASE` to `PORT_BASE + PORT_SPAN - 1`.
pub const PORT_SPAN: u16 = 1000;

/// The bind address a new publish starts with.
pub const DEFAULT_BIND: &str = "127.0.0.1";

/// The SPA fallback file a new publish starts with, when SPA mode is on.
pub const DEFAULT_SPA_FALLBACK: &str = "index.html";

/// One live publish, as the host announces it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishInfo {
    pub id: PublishId,
    pub project_id: ProjectId,
    /// The published folder, project-relative, forward-slashed. Empty is the project's root.
    pub rel_path: String,
    /// The IP literal the server listens on.
    pub bind: String,
    pub port: u16,
    /// The address to open in a browser. An unspecified bind (`0.0.0.0`, `::`) is written as the
    /// loopback address.
    pub url: String,
    /// The file served for an unknown path with no extension, project-relative to the published
    /// folder. `None` when SPA mode is off.
    pub spa_fallback: Option<String>,
}
