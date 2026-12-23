//! The contract test that every project provider passes, and the script that stands for the network.
//!
//! [`run`] does what a person does: list, filter, open, change a state, meet a conflict, comment,
//! add a step, read a pull request and publish a review. A step that the provider cannot do must
//! answer [`Refusal::Absent`], and its action must not be in the traits. That is not a failure.
//!
//! A provider test gives recorded answers to a [`Script`]. The script compares the method, the
//! address, the sign-in and the body of each request with what the test wrote down. No live
//! account is there to refuse a wrong request, so the test must.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use kubiq_proto::ids::DraftEntryId;
use kubiq_proto::providers::{
    Action, Anchor, Category, Depth, DraftAt, DraftBy, DraftEntry, DraftState, ItemQuery,
    ItemWrite, PullRef, Refusal, Side, Verdict, Whose,
};
use kubiq_proto::tasksrc::{RemoteItem, RemoteItemId, Revision};
use serde_json::Value;

use super::wire::{Answer, Call, Wire};
use super::{Binding, Identity, TaskProvider, matches, refusal};

/// One request that must come, and its answer.
struct Step {
    method: &'static str,
    url: String,
    /// `Null` is a request with no body. A body that is not JSON is a string.
    body: Value,
    /// `None` is a request that gets no answer.
    answer: Option<Answer>,
}

struct Inner {
    base: String,
    authorization: String,
    steps: Mutex<VecDeque<Step>>,
}

/// The requests of one test, in order.
#[derive(Clone)]
pub struct Script(Arc<Inner>);

impl Script {
    /// `base` stands before the path of every request. `authorization` is the header that each
    /// one must have.
    pub fn new(base: &str, authorization: &str) -> Self {
        Self(Arc::new(Inner {
            base: base.into(),
            authorization: authorization.into(),
            steps: Mutex::default(),
        }))
    }

    /// Expect a request, and answer it with 200.
    pub fn on(&self, method: &'static str, path: &str, body: Value, answer: Value) -> &Self {
        self.refuse(method, path, body, 200, answer)
    }

    pub fn get(&self, path: &str, answer: Value) -> &Self {
        self.on("GET", path, Value::Null, answer)
    }

    /// Expect a request, and answer it with this status.
    pub fn refuse(
        &self,
        method: &'static str,
        path: &str,
        body: Value,
        status: u16,
        answer: Value,
    ) -> &Self {
        let raw = answer.as_str().map(|text| text.as_bytes().to_vec());
        self.0.steps.lock().unwrap().push_back(Step {
            method,
            url: format!("{}{path}", self.0.base),
            body,
            answer: Some(Answer {
                status,
                body: raw.unwrap_or_else(|| answer.to_string().into_bytes()),
                ..Answer::default()
            }),
        });
        self
    }

    /// Expect a request, and lose its answer.
    pub fn lose(&self, method: &'static str, path: &str, body: Value) -> &Self {
        self.0.steps.lock().unwrap().push_back(Step {
            method,
            url: format!("{}{path}", self.0.base),
            body,
            answer: None,
        });
        self
    }

    /// Give the last answer a header.
    pub fn header(&self, name: &str, value: &str) -> &Self {
        let mut steps = self.0.steps.lock().unwrap();
        let last = steps.back_mut().expect("a step to give a header to");
        let answer = last.answer.as_mut().expect("an answer with headers");
        answer.headers.insert(name.into(), value.into());
        drop(steps);
        self
    }

    /// Every request came.
    pub fn done(&self) {
        let steps = self.0.steps.lock().unwrap();
        if let Some(step) = steps.front() {
            panic!(
                "{} requests did not come. The next one is {} {}",
                steps.len(),
                step.method,
                step.url
            );
        }
    }
}

impl Wire for Script {
    fn send(&self, _pin: Option<&str>, call: Call) -> Result<Answer, Refusal> {
        let next = self.0.steps.lock().unwrap().pop_front();
        let Some(step) = next else {
            panic!("no request was expected: {} {}", call.method, call.url);
        };
        assert_eq!(
            format!("{} {}", call.method, call.url),
            format!("{} {}", step.method, step.url)
        );
        let sent = call.body.as_deref().map_or(Value::Null, |body| {
            serde_json::from_slice(body)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(body).into_owned()))
        });
        assert_eq!(sent, step.body, "the body of {} {}", call.method, call.url);
        let signed = call
            .headers
            .iter()
            .find(|(name, _)| *name == "Authorization");
        assert_eq!(
            signed.map(|(_, value)| value.as_str()),
            Some(self.0.authorization.as_str()),
            "the sign-in of {} {}",
            call.method,
            call.url
        );
        step.answer
            .ok_or_else(|| Refusal::Unreachable("no answer".into()))
    }
}

/// What the scenario needs to know of the recorded answers.
pub struct Scenario<'a> {
    pub provider: &'a dyn TaskProvider,
    pub who: &'a Identity,
    pub binding: &'a Binding,
    /// The item that is opened and changed. It is in the first list.
    pub item: RemoteItemId,
    /// The state that the item is moved to.
    pub state: &'a str,
    pub comment: &'a str,
    pub step: &'a str,
    /// The pull request that is read and reviewed. `None` for a provider with no forge.
    pub pull: Option<ReviewCase>,
}

/// The review that the scenario publishes.
pub struct ReviewCase {
    pub at: PullRef,
    /// A line that is in the patch.
    pub line: Anchor,
    pub thread: String,
}

