//! GitHub: issues and pull requests, on github.com and on an Enterprise server.
//!
//! A container is a repository, `owner/name`. An issue is a task, and a sub-issue is a step. A
//! pull request is an issue too for GitHub, so every read of issues leaves pull requests out.
//!
//! - `api`: the requests, REST and GraphQL.
//! - `forge`: pull requests.
//! - this file: issues.
//!
//! Four facts shape the tracker:
//!
//! - **A state is open or closed.** [`Setup::state_labels`] makes a label stand for a state, and
//!   to set such a state replaces the other state labels in the same request that opens the issue.
//! - **A list is a search.** The list endpoint takes one assignee and no words. The search takes
//!   both, and answers no more than 1000 issues. *Me or unassigned* is two searches, *assignee:me*
//!   and *no:assignee*. A search for a second person leaves out the first one, so no issue comes
//!   twice. One search with `OR` is not used: an older Enterprise server reads it as words and
//!   answers a wrong list with no error.
//! - **The search is a filter that can be too wide, and never too narrow.** What it cannot say,
//!   such as the first of two state labels, is checked here on each issue.
//! - **GitHub has no conditional write for an issue.** A write reads the issue first and compares
//!   `updated_at`. That makes the window small, and does not close it.

mod api;
mod forge;

use std::sync::Arc;

use anyhow::Result;
use chrono::{DateTime, NaiveDate, Utc};
use kubiq_proto::connectors::ProviderId;
use kubiq_proto::providers::{
    Action, Category, Cycle, CycleFilter, Depth, Description, Facts, ItemLink, ItemQuery,
    ItemShort, ItemWrite, NewItem, Person, Reach, Refusal, Role, Setup, StateInfo, States, Steps,
    Traits, TypeInfo, Verdict, Whose, Words,
};
use kubiq_proto::tasksrc::{
    ConfigField, FacetValue, Facets, ProviderCaps, RemoteCheckId, RemoteComment, RemoteContainer,
    RemoteContainerId, RemoteDraft, RemoteItem, RemoteItemId, RemoteLane, RemoteLaneId,
    RemotePatch, Revision,
};
use serde_json::{Value, json};

use super::wire::{Net, Wire, encode};
use super::{Binding, Halfway, Identity, ItemPage, TaskProvider, forge::Forge, unread, unsent};
use api::{Api, soft};

/// The provider's stable key, which is what a binding names.
pub const ID: &str = "github";

/// The ids of the three states that GitHub has itself.
pub const OPEN: &str = "open";
pub const CLOSED: &str = "closed";
pub const NOT_PLANNED: &str = "not_planned";
/// What stands before the name of a label that is used as a state.
const LABEL: &str = "label:";

/// The type of an issue that has none.
const ISSUE: &str = "Issue";

/// How many issues one search answers, and the last page that GitHub gives of one.
const PAGE: u32 = 50;
const LAST_PAGE: u32 = 1000 / PAGE;

const CAPS: ProviderCaps = ProviderCaps {
    write_lane: true,
    write_title: true,
    write_body: true,
    write_labels: true,
    // The assignee of a synchronised task is free text, and one here is an account.
    write_assignee: false,
    // A list has no comments. `open` reads them.
    comments_read: false,
    comments_write: true,
    checklist_read: false,
    checklist_write: false,
    conditional_write: false,
    server_query: true,
    hierarchy: true,
};

/// The GitHub client. It holds no identity: that one comes with each call.
#[derive(Clone)]
pub struct Github {
    wire: Arc<dyn Wire>,
}

impl Github {
    pub fn new() -> Self {
        Self::with_wire(Arc::new(Net::default()))
    }

    pub fn with_wire(wire: Arc<dyn Wire>) -> Self {
        Self { wire }
    }

    fn api<'a>(&'a self, who: &'a Identity) -> Result<Api<'a>, Refusal> {
        Api::new(self.wire.as_ref(), who)
    }
}

impl Default for Github {
    fn default() -> Self {
        Self::new()
    }
}

// ── reading ──────────────────────────────────────────────────────────

fn text(value: &Value, path: &str) -> String {
    value
        .pointer(path)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn number(value: &Value, path: &str) -> u64 {
    value.pointer(path).and_then(Value::as_u64).unwrap_or(0)
}

fn list<'a>(value: &'a Value, path: &str) -> &'a [Value] {
    value
        .pointer(path)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn when(value: &Value, path: &str) -> DateTime<Utc> {
    value
        .pointer(path)
        .and_then(Value::as_str)
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map_or_else(DateTime::default, |at| at.with_timezone(&Utc))
}

/// A person. A deleted account has no user object, and GitHub shows it as `ghost`.
fn person(value: Option<&Value>, who: &Identity) -> Person {
    let login = value.map(|user| text(user, "/login")).unwrap_or_default();
    let login = if login.is_empty() {
        "ghost".to_string()
    } else {
        login
    };
    Person {
        me: login.eq_ignore_ascii_case(who.account.trim()),
        name: login.clone(),
        id: login,
    }
}

/// `/repos/owner/name` of a repository that is written `owner/name`.
fn repo_path(repo: &str) -> Result<String, Refusal> {
    match repo.split_once('/') {
        Some((owner, name)) if !owner.is_empty() && !name.is_empty() && !name.contains('/') => {
            Ok(format!("/repos/{}/{}", encode(owner), encode(name)))
        }
        _ => Err(Refusal::Missing(format!(
            "`{repo}` is not a repository. Write owner/name."
        ))),
    }
}

/// The repository and the number that an item id names. An issue of the container is its number
/// alone. An issue of another repository, such as a sub-issue there, is `owner/name#88`.
fn locate(binding: &Binding, id: &RemoteItemId) -> Result<(String, u64), Refusal> {
    let bad = || Refusal::Missing(format!("There is no issue {id}."));
    let (repo, number) = match id.as_str().rsplit_once('#') {
        Some((repo, number)) => (repo.to_string(), number),
        None => (binding.container.to_string(), id.as_str()),
    };
    Ok((repo, number.parse().map_err(|_| bad())?))
}

fn issue_path(binding: &Binding, id: &RemoteItemId) -> Result<String, Refusal> {
    let (repo, number) = locate(binding, id)?;
    Ok(format!("{}/issues/{number}", repo_path(&repo)?))
}

/// The id and the key of an issue, as this binding names it.
fn named(binding: &Binding, repo: &str, number: u64) -> (RemoteItemId, String) {
    if repo.is_empty() || repo.eq_ignore_ascii_case(binding.container.as_str()) {
        (RemoteItemId::new(number.to_string()), format!("#{number}"))
    } else {
        let id = format!("{repo}#{number}");
        (RemoteItemId::new(id.clone()), id)
    }
}

/// `owner/name`, out of an API address of a repository or of a thing in it.
fn repo_of_url(url: &str) -> String {
    url.split_once("/repos/")
        .map(|(_, rest)| rest.splitn(3, '/').take(2).collect::<Vec<_>>().join("/"))
        .unwrap_or_default()
}

