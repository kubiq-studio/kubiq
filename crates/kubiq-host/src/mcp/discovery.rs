//! The `kubiq-discovery` server: a project discovery's draft as tools for the agent the discovery
//! started (`crate::discovery`). Injected into that agent's run only. The agent proposes,
//! withdraws, notes and says it is done. It never saves: Save is the person's. Served on a thread
//! per call ([`super::ServiceReach`]).

use super::ServiceReach;
use super::catalogue::KUBIQ_DISCOVERY;
use crate::discovery::Discoveries;

pub fn reach(discoveries: Discoveries) -> ServiceReach {
    ServiceReach {
        slug: KUBIQ_DISCOVERY,
        call: std::sync::Arc::new(move |tool, args, facts| {
            discoveries.agent_call(&facts.key, tool, args)
        }),
    }
}
