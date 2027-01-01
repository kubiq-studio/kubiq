//! The protocol: everything the two halves of Kubiq share, and nothing either half owns alone.
//!
//! The contract is the one piece of Kubiq that is expensive to change, because both halves are
//! written against it and every future topology preserves it. It lives in a crate of its own so
//! that neither half can reach around it: the interface and the host both depend on this, and
//! neither depends on the other.
//!
//! Nothing here draws and nothing here touches disk. A GPUI type in a message, or a path in the
//! bus, is the violation this crate boundary exists to make impossible rather than merely
//! forbidden.
//!
//! - `messages`: the message set, serialisable by construction
//! - `assist`: whether a suggestion can be asked for, and what one names
//! - `blocks`: splitting a markdown document into the blocks an annotation anchors to — shared
//!   logic rather than a message, because the host's index and the window's optimistic cache have
//!   to split a document identically and neither half may depend on the other
//! - `browser`: the internal browser — a project's browsing history, and the commands an agent
//!   drives a browser tab with
//! - `catalog`: the skills and MCP servers a user keeps in a catalog, and the sources to find more
//! - `connectors`: an authenticated identity at an external service, and the providers there are
//! - `db`: a project's databases — the model re-exported from `kubiq-db`, and the records the
//!   database family adds to it
//! - `drone`: resolving and hash-pinning a cross-built `kubiq-drone` binary for deployment —
//!   shared because `crates/kubiq` dials, probes and now deploys a drone directly, never through
//!   `crates/kubiq-host`
//! - `ids`: the contract's identifiers, one newtype per kind
//! - `projects`: the project record, its snapshot, and what the project family carries
//! - `publish`: a project folder served over HTTP by the host — the live publish record and its
//!   defaults
//! - `share`: a project file or folder shared through a Send server — the live share record, the
//!   allowed options and the size limit
//! - `settings`: which half owns a settings blob, and the host's own record
//! - `ssh`: the system `ssh`/`scp` argv an SSH profile stands for — shared because the interface
//!   dials a drone with it and the host tunnels a database through it; it builds, never spawns
//! - `feedback`: a report the user sends outward, and whether this build has anywhere to send it
//! - `update`: Kubiq updating itself — the channel, the settings, the status the host reports
//! - `files`: one level of a project's tree, one file's bytes, and what a single path can fail at
//! - `git`: a project's repository as the host has observed it — overview, working-tree map, errors
//! - `nav`: code navigation — a definition, a symbol and an occurrence as the nav family carries
//!   them
//! - `mcp`: the MCP servers Kubiq itself offers a harness, and the tools each one answers
//! - `merge`: the three-way text merge a document written by a person and an agent at once is
//!   kept whole by — shared because the host merges an agent's write and the window merges a disk
//!   change into its buffer, and the two must agree on what a conflict is
//! - `repos`: a repository somewhere else, and the clone that turns one into a project
//! - `stats`: one reading of the host, and the usage meter's buckets
//! - `tasksrc`: a card on a board somewhere, as one type — the neutral half of the task-source
//!   layer, with the provider trait and the binding in `crates/kubiq-host`
//! - `providers`: the project providers of a project — their settings, the neutral work item and
//!   pull request, the rights, and the message family
//! - `notifications`: what a subsystem raises for the bell, and how it is silenced
//! - `work`: a task as it is written down, and the sessions and agents doing it
//! - `plan`: a plan's annotations — the block one anchors to, its thread, and its state
//! - `mission`: a mission's phase, settings and derived snapshot, and the pure rules both
//!   halves share — the mission is its parent task, there is no record of its own
//! - `conversation`: what a live agent says, in the Agent Client Protocol's vocabulary
//! - `bus`: the switchboard between the one host and the windows attached to it
//! - `log`: the process-wide sink every subsystem writes its diagnostics to
//! - `wire`: the binary framing a socket transport puts the contract in
//! - `carrier`: what both pumps on a byte stream must agree on — the handshake and the heartbeat

pub mod acp;
pub mod api;
pub mod ask;
pub mod assist;
pub mod blocks;
pub mod browser;
pub mod bus;
pub mod canvas;
pub mod carrier;
pub mod catalog;
pub mod connectors;
pub mod conversation;
pub mod db;
pub mod discovery;
pub mod drone;
pub mod exec;
pub mod ext;
pub mod feedback;
pub mod update;
pub mod figure;
pub mod files;
pub mod git;
pub mod help;
pub mod history;
pub mod ids;
pub mod kb;
pub mod log;
pub mod mcp;
pub mod merge;
pub mod messages;
pub mod mission;
pub mod nav;
pub mod notebook;
pub mod notifications;
pub mod plan;
pub mod policy;
pub mod projects;
pub mod providers;
pub mod publish;
pub mod quota;
pub mod remote_tools;
pub mod repos;
pub mod runbook;
pub mod search;
pub mod settings;
pub mod share;
pub mod spaces;
pub mod ssh;
pub mod stats;
pub mod store;
pub mod tasksrc;
pub mod tests;
pub mod tools;
pub mod tunnel;
pub mod vitals;
pub mod wire;
pub mod work;
pub mod workspace;