/// The state of an issue: its id, its word and its category.
fn state_of(setup: &Setup, state: &str, reason: &str, labels: &[String]) -> StateInfo {
    let of = |id: &str, name: &str, category| StateInfo {
        id: id.into(),
        name: name.into(),
        category,
    };
    if state.eq_ignore_ascii_case("closed") {
        // A duplicate is closed with no work done, like an issue that is not planned.
        return match reason.to_ascii_lowercase().as_str() {
            "not_planned" | "duplicate" => {
                of(NOT_PLANNED, "Closed as not planned", Category::Dropped)
            }
            _ => of(CLOSED, "Closed", Category::Done),
        };
    }
    setup
        .state_labels
        .iter()
        .find(|held| labels.iter().any(|label| same(label, &held.label)))
        .map_or_else(
            || of(OPEN, "Open", Category::Proposed),
            |held| {
                of(
                    &format!("{LABEL}{}", held.label),
                    &held.label,
                    held.category,
                )
            },
        )
}

/// GitHub's label names and logins do not differ by case.
fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn is_state_label(setup: &Setup, label: &str) -> bool {
    setup
        .state_labels
        .iter()
        .any(|held| same(&held.label, label))
}

/// Every state that an issue of this binding can have.
fn states(setup: &Setup) -> Vec<StateInfo> {
    let mut all = vec![state_of(setup, OPEN, "", &[])];
    all.extend(
        setup
            .state_labels
            .iter()
            .map(|held| state_of(setup, OPEN, "", std::slice::from_ref(&held.label))),
    );
    all.push(state_of(setup, CLOSED, "", &[]));
    all.push(state_of(setup, CLOSED, NOT_PLANNED, &[]));
    all
}

fn labels_of(issue: &Value) -> Vec<String> {
    list(issue, "/labels")
        .iter()
        // A label is an object, or its name alone in an old answer.
        .map(|label| match label.as_str() {
            Some(name) => name.to_string(),
            None => text(label, "/name"),
        })
        .filter(|name| !name.is_empty())
        .collect()
}

/// The milestones, with the current one marked.
///
/// A GitHub milestone has no start. The current one is the open milestone that is due next. A
/// repository whose milestones have no date has no current one, and then the filter keeps all.
fn cycles(milestones: &[Value], today: NaiveDate) -> Vec<Cycle> {
    let mut cycles: Vec<Cycle> = milestones.iter().map(cycle).collect();
    let next = cycles
        .iter()
        .filter_map(|one| one.due)
        .filter(|due| *due >= today)
        .min();
    if let Some(current) = cycles
        .iter_mut()
        .find(|one| next.is_some() && one.due == next)
    {
        current.current = true;
    }
    cycles
}

fn cycle(milestone: &Value) -> Cycle {
    Cycle {
        id: number(milestone, "/number").to_string(),
        name: text(milestone, "/title"),
        current: false,
        due: text(milestone, "/due_on")
            .get(..10)
            .and_then(|day| day.parse().ok()),
    }
}

/// One issue. `None` for a pull request.
fn item(
    issue: &Value,
    binding: &Binding,
    who: &Identity,
    current: Option<&Cycle>,
) -> Option<RemoteItem> {
    if issue
        .get("pull_request")
        .is_some_and(|pull| !pull.is_null())
    {
        return None;
    }
    let repo = repo_of_url(&text(issue, "/url"));
    let (id, key) = named(binding, &repo, number(issue, "/number"));
    let labels = labels_of(issue);
    let state = state_of(
        &binding.setup,
        &text(issue, "/state"),
        &text(issue, "/state_reason"),
        &labels,
    );
    let people: Vec<Person> = list(issue, "/assignees")
        .iter()
        .map(|one| person(Some(one), who))
        .collect();
    let kind = Some(text(issue, "/type/name"))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| ISSUE.into());
    let mut planned = issue
        .get("milestone")
        .filter(|milestone| milestone.is_object())
        .map(cycle);
    if let Some(planned) = &mut planned {
        planned.current = current.is_some_and(|one| one.id == planned.id);
    }
    Some(RemoteItem {
        id,
        key: Some(key),
        url: text(issue, "/html_url"),
        lane: RemoteLaneId::new(state.id),
        title: text(issue, "/title"),
        body: text(issue, "/body"),
        assignees: people.iter().map(|one| one.name.clone()).collect(),
        kind_hint: Some(kind),
        priority_hint: None,
        parent: None,
        checklist: Vec::new(),
        comments: Vec::new(),
        revision: Revision::new(text(issue, "/updated_at")),
        updated_at: when(issue, "/updated_at"),
        facts: Facts {
            state: state.name,
            category: state.category,
            people,
            people_read: issue.get("assignees").is_some_and(Value::is_array),
            author: Some(person(issue.get("user"), who)),
            cycle: planned,
            created_at: Some(when(issue, "/created_at")),
            steps_done: number(issue, "/sub_issues_summary/completed") as u32,
            steps_total: number(issue, "/sub_issues_summary/total") as u32,
            locked: issue.get("locked").and_then(Value::as_bool) == Some(true),
            ..Facts::default()
        },
        labels,
    })
}

/// The short form of an issue, out of a REST or a GraphQL answer.
fn short(issue: &Value, binding: &Binding) -> ItemShort {
    let repo = match text(issue, "/repository/nameWithOwner") {
        named if !named.is_empty() => named,
        _ => repo_of_url(&text(issue, "/url")),
    };
    let (id, key) = named(binding, &repo, number(issue, "/number"));
    let reason = text(issue, "/state_reason") + &text(issue, "/stateReason");
    let state = state_of(
        &binding.setup,
        &text(issue, "/state"),
        &reason,
        &labels_of(issue),
    );
    ItemShort {
        id,
        key: Some(key),
        title: text(issue, "/title"),
        url: Some(text(issue, "/html_url"))
            .filter(|url| !url.is_empty())
            .unwrap_or_else(|| text(issue, "/url")),
        kind: Some(text(issue, "/type/name"))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| ISSUE.into()),
        state: state.name,
        category: state.category,
        check: None,
    }
}

fn comment(value: &Value) -> RemoteComment {
    RemoteComment {
        id: RemoteItemId::new(number(value, "/id").to_string()),
        author: person(value.get("user"), &nobody()).name,
        text: text(value, "/body"),
        created_at: when(value, "/created_at"),
    }
}

/// For a name where it does not matter whether it is me.
fn nobody() -> Identity {
    Identity {
        provider: ProviderId::Github,
        instance: None,
        account: String::new(),
        token: None,
        pin: None,
    }
}

/// The role that a type starts with. An organisation names its own types.
fn role_of(name: &str) -> Role {
    if name.eq_ignore_ascii_case("epic") {
        Role::Group
    } else {
        Role::Task
    }
}

// ── the query ────────────────────────────────────────────────────────

fn quoted(value: &str) -> String {
    format!("\"{}\"", value.replace(['"', '\\'], " "))
}

/// Words of a title, so that no word is read as a qualifier or an operator.
fn title_words(typed: &str) -> String {
    let words: Vec<String> = typed
        .split_whitespace()
        .map(|word| match word.chars().all(char::is_alphanumeric) {
            true if !matches!(word, "AND" | "OR" | "NOT") => word.to_string(),
            _ => quoted(word),
        })
        .collect();
    if words.is_empty() {
        String::new()
    } else {
        format!(" {} in:title", words.join(" "))
    }
}

