//! What a verb asks of the coordinator.
//!
//! The catalogue, the git worker and the missions belong to the coordinator's thread. A verb runs
//! on a thread of its own, so it sends one of these, wakes the run loop and waits for the answer.
//! It is the way an agent's workspace tool asks ([`crate::mcp::WorkspaceAsk`]), and a listing and
//! a create go through that one.

use std::time::Duration;

use kubiq_proto::bus::ClientId;
use kubiq_proto::ids::{ProjectId, TaskId};
use kubiq_proto::mission::NewMission;
use kubiq_proto::providers::ItemRef;
use kubiq_proto::workspace::{BranchDelete, WorkspaceBinding, WorkspaceRefusal};

/// The longest a verb waits. Checking out a large tree takes a while.
pub const WAIT: Duration = Duration::from_secs(120);

pub enum Ask {
    /// Write the item, and the mission when there is one, on a workspace that exists.
    Bind {
        project: ProjectId,
        workspace: ProjectId,
        binding: Option<WorkspaceBinding>,
        item: ItemRef,
        answer: flume::Sender<Result<(), String>>,
    },
    Remove {
        project: ProjectId,
        workspace: ProjectId,
        branch: BranchDelete,
        answer: flume::Sender<Result<(), WorkspaceRefusal>>,
    },
    /// Make a mission. With `plan` off, no planner starts. `workspace` becomes its workspace
    /// before anything of it launches, so no launch makes a second one.
    Mission {
        client: ClientId,
        project: ProjectId,
        mission: Box<NewMission>,
        plan: bool,
        workspace: Option<ProjectId>,
        answer: flume::Sender<Result<TaskId, String>>,
    },
    /// Stop the agents of a mission and mark it done.
    Complete {
        client: ClientId,
        project: ProjectId,
        mission: TaskId,
        answer: flume::Sender<Result<(), String>>,
    },
}