/// An entry of a review that a person accepted.
pub fn entry(at: DraftAt, text: &str) -> DraftEntry {
    DraftEntry {
        id: DraftEntryId::generate(),
        by: DraftBy::Me,
        at,
        text: text.into(),
        state: DraftState::Accepted,
        invalid: None,
    }
}

/// Run the scenario. It panics at the first thing that is not on the contract.
pub fn run(case: &Scenario) {
    let Scenario {
        provider,
        who,
        binding,
        ..
    } = *case;
    let traits = provider.traits();
    let can = |action| traits.actions.contains(&action);

    // List.
    let all = provider
        .page(who, binding, &ItemQuery::default(), None)
        .expect("a list");
    assert!(all.items.iter().any(|item| item.id == case.item));
    for item in &all.items {
        whole(item);
    }

    // Filter: me and unassigned, which is what every assignee filter starts on.
    let query = ItemQuery {
        whose: Whose::start(),
        categories: vec![Category::Proposed, Category::Active, Category::Review],
        ..ItemQuery::default()
    };
    let mine = provider
        .page(who, binding, &query, None)
        .expect("a filtered list");
    assert!(!mine.items.is_empty());
    for item in &mine.items {
        whole(item);
        assert!(matches(item, binding, &query), "{:?}", item.key);
    }

    // Open, by the key that a person types.
    let key = all
        .items
        .iter()
        .find(|item| item.id == case.item)
        .and_then(|item| item.key.clone())
        .expect("a key");
    let found = provider
        .find(who, binding, &key)
        .expect("a key names an item");
    let open = provider.open(who, binding, &found).expect("an item");
    whole(&open);
    assert_eq!(open.facts.depth, Depth::Full);
    assert_eq!(open.id, case.item);

    // Change a state.
    let moved = provider
        .write(
            who,
            binding,
            &case.item,
            &ItemWrite::State(case.state.into()),
            &open.revision,
        )
        .expect("a new state");
    assert_eq!(moved.lane.as_str(), case.state);
    assert_ne!(moved.revision, open.revision);

    // Meet a conflict: a write on what the item was before.
    let title = ItemWrite::Title("A title from an old screen".into());
    let refused = provider
        .write(who, binding, &case.item, &title, &open.revision)
        .expect_err("a write on an old revision");
    let refused = refusal(&refused);
    assert!(matches!(refused, Refusal::Conflict(_)), "{refused:?}");
    if let Some(token) = &who.token {
        assert!(!format!("{refused:?}").contains(token.as_str()));
    }

    // Comment.
    let said = provider
        .write(
            who,
            binding,
            &case.item,
            &ItemWrite::Comment(case.comment.into()),
            &moved.revision,
        )
        .expect("a comment");
    assert!(said.comments.iter().any(|one| one.text == case.comment));

    // Add a step.
    let step = provider.write(
        who,
        binding,
        &case.item,
        &ItemWrite::CreateStep {
            title: case.step.into(),
        },
        &said.revision,
    );
    if can(Action::CreateStep) {
        let item = step.expect("a step");
        assert!(item.facts.steps.iter().any(|one| one.title == case.step));
    } else {
        absent(step);
    }

    // An item cannot change a field that the provider does not have.
    if !can(Action::Field) {
        let write = ItemWrite::Field {
            key: "x".into(),
            value: "y".into(),
        };
        absent(provider.write(who, binding, &case.item, &write, &said.revision));
    }

    // Read a pull request, and publish a review.
    let Some(forge) = provider.forge() else {
        assert!(!traits.forge && case.pull.is_none());
        let none = [
            Action::OpenPull,
            Action::Thread,
            Action::Vote,
            Action::Merge,
        ];
        assert!(!none.into_iter().any(can));
        return;
    };
    assert!(traits.forge);
    let review = case.pull.as_ref().expect("a pull request to read");
    let pull = forge
        .pull(who, binding, &review.at)
        .expect("a pull request");
    assert_eq!(pull.row.number, review.at.number);
    assert!(!pull.head.is_empty() && !pull.base.is_empty());
    assert!(!pull.strategies.is_empty());
    assert!(pull.threads.iter().any(|one| one.id == review.thread));
    let file = pull
        .files
        .iter()
        .find(|file| file.path == review.line.path)
        .expect("the file");
    assert!(file.has_line(review.line.side, review.line.line));
    assert!(!file.has_line(Side::New, 100_000));

    let entries = [
        entry(DraftAt::Summary, "Good, with one question."),
        entry(DraftAt::Line(review.line.clone()), "Why two?"),
        entry(DraftAt::Thread(review.thread.clone()), "Done."),
    ];
    let rows = forge
        .publish(
            who,
            binding,
            &review.at,
            &pull.head,
            &entries,
            Some(Verdict::Approve),
        )
        .expect("a review");
    assert_eq!(rows, vec![Ok(()); entries.len()]);
}

/// Every item has what a list draws.
fn whole(item: &RemoteItem) {
    assert!(!item.title.is_empty() && !item.url.is_empty());
    assert!(item.key.is_some() && !item.facts.state.is_empty());
    assert_ne!(item.revision, Revision::new(""));
    assert!(item.facts.people.iter().all(|one| !one.id.is_empty()));
}

fn absent(result: anyhow::Result<RemoteItem>) {
    let refused = result.expect_err("the provider has no such thing");
    assert_eq!(refusal(&refused), Refusal::Absent);
}