/// The searches that together are `whose`. No issue is in two of them. An empty list is nobody.
fn searches(whose: &[Whose], me: &str) -> Vec<String> {
    let has = |one: &Whose| whose.contains(one);
    let everyone = whose.is_empty() || has(&Whose::Everyone);
    // GitHub has no team in a repository, so the team is everybody who has an issue.
    if everyone || (has(&Whose::Team) && has(&Whose::Unassigned)) {
        return vec![String::new()];
    }
    if has(&Whose::Team) {
        return vec![" -no:assignee".into()];
    }
    let login = |text: &str| {
        !text.is_empty()
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    };
    let mut logins: Vec<&str> = Vec::new();
    for one in whose {
        let named = match one {
            Whose::Me => me,
            // The id of a person at another provider is not a login here. The name can be one.
            Whose::Person { id, name } => {
                if login(id) {
                    id
                } else {
                    name
                }
            }
            _ => continue,
        };
        if login(named) && !logins.iter().any(|held| held.eq_ignore_ascii_case(named)) {
            logins.push(named);
        }
    }
    let mut searches: Vec<String> = Vec::new();
    let mut before = String::new();
    for login in logins {
        searches.push(format!(" assignee:{login}{before}"));
        before.push_str(&format!(" -assignee:{login}"));
    }
    if has(&Whose::Unassigned) {
        searches.push(" no:assignee".into());
    }
    searches
}

/// The part of the search that is the same for every person.
fn base_search(binding: &Binding, query: &ItemQuery, cycles: &[Cycle]) -> String {
    let setup = &binding.setup;
    let mut search = format!("repo:{} is:issue", binding.container);
    let wanted: Vec<StateInfo> = states(setup)
        .into_iter()
        .filter(|state| wants(setup, query, state))
        .collect();
    let closed = |state: &StateInfo| state.id == CLOSED || state.id == NOT_PLANNED;
    if wanted.iter().all(closed) {
        search.push_str(" is:closed");
    } else if !wanted.iter().any(closed) {
        search.push_str(" is:open");
        // All of them are labels: ask for these labels, and a comma means *or*.
        if wanted.iter().all(|state| state.id.starts_with(LABEL)) {
            let names: Vec<String> = wanted.iter().map(|state| quoted(&state.name)).collect();
            search.push_str(&format!(" label:{}", names.join(",")));
        } else if wanted.len() == 1 {
            for held in &setup.state_labels {
                search.push_str(&format!(" -label:{}", quoted(&held.label)));
            }
        }
    }
    if query.cycle == CycleFilter::Current && cycles.iter().any(|one| one.current) {
        // An issue with no milestone stays, so the search leaves out the other milestones. The
        // length of a search has a limit, and the check of each issue does the rest.
        for other in cycles.iter().filter(|one| !one.current).take(5) {
            search.push_str(&format!(" -milestone:{}", quoted(&other.name)));
        }
    }
    search.push_str(&title_words(&query.text));
    let own = setup.query.trim();
    if own.contains(" OR ") {
        search.push_str(&format!(" ({own})"));
    } else if !own.is_empty() {
        search.push_str(&format!(" {own}"));
    }
    search
}

/// Whether a list with this query has issues of this state.
fn wants(setup: &Setup, query: &ItemQuery, state: &StateInfo) -> bool {
    let held = setup.states.get(&state.id);
    let category = setup.category(&state.id, state.category);
    !held.is_some_and(|held| held.hidden)
        && (query.categories.is_empty() || query.categories.contains(&category))
}

/// Whether an issue that a search found is in the list. It checks what the search cannot say.
fn keeps(item: &RemoteItem, binding: &Binding, query: &ItemQuery, cycles: &[Cycle]) -> bool {
    let state = StateInfo {
        id: item.lane.to_string(),
        name: String::new(),
        category: item.facts.category,
    };
    let kind = item.kind_hint.as_deref().unwrap_or(ISSUE);
    // The user's own search text can name another repository.
    !item.id.as_str().contains('#')
        && wants(&binding.setup, query, &state)
        && binding.setup.role(kind, role_of(kind)) == Role::Task
        && (query.cycle == CycleFilter::Any
            || !cycles.iter().any(|one| one.current)
            || item.facts.cycle.as_ref().is_none_or(|one| one.current))
}

// ── the tracker ──────────────────────────────────────────────────────

impl Github {
    fn milestones(&self, api: &Api, repo: &str) -> Result<Vec<Cycle>, Refusal> {
        let rows = soft(api.all(&format!("{repo}/milestones?state=open"), ""))?;
        Ok(cycles(&rows.unwrap_or_default().0, Utc::now().date_naive()))
    }

    /// Read an issue and refuse when it is not the one that the person saw.
    fn unchanged(&self, api: &Api, path: &str, expect: &Revision) -> Result<Value, Refusal> {
        let issue = here(api, api.get(path)?, path)?;
        let now = text(&issue, "/updated_at");
        if !expect.as_str().is_empty() && now != expect.as_str() {
            return Err(Refusal::Conflict(
                "The issue changed on GitHub since it was read.".into(),
            ));
        }
        Ok(issue)
    }

    /// Change the issue `was`, and check that GitHub took the change. It answers 200 and leaves out
    /// the labels and the assignees that this account cannot set.
    fn patch(&self, api: &Api, path: &str, was: &Value, body: &Value) -> Result<Value> {
        // GitHub ignores the reason when the state does not change. So an issue that is closed
        // with another reason opens first.
        let reason = body.get("state_reason");
        let opens = reason.is_some()
            && text(was, "/state") == "closed"
            && was.get("state_reason") != reason;
        if opens {
            api.send("PATCH", path, &json!({ "state": "open" }))
                .map_err(|why| match why {
                    // Nobody knows whether it is open now, so it is read again.
                    Refusal::Unreachable(_) | Refusal::Other(_) => {
                        anyhow::Error::from(Halfway(why))
                    }
                    why => why.into(),
                })?;
        }
        let sent = api.send("PATCH", path, body);
        let closed = sent
            .as_ref()
            .is_ok_and(|issue| text(issue, "/state") == "closed");
        sent.and_then(|issue| taken(&issue, body).map(|()| issue))
            .map_err(|why| {
                if opens && !closed {
                    let note = format!("The issue is open now, and it was not closed again: {why}");
                    Halfway(Refusal::Other(note)).into()
                } else {
                    why.into()
                }
            })
    }

    /// A step of an issue: one of its sub-issues, in the same repository.
    fn step(
        &self,
        api: &Api,
        binding: &Binding,
        parent: &str,
        id: &RemoteItemId,
    ) -> Result<Value, Refusal> {
        let (repo, at) = locate(binding, id)?;
        if !repo.eq_ignore_ascii_case(binding.container.as_str()) {
            return Err(Refusal::Other(format!(
                "Issue {id} is in another repository. Change it there."
            )));
        }
        let (steps, _) = match api.all(&format!("{parent}/sub_issues"), "") {
            Err(Refusal::Missing(_)) => return Err(Refusal::Absent),
            steps => steps?,
        };
        steps
            .into_iter()
            .find(|one| {
                // The id of a sub-issue of another repository has the name of that repository.
                number(one, "/number") == at && short(one, binding).id.as_str() == at.to_string()
            })
            .ok_or_else(|| Refusal::Conflict(format!("Issue {id} is no step of this issue now.")))
    }

    /// Refuse when the server has no sub-issues, which an older Enterprise server has not. An
    /// issue that is made first would stay with no parent.
    fn has_steps(&self, api: &Api, parent: &str) -> Result<(), Refusal> {
        match api.get(&format!("{parent}/sub_issues?per_page=1")) {
            Err(Refusal::Missing(_)) => Err(Refusal::Absent),
            answer => answer.map(drop),
        }
    }

