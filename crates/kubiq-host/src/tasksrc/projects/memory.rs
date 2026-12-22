//! What the host remembers between two questions, in memory only.
//!
//! Everything here can be asked again, so a restart loses nothing. One lock guards it, and nobody
//! holds that lock across a network call.

use std::collections::{HashMap, HashSet};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use kubiq_proto::ids::{BindingId, ConnectionId, ProjectId, TaskId};
use kubiq_proto::providers::{
    Action, Description, ItemRef, Person, PullDetail, PullRef, PullRow, Refusal,
};
use kubiq_proto::tasksrc::RemoteItem;

/// How long a description of a container is good.
pub const DESCRIBED_FOR: Duration = Duration::from_secs(600);
/// How long the open pull requests are good, when they only say what belongs to an item.
pub const PULLS_FOR: Duration = Duration::from_secs(60);
/// A ceiling on each map that grows with use. Over it, the map starts again.
const MOST: usize = 5_000;

/// The last good answer of one list.
#[derive(Clone)]
pub struct Listed {
    pub items: Vec<RemoteItem>,
    pub after: Option<String>,
    pub total: Option<u32>,
    pub read_at: DateTime<Utc>,
}

/// The open pull requests of one provider, and which of its repositories this project is a
/// checkout of.
#[derive(Clone)]
pub struct OpenPulls {
    pub rows: Vec<PullRow>,
    pub here: Vec<String>,
    pub read_at: Instant,
}

/// An item, wherever it came through: the connection, the container and the id.
pub type Claim = (ConnectionId, String, String);

#[derive(Default)]
pub struct Held {
    /// Who a connection signs in as, for the credential it had then.
    pub me: HashMap<ConnectionId, (u64, Person)>,
    /// What a provider refused to let this account do, for the credential it had then.
    pub denied: HashMap<(BindingId, Action), (u64, String)>,
    /// The last refusal of a whole provider.
    pub refused: HashMap<BindingId, Refusal>,
    /// First pages only, by the query as text.
    pub lists: HashMap<(BindingId, String), Listed>,
    pub described: HashMap<BindingId, (Instant, Description)>,
    /// Each item as it was last shown. Its revision is what a write expects.
    pub seen: HashMap<ItemRef, RemoteItem>,
    pub pulls: HashMap<BindingId, OpenPulls>,
    pub details: HashMap<PullRef, PullDetail>,
    /// Which provider showed an item first, for each query.
    pub claims: HashMap<(ProjectId, String), HashMap<Claim, BindingId>>,
    /// The missions whose steps are compared next.
    pub steps: HashSet<(ProjectId, TaskId)>,
    /// The steps whose child item was refused for good. They are not tried again in this run,
    /// because a call that failed after it made something would make it twice.
    pub steps_refused: HashSet<TaskId>,
    /// The items and pull requests that a verb works on now.
    busy: HashSet<String>,
}

impl Held {
    /// Drop everything known about one provider, after its settings changed.
    pub fn forget(&mut self, id: BindingId) {
        self.denied.retain(|(held, _), _| *held != id);
        self.lists.retain(|(held, _), _| *held != id);
        self.seen.retain(|item, _| item.provider != id);
        self.details.retain(|pull, _| pull.provider != id);
        self.refused.remove(&id);
        self.described.remove(&id);
        self.pulls.remove(&id);
        self.claims.clear();
    }

    /// Remember an item as it was shown, in every list that has it too.
    pub fn see(&mut self, item: ItemRef, remote: &RemoteItem) {
        if self.seen.len() > MOST {
            self.seen.clear();
        }
        for ((provider, _), list) in &mut self.lists {
            if *provider == item.provider {
                for held in list.items.iter_mut().filter(|held| held.id == remote.id) {
                    *held = remote.clone();
                }
            }
        }
        self.seen.insert(item, remote.clone());
    }

    pub fn keep_list(&mut self, key: (BindingId, String), list: Listed) {
        if self.lists.len() > MOST / 10 {
            self.lists.clear();
        }
        self.lists.insert(key, list);
    }

    /// Keep a pull request as it was read. It holds whole patches, so only some of them stay.
    pub fn keep_detail(&mut self, pull: PullRef, detail: &PullDetail) {
        if self.details.len() >= 50 && !self.details.contains_key(&pull) {
            self.details.clear();
        }
        self.details.insert(pull, detail.clone());
    }

    /// The claims of one query. A first page starts them again.
    pub fn claims_of(&mut self, project: ProjectId, query: &str) -> &mut HashMap<Claim, BindingId> {
        if self.claims.len() > MOST / 10 {
            self.claims.clear();
        }
        self.claims.entry((project, query.to_string())).or_default()
    }
}

#[derive(Default)]
pub struct Memory {
    held: Mutex<Held>,
    /// Said when a verb ends.
    free: Condvar,
}

impl Memory {
    pub fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|held| held.into_inner())
    }

    /// Hold `what` while a verb works on it. A second verb waits for the end of the first one. It
    /// then finds what the first one made, because every verb makes only what is missing.
    pub fn busy(&self, what: String) -> Busy<'_> {
        let mut held = self.lock();
        while held.busy.contains(&what) {
            held = self
                .free
                .wait(held)
                .unwrap_or_else(|held| held.into_inner());
        }
        held.busy.insert(what.clone());
        Busy { memory: self, what }
    }
}

/// One thing a verb works on. Dropping it lets the next verb in.
pub struct Busy<'a> {
    memory: &'a Memory,
    what: String,
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.memory.lock().busy.remove(&self.what);
        self.memory.free.notify_all();
    }
}
