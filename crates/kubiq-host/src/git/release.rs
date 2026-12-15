//! When to let go of a project's git handles.
//!
//! A cached repository keeps its pack files open. A project no window watches any more has no
//! need of them, but a window that switches away and back must not pay for a close and an open
//! each time. So a release waits [`GRACE`] after the project becomes unwatched, and watching the
//! project again cancels it.
//!
//! Pure: every call takes `now`, so a test needs no sleep. The coordinator owns the one instance
//! and asks it from the run loop. There is no timer thread.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use kubiq_proto::ids::ProjectId;

/// How long a project stays unwatched before its git handles are released.
pub const GRACE: Duration = Duration::from_secs(60);

/// The releases waiting, one deadline per project.
#[derive(Default)]
pub struct Releases {
    due: HashMap<ProjectId, Instant>,
}

impl Releases {
    /// Schedule a release `GRACE` from `now`. A release already waiting restarts its period.
    pub fn arm(&mut self, project_id: ProjectId, now: Instant) {
        self.due.insert(project_id, now + GRACE);
    }

    /// Drop a pending release: a window watches the project again, or its handles went already.
    pub fn cancel(&mut self, project_id: ProjectId) {
        self.due.remove(&project_id);
    }

    /// How long until the soonest release, or `None` when none is waiting.
    pub fn next_due(&self, now: Instant) -> Option<Duration> {
        self.due
            .values()
            .map(|due| due.saturating_duration_since(now))
            .min()
    }

    /// Take every release whose time has come. The caller checks the project is still unwatched.
    pub fn take_due(&mut self, now: Instant) -> Vec<ProjectId> {
        let expired: Vec<ProjectId> = self
            .due
            .iter()
            .filter(|(_, due)| **due <= now)
            .map(|(project_id, _)| *project_id)
            .collect();
        for project_id in &expired {
            self.due.remove(project_id);
        }
        expired
    }

    /// Whether a release is waiting for this project.
    pub fn pending(&self, project_id: ProjectId) -> bool {
        self.due.contains_key(&project_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> ProjectId {
        ProjectId::generate()
    }

    #[test]
    fn nothing_is_due_before_the_grace_period() {
        let (mut releases, now, a) = (Releases::default(), Instant::now(), id());
        releases.arm(a, now);
        assert!(releases.take_due(now + GRACE - Duration::from_secs(1)).is_empty());
        assert_eq!(releases.next_due(now), Some(GRACE));
    }

    #[test]
    fn expiry_takes_the_project_once() {
        let (mut releases, now, a) = (Releases::default(), Instant::now(), id());
        releases.arm(a, now);
        assert_eq!(releases.take_due(now + GRACE), vec![a]);
        assert!(releases.take_due(now + GRACE * 2).is_empty());
        assert_eq!(releases.next_due(now), None);
    }

    #[test]
    fn cancel_on_return_leaves_nothing_due() {
        let (mut releases, now, a) = (Releases::default(), Instant::now(), id());
        releases.arm(a, now);
        releases.cancel(a);
        assert!(!releases.pending(a));
        assert!(releases.take_due(now + GRACE * 2).is_empty());
    }

    #[test]
    fn repeated_switches_restart_the_period() {
        let (mut releases, now, a) = (Releases::default(), Instant::now(), id());
        releases.arm(a, now);
        releases.arm(a, now + Duration::from_secs(40));
        assert!(releases.take_due(now + GRACE).is_empty());
        assert_eq!(releases.take_due(now + Duration::from_secs(100)), vec![a]);
    }

    #[test]
    fn projects_expire_on_their_own_deadlines() {
        let (mut releases, now) = (Releases::default(), Instant::now());
        let (a, b) = (id(), id());
        releases.arm(a, now);
        releases.arm(b, now + Duration::from_secs(30));
        assert_eq!(releases.take_due(now + GRACE), vec![a]);
        assert!(releases.pending(b));
    }

    #[test]
    fn immediate_removal_clears_the_pending_release() {
        let (mut releases, now, a) = (Releases::default(), Instant::now(), id());
        releases.arm(a, now);
        releases.cancel(a);
        releases.cancel(a);
        assert!(releases.take_due(now + GRACE).is_empty());
    }
}