    fn sub_issue(&self, api: &Api, parent: &str, made: &Value) -> Result<(), Refusal> {
        api.send(
            "POST",
            &format!("{parent}/sub_issues"),
            &json!({ "sub_issue_id": number(made, "/id") }),
        )
        .map(drop)
        .map_err(|refused| {
            Refusal::Other(format!(
                "GitHub made issue #{}, and did not add it to its parent: {refused}",
                number(made, "/number")
            ))
        })
    }
}

/// Whether the state, the labels and the assignees of a request are in the answer.
fn taken(issue: &Value, asked: &Value) -> Result<(), Refusal> {
    let labels = labels_of(issue);
    let people: Vec<String> = list(issue, "/assignees")
        .iter()
        .map(|one| text(one, "/login"))
        .collect();
    for (key, held, what) in [
        ("/labels", labels, "label"),
        ("/assignees", people, "assignee"),
    ] {
        let lost = list(asked, key)
            .iter()
            .filter_map(Value::as_str)
            .find(|name| !held.iter().any(|one| same(one, name)));
        if let Some(name) = lost {
            return Err(Refusal::Other(format!(
                "GitHub did not set the {what} {name}. This account cannot set it on this \
                 repository."
            )));
        }
    }
    let ignored = ["state", "state_reason"].iter().any(|key| {
        asked
            .get(key)
            .is_some_and(|one| issue.get(key) != Some(one))
    });
    if ignored {
        return Err(Refusal::Other(
            "GitHub did not set the state of the issue.".into(),
        ));
    }
    Ok(())
}

/// The change that puts an issue in a state.
fn state_body(setup: &Setup, state: &str, labels: &[String]) -> Result<Value, Refusal> {
    let mut kept: Vec<String> = labels
        .iter()
        .filter(|label| !is_state_label(setup, label))
        .cloned()
        .collect();
    let mut body = match state {
        OPEN => json!({ "state": "open" }),
        CLOSED => json!({ "state": "closed", "state_reason": "completed" }),
        NOT_PLANNED => json!({ "state": "closed", "state_reason": "not_planned" }),
        _ => {
            let label = state
                .strip_prefix(LABEL)
                .filter(|label| is_state_label(setup, label))
                .ok_or_else(|| Refusal::Missing(format!("There is no state {state}.")))?;
            kept.push(label.to_string());
            json!({ "state": "open" })
        }
    };
    if kept != labels {
        body["labels"] = json!(kept);
    }
    Ok(body)
}

// ── what a sign-in can reach ─────────────────────────────────────────

/// The row for the private repositories of a sign-in through a GitHub App.
const PRIVATE: &str = "Private repositories";

const ORG_HIDES: &str = "An organization can hide its private repositories until an owner approves \
                         the application.";

/// What made the token. GitHub says it in the first letters.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TokenKind {
    /// A user token of a GitHub App (`ghu_`). It ignores scopes. It reaches private repositories
    /// only where the App is installed, with the permissions of the App.
    App,
    /// A token of an OAuth App (`gho_`). An organization can refuse the application.
    OauthApp,
    /// A personal access token, or a token of a server that does not say.
    Other,
}

impl TokenKind {
    fn of(who: &Identity) -> Self {
        match who.token.as_deref() {
            Some(token) if token.starts_with("ghu_") => Self::App,
            Some(token) if token.starts_with("gho_") => Self::OauthApp,
            _ => Self::Other,
        }
    }
}

/// One account where the GitHub App is installed, as this user sees it.
struct Installation {
    login: String,
    /// The page of the installation, when it is on the server of the connection.
    url: Option<String>,
    /// Only some repositories, and not all of them.
    selected: bool,
    suspended: bool,
    /// The permissions that Kubiq uses and the installation does not give.
    missing: Vec<&'static str>,
}

fn installations(api: &Api) -> Result<Vec<Installation>, Refusal> {
    let (rows, _) = api.all("/user/installations", "installations")?;
    Ok(rows
        .iter()
        .map(|row| Installation {
            login: text(row, "/account/login"),
            url: Some(text(row, "/html_url"))
                .filter(|url| url.starts_with(&format!("{}/", api.web))),
            selected: text(row, "/repository_selection") == "selected",
            suspended: row.get("suspended_at").is_some_and(|at| !at.is_null()),
            missing: [
                ("Contents", "/permissions/contents"),
                ("Issues", "/permissions/issues"),
                ("Pull requests", "/permissions/pull_requests"),
            ]
            .into_iter()
            .filter(|(_, path)| text(row, path).is_empty())
            .map(|(label, _)| label)
            .collect(),
        })
        .collect())
}

/// The page with the GitHub Apps of the user. The page of one App needs its name, which GitHub
/// gives only with an installation.
fn apps(api: &Api) -> String {
    format!("{}/settings/apps", api.web)
}

/// The page with the OAuth Apps that the user authorized, each with its organizations.
fn applications(api: &Api) -> String {
    format!("{}/settings/applications", api.web)
}

fn tried(label: &str, refused: Option<Refusal>) -> Reach {
    Reach {
        label: label.into(),
        ok: refused.is_none(),
        note: refused.map(|why| why.to_string()).unwrap_or_default(),
        link: None,
    }
}

/// The private repositories that a GitHub App reaches, and the permissions that it does not have.
fn private_rows(api: &Api, held: &[Installation]) -> Vec<Reach> {
    let live: Vec<&Installation> = held.iter().filter(|one| !one.suspended).collect();
    if live.is_empty() {
        let (note, link) = match held.first() {
            Some(one) => (
                format!(
                    "The installation of the GitHub App for {} is suspended, so this sign-in \
                     reaches public repositories only. Open the installation on GitHub and \
                     unsuspend it. Then check again.",
                    one.login
                ),
                one.url.clone(),
            ),
            None => (
                "The GitHub App is not installed, so this sign-in reaches public repositories \
                 only. Open the App on GitHub, press Install App and choose the repositories. \
                 Then check again."
                    .into(),
                Some(apps(api)),
            ),
        };
        return vec![Reach {
            label: PRIVATE.into(),
            ok: false,
            note,
            link,
        }];
    }
    let accounts: Vec<String> = live
        .iter()
        .map(|one| {
            let which = if one.selected { "selected" } else { "all" };
            format!("{} ({which} repositories)", one.login)
        })
        .collect();
    let mut selected = live.iter().filter(|one| one.selected);
    let mut rows = vec![Reach {
        label: PRIVATE.into(),
        ok: true,
        note: format!("The GitHub App is installed for {}.", accounts.join(", ")),
        link: selected.next().and_then(|one| one.url.clone()),
    }];
    // One row has one link, so each further account with selected repositories has a row.
    rows.extend(selected.map(|one| Reach {
        label: format!("Private repositories of {}", one.login),
        ok: true,
        note: "Selected repositories only.".into(),
        link: one.url.clone(),
    }));
    for one in live {
        rows.extend(one.missing.iter().map(|label| {
            Reach {
                label: format!("{label} of {}", one.login),
                ok: false,
                note:
                    "The GitHub App does not have this permission. Add it in the settings of the \
                   App. Then accept it on the page of the installation."
                        .into(),
                link: one.url.clone(),
            }
        }));
    }
    rows
}

