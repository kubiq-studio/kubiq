//! The forge half of a project provider: pull requests, their threads and checks, a review and a
//! merge.
//!
//! **No local git here.** Fetch, checkout and push belong to the git worker. A forge answers what
//! only the provider knows, and it is reached through
//! [`TaskProvider::forge`](super::TaskProvider::forge), because one connected project can give both
//! halves.
//!
//! The rules are the tracker's: blocking, no identity held, and an action that the provider does
//! not have answers [`Refusal::Absent`].

use anyhow::Result;
use kubiq_proto::providers::{
    DraftEntry, NewPull, PullDetail, PullRef, PullRow, PullWrite, Refusal, Verdict,
};

use super::{Binding, Identity};

/// What a forge must answer. Every method takes the binding for its container and its
/// [`Setup::repos`](kubiq_proto::providers::Setup::repos).
pub trait Forge: Send + Sync {
    /// Every open pull request of the binding's repositories, newest first. The provider sets
    /// [`Person::me`](kubiq_proto::providers::Person::me) on every person it returns. A list reads
    /// checks and threads only when they come for free.
    fn pulls(&self, who: &Identity, binding: &Binding) -> Result<Vec<PullRow>>;

    /// The pull requests of one source branch, open ones first. What finds the pull request of an
    /// activity.
    fn pulls_of(
        &self,
        who: &Identity,
        binding: &Binding,
        repo: &str,
        branch: &str,
    ) -> Result<Vec<PullRow>>;

    /// Everything about one. A part that the token cannot read becomes a line of
    /// [`PullDetail::missing`], and does not fail the whole.
    fn pull(&self, who: &Identity, binding: &Binding, at: &PullRef) -> Result<PullDetail>;

    fn open(&self, who: &Identity, binding: &Binding, new: &NewPull) -> Result<PullRow>;

    /// Make one change. `head` is the commit that the user looked at. A vote, a merge and an
    /// automatic merge are for that commit only: a provider that cannot send it reads the pull
    /// request first, and answers [`Refusal::Conflict`] when it has another one.
    fn write(
        &self,
        who: &Identity,
        binding: &Binding,
        at: &PullRef,
        head: &str,
        write: &PullWrite,
    ) -> Result<()>;

    /// Publish a review of the commit `head`. `entries` were checked by the caller. A verdict is for
    /// that commit only, as in [`Self::write`]. The answer has one row for each entry, in order: `Err` is one that did not arrive. A provider with
    /// [`Traits::review_whole`](kubiq_proto::providers::Traits::review_whole) sends them as one
    /// review, so all of them arrive or none does.
    fn publish(
        &self,
        who: &Identity,
        binding: &Binding,
        at: &PullRef,
        head: &str,
        entries: &[DraftEntry],
        verdict: Option<Verdict>,
    ) -> Result<Vec<std::result::Result<(), Refusal>>>;

    /// The ref that git fetches to get the head of a pull request, such as `refs/pull/88/head`.
    /// It works for a head in a fork.
    fn head_ref(&self, at: &PullRef) -> String;

    /// The provider's id of the repository behind a git remote address, when it is one of this
    /// binding's. What joins a local branch to a pull request.
    fn repo_of(&self, who: &Identity, binding: &Binding, remote: &str) -> Option<String>;
}