/// The row of a repository that GitHub answers with a 404, and where the right to it is given.
fn unread_repo(api: &Api, kind: TokenKind, repo: &str) -> Reach {
    let owner = repo.split('/').next().unwrap_or_default();
    let (more, link) = match kind {
        TokenKind::App => match installations(api) {
            Ok(held) => match held
                .iter()
                .find(|one| one.login.eq_ignore_ascii_case(owner))
            {
                Some(one) if one.suspended => (
                    format!(" The installation of the GitHub App for {owner} is suspended."),
                    one.url.clone(),
                ),
                Some(one) => (
                    " Add the repository to the installation of the GitHub App.".into(),
                    one.url.clone(),
                ),
                None => (
                    format!(
                        " The GitHub App is not installed for {owner}. Open the App on GitHub, \
                         press Install App and choose the repository."
                    ),
                    Some(apps(api)),
                ),
            },
            Err(_) => (String::new(), None),
        },
        TokenKind::OauthApp => (format!(" {ORG_HIDES}"), Some(applications(api))),
        TokenKind::Other => (String::new(), None),
    };
    Reach {
        label: "Repository".into(),
        ok: false,
        note: format!(
            "GitHub did not find {repo}. GitHub gives the same answer for a private repository \
             that this sign-in cannot read.{more}"
        ),
        link,
    }
}

impl TaskProvider for Github {
    fn id(&self) -> &'static str {
        ID
    }

    fn label(&self) -> &'static str {
        "GitHub"
    }

    fn caps(&self) -> ProviderCaps {
        CAPS
    }

    fn connector(&self) -> Option<ProviderId> {
        Some(ProviderId::Github)
    }

    /// None. Everything that GitHub needs is in the settings that every provider has.
    fn config_schema(&self) -> &'static [ConfigField] {
        &[]
    }

    fn containers(&self, who: &Identity) -> Result<Vec<RemoteContainer>> {
        let (rows, _) = self.api(who)?.all("/user/repos?sort=pushed", "")?;
        Ok(rows
            .iter()
            .filter(|repo| repo.get("archived").and_then(Value::as_bool) != Some(true))
            .map(|repo| RemoteContainer {
                id: RemoteContainerId::new(text(repo, "/full_name")),
                name: text(repo, "/full_name"),
                url: text(repo, "/html_url"),
            })
            .collect())
    }

    fn lanes(&self, _who: &Identity, binding: &Binding) -> Result<Vec<RemoteLane>> {
        Ok(states(&binding.setup)
            .into_iter()
            .enumerate()
            .map(|(at, state)| RemoteLane {
                id: RemoteLaneId::new(state.id),
                name: state.name,
                position: Some(at as i64),
            })
            .collect())
    }

    fn facets(&self, who: &Identity, binding: &Binding) -> Result<Facets> {
        let repo = repo_path(binding.container.as_str())?;
        let (labels, _) = self.api(who)?.all(&format!("{repo}/labels"), "")?;
        let mut facets = Facets::default();
        facets.insert(
            "labels",
            labels
                .iter()
                .map(|label| FacetValue::new(text(label, "/name"), text(label, "/name")))
                .collect(),
        );
        Ok(facets)
    }

    /// Every open issue of the repository. The list endpoint, because a synchronised board wants
    /// what is there now and the search can be some seconds behind.
    fn query(&self, who: &Identity, binding: &Binding) -> Result<Vec<RemoteItem>> {
        let repo = repo_path(binding.container.as_str())?;
        let api = self.api(who)?;
        let (rows, _) = api.all(&format!("{repo}/issues?state=open"), "")?;
        // An item with the name of another repository is not the one that a copy has.
        let ours = |issue: &Value| {
            let held = repo_of_url(&text(issue, "/url"));
            held.is_empty() || held.eq_ignore_ascii_case(binding.container.as_str())
        };
        if !rows.iter().all(ours) {
            return Err(api.moved(&repo).into());
        }
        Ok(rows
            .iter()
            .filter_map(|issue| item(issue, binding, who, None))
            .collect())
    }

    fn fetch(
        &self,
        who: &Identity,
        binding: &Binding,
        ids: &[RemoteItemId],
    ) -> Result<Vec<RemoteItem>> {
        let api = self.api(who)?;
        let mut items = Vec::with_capacity(ids.len());
        for id in ids {
            let path = issue_path(binding, id)?;
            match api.get(&path).and_then(|issue| here(&api, issue, &path)) {
                Ok(issue) => items.extend(item(&issue, binding, who, None)),
                // An issue that is gone or in another repository is not in the answer, which is how
                // a link learns it.
                Err(Refusal::Missing(_)) => {}
                Err(refused) => return Err(refused.into()),
            }
        }
        Ok(items)
    }

    fn create(&self, who: &Identity, binding: &Binding, draft: &RemoteDraft) -> Result<RemoteItem> {
        let api = self.api(who)?;
        let repo = repo_path(binding.container.as_str())?;
        let mut issue = api.send(
            "POST",
            &format!("{repo}/issues"),
            &json!({ "title": draft.title, "body": draft.body, "labels": draft.labels }),
        )?;
        if !matches!(draft.lane.as_str(), "" | OPEN) {
            let path = format!("{repo}/issues/{}", number(&issue, "/number"));
            let body = state_body(&binding.setup, draft.lane.as_str(), &labels_of(&issue))?;
            issue = self.patch(&api, &path, &issue, &body)?;
        }
        Ok(item(&issue, binding, who, None).ok_or_else(not_an_issue)?)
    }

    fn update(
        &self,
        who: &Identity,
        binding: &Binding,
        id: &RemoteItemId,
        patch: &RemotePatch,
        expect: &Revision,
    ) -> Result<RemoteItem> {
        let api = self.api(who)?;
        let path = issue_path(binding, id)?;
        let mut issue = self.unchanged(&api, &path, expect)?;
        let labels = patch.labels.clone().unwrap_or_else(|| labels_of(&issue));
        let mut body = match &patch.lane {
            Some(lane) => state_body(&binding.setup, lane.as_str(), &labels)?,
            None => json!({}),
        };
        if patch.labels.is_some() && body.get("labels").is_none() {
            body["labels"] = json!(labels);
        }
        if let Some(title) = &patch.title {
            body["title"] = json!(title);
        }
        if let Some(text) = &patch.body {
            body["body"] = json!(text);
        }
        if body != json!({}) {
            issue = self.patch(&api, &path, &issue, &body)?;
        }
        Ok(item(&issue, binding, who, None).ok_or_else(not_an_issue)?)
    }

    fn comment(
        &self,
        who: &Identity,
        binding: &Binding,
        id: &RemoteItemId,
        text: &str,
    ) -> Result<RemoteComment> {
        let api = self.api(who)?;
        let path = issue_path(binding, id)?;
        here(&api, api.get(&path)?, &path)?;
        let made = api
            .send(
                "POST",
                &format!("{path}/comments"),
                &json!({ "body": text }),
            )
            .map_err(|refused| match refused {
                // This is about one issue, and not about what the account can do.
                Refusal::Denied(note) if note.contains("locked") => Refusal::Other(note),
                refused => refused,
            })?;
        Ok(comment(&made))
    }

    fn set_check(
        &self,
        _who: &Identity,
        _binding: &Binding,
        _id: &RemoteItemId,
        _item: &RemoteCheckId,
        _done: bool,
    ) -> Result<()> {
        Err(Refusal::Absent.into())
    }

    fn traits(&self) -> Traits {
        Traits {
            words: Words {
                container: "Repository".into(),
                items: "Issues".into(),
                cycle: "Milestone".into(),
                query: Some("issue search".into()),
            },
            steps: Steps::Items,
            states: States::OpenClosed,
            teams: false,
            tracker: true,
            forge: true,
            repos: false,
            actions: [
                Action::State,
                Action::Assign,
                Action::Title,
                Action::Body,
                Action::Labels,
                Action::Comment,
                Action::Create,
                Action::Step,
                Action::CreateStep,
                Action::Link,
                Action::OpenPull,
                Action::Thread,
                Action::Resolve,
                Action::Vote,
                Action::Merge,
                Action::AutoMerge,
                Action::Rerun,
            ]
            .into(),
            verdicts: vec![Verdict::Approve, Verdict::Reject, Verdict::Comment],
            review_whole: true,
        }
    }

    fn whoami(&self, who: &Identity) -> Result<Person> {
        let user = self.api(who)?.get("/user")?;
        Ok(Person {
            me: true,
            ..person(Some(&user), who)
        })
    }

    fn reach(&self, who: &Identity, binding: Option<&Binding>) -> Result<Vec<Reach>> {
        let api = self.api(who)?;
        let answer = api.answer("/user")?;
        let user = answer.json()?;
        let mut rows = vec![Reach {
            label: format!("Signed in as {}", text(&user, "/login")),
            ok: true,
            note: String::new(),
            link: None,
        }];
        let kind = TokenKind::of(who);
        let Some(binding) = binding.filter(|binding| !binding.container.as_str().is_empty()) else {
            // A GitHub App has permissions and no scopes, and GitHub can still send the header.
            if kind == TokenKind::App {
                rows.extend(match installations(&api) {
                    Ok(held) => private_rows(&api, &held),
                    Err(refused) => vec![tried(PRIVATE, Some(refused))],
                });
            } else if let Some(scopes) = answer.headers.get("x-oauth-scopes") {
                // Only a classic token and an OAuth App say their scopes. A fine-grained token has
                // no such header, and is tried on a repository later.
                let repo = scopes.split(',').any(|scope| scope.trim() == "repo");
                let hides = repo && kind == TokenKind::OauthApp;
                rows.push(Reach {
                    label: "Issues, pull requests and contents".into(),
                    ok: repo,
                    note: match (repo, hides) {
                        (false, _) => {
                            "The token has no `repo` scope, so it reaches public repositories only."
                                .into()
                        }
                        (true, true) => ORG_HIDES.into(),
                        (true, false) => String::new(),
                    },
                    link: hides.then(|| applications(&api)),
                });
            } else {
                rows.push(tried(
                    "Repositories",
                    api.get("/user/repos?per_page=1").err(),
                ));
            }
            return Ok(rows);
        };
        let repo = repo_path(binding.container.as_str())?;
        let held = match api.get(&repo) {
            Ok(held) => held,
            Err(Refusal::Missing(_)) => {
                rows.push(unread_repo(&api, kind, binding.container.as_str()));
                return Ok(rows);
            }
            Err(refused) => {
                rows.push(tried("Repository", Some(refused)));
                return Ok(rows);
            }
        };
        let issues = if held.get("has_issues").and_then(Value::as_bool) == Some(false) {
            Some(Refusal::Other(
                "Issues are off in this repository.".to_string(),
            ))
        } else {
            api.get(&format!("{repo}/issues?per_page=1")).err()
        };
        rows.push(tried("Issues", issues));
        for (label, path) in [
            ("Pull requests", "pulls?per_page=1"),
            ("Contents", "commits?per_page=1"),
            ("Actions", "actions/runs?per_page=1"),
        ] {
            rows.push(tried(label, api.get(&format!("{repo}/{path}")).err()));
        }
        Ok(rows)
    }

    fn describe(&self, who: &Identity, binding: &Binding) -> Result<Description> {
        let api = self.api(who)?;
        let repo = repo_path(binding.container.as_str())?;
        let held = api.get(&repo)?;
        let mut types = vec![TypeInfo {
            name: ISSUE.into(),
            ..TypeInfo::default()
        }];
        if text(&held, "/owner/type") == "Organization" {
            let owner = text(&held, "/owner/login");
            // A server or an organisation with no issue types answers 404.
            let rows = soft(api.all(&format!("/orgs/{}/issue-types", encode(&owner)), ""))?;
            types.extend(
                rows.unwrap_or_default()
                    .0
                    .iter()
                    .filter(|kind| kind.get("is_enabled").and_then(Value::as_bool) != Some(false))
                    .map(|kind| text(kind, "/name"))
                    .filter(|name| name != ISSUE)
                    .map(|name| TypeInfo {
                        role: role_of(&name),
                        // These three come with every organisation.
                        custom: !matches!(name.as_str(), "Task" | "Bug" | "Feature"),
                        required: Vec::new(),
                        name,
                    }),
            );
        }
        let labels = soft(api.all(&format!("{repo}/labels"), ""))?.unwrap_or_default();
        Ok(Description {
            types,
            states: states(&binding.setup),
            people: self.people(who, binding, "")?,
            cycles: self.milestones(&api, &repo)?,
            labels: labels.0.iter().map(|label| text(label, "/name")).collect(),
            ..Description::default()
        })
    }

    /// `after` is the page and the searches that have one: `2|0,1`.
    fn page(
        &self,
        who: &Identity,
        binding: &Binding,
        query: &ItemQuery,
        after: Option<&str>,
    ) -> Result<ItemPage> {
        // An issue has no custom field, so no issue answers a filter on one.
        if !query.fields.is_empty() {
            return Ok(ItemPage::default());
        }
        let api = self.api(who)?;
        let repo = repo_path(binding.container.as_str())?;
        let searches = searches(&query.whose, who.account.trim());
        let (mut page, mut open) = match after.and_then(|after| after.split_once('|')) {
            Some((page, open)) => (
                page.parse::<u32>().unwrap_or(1),
                open.split(',').filter_map(|at| at.parse().ok()).collect(),
            ),
            None => (1, (0..searches.len()).collect::<Vec<usize>>()),
        };
        if searches.is_empty()
            || states(&binding.setup)
                .iter()
                .all(|one| !wants(&binding.setup, query, one))
        {
            return Ok(ItemPage::default());
        }
        let cycles = self.milestones(&api, &repo)?;
        let current = cycles.iter().find(|one| one.current);
        let base = base_search(binding, query, &cycles);
        // The plain search does not know `OR` and the brackets.
        let advanced = if base.contains(" OR ") {
            "&advanced_search=true"
        } else {
            ""
        };
        let mut found = ItemPage::default();
        let (mut total, mut dropped) = (0, false);
        // A page whose issues are all dropped here is not the end, so a few more are read.
        for _ in 0..5 {
            let mut more = Vec::new();
            for at in std::mem::take(&mut open) {
                let Some(person) = searches.get(at) else {
                    continue;
                };
                let answer = api.get(&format!(
                    "/search/issues?q={}&sort=updated&order=desc&per_page={PAGE}&page={page}{advanced}",
                    encode(&format!("{base}{person}"))
                ));
                let answer = match answer {
                    // A person of another provider who has no account here has no issues here.
                    Err(Refusal::Other(note)) if note.contains("cannot be searched") => continue,
                    answer => answer?,
                };
                let rows = list(&answer, "/items");
                total += number(&answer, "/total_count") as u32;
                for issue in rows {
                    match item(issue, binding, who, current) {
                        Some(item) if keeps(&item, binding, query, &cycles) => {
                            found.items.push(item)
                        }
                        _ => dropped = true,
                    }
                }
                let read = u64::from(page * PAGE);
                if !rows.is_empty() && number(&answer, "/total_count") > read && page < LAST_PAGE {
                    more.push(at);
                }
            }
            page += 1;
            open = more;
            if !found.items.is_empty() || open.is_empty() {
                break;
            }
            total = 0;
        }
        found
            .items
            .sort_by_key(|item| std::cmp::Reverse(item.updated_at));
        if !open.is_empty() {
            let open: Vec<String> = open.iter().map(usize::to_string).collect();
            found.after = Some(format!("{page}|{}", open.join(",")));
        }
        // On a later page some searches are over, so their count is not in the sum.
        found.total = (!dropped && after.is_none()).then_some(total);
        Ok(found)
    }

    fn open(&self, who: &Identity, binding: &Binding, id: &RemoteItemId) -> Result<RemoteItem> {
        let api = self.api(who)?;
        let (repo, at) = locate(binding, id)?;
        let repo_path = repo_path(&repo)?;
        let path = format!("{repo_path}/issues/{at}");
        let issue = here(&api, api.get(&path)?, &path)?;
        let cycles = match issue.get("milestone") {
            Some(milestone) if milestone.is_object() => self.milestones(&api, &repo_path)?,
            _ => Vec::new(),
        };
        let mut item = item(&issue, binding, who, cycles.iter().find(|one| one.current))
            .ok_or_else(not_an_issue)?;
        item.facts.depth = Depth::Full;
        if number(&issue, "/comments") > 0 {
            let (rows, _) = api.all(&format!("{path}/comments"), "")?;
            item.comments = rows.iter().map(comment).collect();
        }
        if item.facts.steps_total > 0 {
            let rows = soft(api.all(&format!("{path}/sub_issues"), ""))?.unwrap_or_default();
            item.facts.steps = rows.0.iter().map(|one| short(one, binding)).collect();
        }
        // Only GraphQL knows the parent and the development links in one request. An older server
        // does not have all three parts, and the issue is still good without them.
        let (owner, name) = repo.split_once('/').unwrap_or_default();
        let asked =
            soft(api.graphql(LINKS, json!({ "owner": owner, "name": name, "number": at })))?;
        if let Some((data, _)) = asked {
            let linked = data.pointer("/repository/issue").unwrap_or(&Value::Null);
            if linked.get("parent").is_some_and(Value::is_object) {
                let parent = short(&linked["parent"], binding);
                item.parent = Some(parent.id.clone());
                item.facts.parent = Some(parent);
            }
            let pulls = list(linked, "/closedByPullRequestsReferences/nodes")
                .iter()
                .map(|pull| ItemLink::Pull {
                    repo: text(pull, "/repository/nameWithOwner"),
                    number: number(pull, "/number"),
                });
            let branches = list(linked, "/linkedBranches/nodes")
                .iter()
                .filter(|branch| branch.get("ref").is_some_and(Value::is_object))
                .map(|branch| ItemLink::Branch {
                    repo: text(branch, "/ref/repository/nameWithOwner"),
                    name: text(branch, "/ref/name"),
                });
            item.facts.links = pulls.chain(branches).collect();
        }
        Ok(item)
    }

    fn find(&self, who: &Identity, binding: &Binding, text: &str) -> Option<RemoteItemId> {
        let text = text.trim();
        let digits = |text: &str| {
            let all = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
            all.then(|| RemoteItemId::new(text))
        };
        let ours = |repo: &str| repo.eq_ignore_ascii_case(binding.container.as_str());
        if let Some((_, address)) = text.split_once("://") {
            let web = self.api(who).ok()?.web;
            let (_, host) = web.split_once("://")?;
            let rest = address
                .get(..host.len())
                .filter(|start| start.eq_ignore_ascii_case(host))
                .and_then(|_| address[host.len()..].strip_prefix('/'))?;
            let rest = rest.split(['?', '#']).next()?.trim_end_matches('/');
            let (repo, at) = rest.split_once("/issues/")?;
            return digits(at).filter(|_| ours(repo));
        }
        match text.split_once('#') {
            Some((repo, at)) => digits(at).filter(|_| repo.is_empty() || ours(repo)),
            None => digits(text),
        }
    }

    fn people(&self, who: &Identity, binding: &Binding, text: &str) -> Result<Vec<Person>> {
        let repo = repo_path(binding.container.as_str())?;
        let typed = text.trim().to_lowercase();
        let rows = soft(self.api(who)?.all(&format!("{repo}/assignees"), ""))?.unwrap_or_default();
        Ok(rows
            .0
            .iter()
            .map(|one| person(Some(one), who))
            .filter(|one| one.name.to_lowercase().contains(&typed))
            .collect())
    }

    fn write(
        &self,
        who: &Identity,
        binding: &Binding,
        id: &RemoteItemId,
        write: &ItemWrite,
        expect: &Revision,
    ) -> Result<RemoteItem> {
        let api = self.api(who)?;
        let path = issue_path(binding, id)?;
        match write {
            ItemWrite::State(state) => {
                let issue = self.unchanged(&api, &path, expect)?;
                let body = state_body(&binding.setup, state, &labels_of(&issue))?;
                self.patch(&api, &path, &issue, &body)?;
            }
            ItemWrite::Assign(people) => {
                let issue = self.unchanged(&api, &path, expect)?;
                self.patch(&api, &path, &issue, &json!({ "assignees": people }))?;
            }
            ItemWrite::AssignMe => {
                self.unchanged(&api, &path, expect)?;
                let body = json!({ "assignees": [who.account.trim()] });
                let issue = api.send("POST", &format!("{path}/assignees"), &body)?;
                taken(&issue, &body)?;
            }
            ItemWrite::Title(title) => {
                let issue = self.unchanged(&api, &path, expect)?;
                self.patch(&api, &path, &issue, &json!({ "title": title }))?;
            }
            ItemWrite::Body(text) => {
                let issue = self.unchanged(&api, &path, expect)?;
                self.patch(&api, &path, &issue, &json!({ "body": text }))?;
            }
            ItemWrite::Labels(labels) => {
                let issue = self.unchanged(&api, &path, expect)?;
                self.patch(&api, &path, &issue, &json!({ "labels": labels }))?;
            }
            ItemWrite::Comment(text) => {
                self.comment(who, binding, id, text)?;
            }
            ItemWrite::Step { step, done } => {
                self.unchanged(&api, &path, expect)?;
                let step = self.step(&api, binding, &path, &step.id)?;
                let state = if *done { CLOSED } else { OPEN };
                let body = state_body(&binding.setup, state, &labels_of(&step))?;
                let path = format!(
                    "{}/issues/{}",
                    repo_path(binding.container.as_str())?,
                    number(&step, "/number")
                );
                self.patch(&api, &path, &step, &body)?;
            }
            ItemWrite::CreateStep { title } => {
                self.unchanged(&api, &path, expect)
                    .and_then(|_| self.has_steps(&api, &path))
                    .map_err(unsent)?;
                let (repo, _) = locate(binding, id)?;
                let made = api.send(
                    "POST",
                    &format!("{}/issues", repo_path(&repo)?),
                    &json!({ "title": title }),
                )?;
                self.sub_issue(&api, &path, &made)?;
            }
            ItemWrite::LinkPull { repo, number } => {
                forge::link(&api, binding, id, repo, *number)?;
            }
            ItemWrite::Field { .. } => return Err(Refusal::Absent.into()),
        }
        TaskProvider::open(self, who, binding, id).map_err(unread)
    }

    fn make(&self, who: &Identity, binding: &Binding, new: &NewItem) -> Result<RemoteItem> {
        let api = self.api(who)?;
        let repo = repo_path(binding.container.as_str())?;
        let mut body = json!({ "title": new.title, "body": new.body });
        let kind = new.kind.as_ref().or(binding.setup.new_type.as_ref());
        if let Some(kind) = kind.filter(|kind| *kind != ISSUE) {
            body["type"] = json!(kind);
        }
        if new.assign_me {
            body["assignees"] = json!([who.account.trim()]);
        }
        let parent = new
            .parent
            .as_ref()
            .map(|parent| issue_path(binding, parent))
            .transpose()?;
        if let Some(path) = &parent {
            self.has_steps(&api, path).map_err(unsent)?;
        }
        let made = api.send("POST", &format!("{repo}/issues"), &body)?;
        // From here on the issue exists. Nothing after this can lose it.
        let mut made_item = item(&made, binding, who, None).ok_or_else(not_an_issue)?;
        if let Some(path) = &parent {
            match self.sub_issue(&api, path, &made) {
                Ok(()) => made_item.parent = new.parent.clone(),
                Err(refused) => tracing::warn!("{refused}"),
            }
        }
        match TaskProvider::open(self, who, binding, &made_item.id) {
            Ok(mut read) => {
                // An older server does not say the parent.
                read.parent = read.parent.or(made_item.parent);
                Ok(read)
            }
            Err(error) => {
                tracing::warn!("a new issue was not read again: {error:#}");
                Ok(made_item)
            }
        }
    }

    fn forge(&self) -> Option<&dyn Forge> {
        Some(self)
    }
}

/// The issue, when it is the one of the path. An answer from another repository can be outside the
/// binding.
fn here(api: &Api, issue: Value, path: &str) -> Result<Value, Refusal> {
    let url = text(&issue, "/url");
    let asked = path.strip_prefix("/repos/").unwrap_or(path);
    match url.split_once("/repos/") {
        Some((_, found)) if !found.eq_ignore_ascii_case(asked) => Err(api.moved(path)),
        _ => Ok(issue),
    }
}

fn not_an_issue() -> Refusal {
    Refusal::Missing("This number is a pull request, and not an issue.".into())
}

const LINKS: &str = "query($owner: String!, $name: String!, $number: Int!) { \
    repository(owner: $owner, name: $name) { issue(number: $number) { \
    parent { number title url state stateReason repository { nameWithOwner } } \
    closedByPullRequestsReferences(first: 20, includeClosedPrs: true) { nodes { number \
    repository { nameWithOwner } } } \
    linkedBranches(first: 20) { nodes { ref { name repository { nameWithOwner } } } } } } }";

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_proto::ids::ConnectionId;
    use kubiq_proto::providers::StateLabel;

    fn binding() -> Binding {
        let mut binding = Binding::new(
            ID,
            ConnectionId::generate(),
            RemoteContainerId::new("acme/shop"),
        );
        binding.setup.state_labels = vec![
            StateLabel {
                label: "status: doing".into(),
                category: Category::Active,
            },
            StateLabel {
                label: "status: review".into(),
                category: Category::Review,
            },
        ];
        binding
    }

    fn who(instance: Option<&str>) -> Identity {
        Identity {
            account: "ada".into(),
            instance: instance.map(str::to_string),
            ..nobody()
        }
    }

    #[test]
    fn the_searches_of_several_people_never_overlap() {
        let bob = Whose::Person {
            id: "bob".into(),
            name: "Bob".into(),
        };
        assert_eq!(
            searches(&[Whose::Me, bob, Whose::Unassigned], "ada"),
            [
                " assignee:ada",
                " assignee:bob -assignee:ada",
                " no:assignee"
            ]
        );
        assert_eq!(searches(&[], "ada"), [""]);
        assert_eq!(searches(&[Whose::Me, Whose::Everyone], "ada"), [""]);
        // A person of another provider who can have no account here is nobody, and not everybody.
        let far = Whose::Person {
            id: "chen@contoso.com".into(),
            name: "Chen Li".into(),
        };
        assert!(searches(&[far], "ada").is_empty());
    }

    #[test]
    fn a_typed_word_is_never_a_qualifier() {
        assert_eq!(
            title_words("retry repo:evil/x OR \"a"),
            " retry \"repo:evil/x\" \"OR\" \" a\" in:title"
        );
    }

    #[test]
    fn a_state_label_replaces_the_other_one_and_closing_takes_it_off() {
        let setup = binding().setup;
        let labels = vec!["bug".to_string(), "Status: Doing".to_string()];
        assert_eq!(
            state_body(&setup, "label:status: review", &labels).unwrap(),
            json!({ "state": "open", "labels": ["bug", "status: review"] })
        );
        assert_eq!(
            state_body(&setup, NOT_PLANNED, &labels).unwrap(),
            json!({ "state": "closed", "state_reason": "not_planned", "labels": ["bug"] })
        );
        assert_eq!(
            state_body(&setup, CLOSED, &["bug".to_string()]).unwrap(),
            json!({ "state": "closed", "state_reason": "completed" })
        );
        assert!(state_body(&setup, "label:unknown", &labels).is_err());
    }

    #[test]
    fn a_typed_key_names_an_issue_of_this_repository_only() {
        let github = Github::new();
        let find = |text: &str| {
            github
                .find(&who(None), &binding(), text)
                .map(|id| id.to_string())
        };
        for text in [
            "88",
            "#88",
            "Acme/Shop#88",
            "https://github.com/acme/shop/issues/88#issuecomment-1",
        ] {
            assert_eq!(find(text).as_deref(), Some("88"), "{text}");
        }
        for text in [
            "acme/other#88",
            "https://github.com/acme/other/issues/88",
            "https://github.com/acme/shop/pull/88",
            "https://github.com.evil.example/acme/shop/issues/88",
            "88x",
            "",
        ] {
            assert_eq!(find(text), None, "{text}");
        }
        let server = who(Some("https://git.example.com/"));
        let typed = "https://git.example.com/acme/shop/issues/7";
        assert_eq!(
            github.find(&server, &binding(), typed),
            Some(RemoteItemId::new("7"))
        );
    }

    #[test]
    fn the_current_milestone_is_the_one_that_is_due_next() {
        let rows = [
            json!({ "number": 1, "title": "old", "due_on": "2026-01-01T00:00:00Z" }),
            json!({ "number": 2, "title": "far", "due_on": "2027-06-01T00:00:00Z" }),
            json!({ "number": 3, "title": "next", "due_on": "2026-12-31T00:00:00Z" }),
            json!({ "number": 4, "title": "some day", "due_on": null }),
        ];
        let cycles = cycles(&rows, "2026-12-22".parse().unwrap());
        let current: Vec<_> = cycles.iter().filter(|one| one.current).collect();
        assert_eq!(current.len(), 1);
        assert_eq!(current[0].name, "next");
        assert!(
            super::cycles(&rows[3..], "2026-12-22".parse().unwrap())
                .iter()
                .all(|one| !one.current)
        );
    }
}
