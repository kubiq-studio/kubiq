//! Pull requests at GitHub.
//!
//! REST answers the pull request, its files, its checks and the merge. Only GraphQL knows whether
//! a thread is resolved, and only it resolves one and turns on the automatic merge.
//!
//! A review is one request: its line comments, its text and its verdict arrive together or not at
//! all. A reply to a thread cannot be in that request, so the replies go after it, one by one.

use anyhow::Result;
use kubiq_proto::providers::{
    Anchor, ChangedFile, Check, CheckState, DraftAt, DraftEntry, ItemShort, NewPull, PullDetail,
    PullRef, PullRow, PullState, PullWrite, Refusal, Reviewer, Side, Strategy, Thread,
    ThreadComment, Verdict,
};
use kubiq_proto::tasksrc::RemoteItemId;
use serde_json::{Value, json};

use super::super::wire::{encode, remote_parts};
use super::super::{Binding, Identity, forge::Forge};
use super::api::{Api, soft};
use super::{Github, list, locate, number, person, repo_path, short, text, when};

/// What stands before the id of a check, because a check run and a status are two things.
const RUN: &str = "run:";
const STATUS: &str = "status:";
/// The id of a thread that is a comment on the conversation. GitHub has no reply to one.
const TALK: &str = "talk:";

/// `/repos/owner/name` of a repository of this binding. The token can reach others, and a pull
/// request of another repository is not this provider's.
fn ours(binding: &Binding, repo: &str) -> Result<String, Refusal> {
    if repo.is_empty() || repo.eq_ignore_ascii_case(binding.container.as_str()) {
        repo_path(binding.container.as_str())
    } else {
        Err(Refusal::Missing(format!(
            "{repo} is not a repository of this project provider."
        )))
    }
}

fn flag(value: &Value, path: &str) -> bool {
    value.pointer(path).and_then(Value::as_bool) == Some(true)
}

/// The head branch. A branch of a fork has its owner before it, as GitHub shows it.
fn source(pull: &Value) -> String {
    let branch = text(pull, "/head/ref");
    let ours = pull
        .pointer("/head/repo/full_name")
        .and_then(Value::as_str)
        .is_some_and(|head| head.eq_ignore_ascii_case(&text(pull, "/base/repo/full_name")));
    if ours {
        return branch;
    }
    // A fork that is deleted has no repository, and its label still names the owner.
    match text(pull, "/head/label") {
        label if label.contains(':') => label,
        _ => format!("{}:{branch}", text(pull, "/head/user/login")),
    }
}

fn row(pull: &Value, binding: &Binding, who: &Identity) -> PullRow {
    let at = number(pull, "/number");
    let repo = binding.container.to_string();
    PullRow {
        repo_name: repo.split_once('/').map_or("", |(_, name)| name).into(),
        repo,
        number: at,
        key: format!("#{at}"),
        url: text(pull, "/html_url"),
        title: text(pull, "/title"),
        author: person(pull.get("user"), who),
        draft: flag(pull, "/draft"),
        state: match text(pull, "/state").as_str() {
            "open" => PullState::Open,
            _ if pull.get("merged_at").is_some_and(|at| !at.is_null()) => PullState::Merged,
            _ => PullState::Closed,
        },
        source: source(pull),
        target: text(pull, "/base/ref"),
        checks: None,
        open_threads: None,
        // GitHub takes a person off this list when the review arrives.
        reviewers: list(pull, "/requested_reviewers")
            .iter()
            .map(|one| Reviewer {
                person: person(Some(one), who),
                ..Reviewer::default()
            })
            .collect(),
        updated_at: when(pull, "/updated_at"),
    }
}

/// Add the verdict of each person to the reviewers. The last review that has one counts. A person
/// who is asked again is in the list already, with no verdict.
fn add_verdicts(row: &mut PullRow, reviews: &[Value], who: &Identity) {
    let mut voted: Vec<Reviewer> = Vec::new();
    for review in reviews {
        let verdict = match text(review, "/state").as_str() {
            "APPROVED" => Some(Verdict::Approve),
            "CHANGES_REQUESTED" => Some(Verdict::Reject),
            "DISMISSED" => None,
            _ => continue,
        };
        let person = person(review.get("user"), who);
        voted.retain(|held| held.person.id != person.id);
        voted.push(Reviewer {
            person,
            verdict,
            required: false,
        });
    }
    voted.retain(|one| {
        one.verdict.is_some()
            && !row
                .reviewers
                .iter()
                .any(|held| held.person.id == one.person.id)
    });
    row.reviewers.extend(voted);
}

fn check_run(run: &Value) -> Check {
    let done = text(run, "/status") == "completed";
    let state = match text(run, "/conclusion").as_str() {
        _ if !done => CheckState::Running,
        "success" | "neutral" => CheckState::Passed,
        "skipped" => CheckState::Skipped,
        _ => CheckState::Failed,
    };
    Check {
        id: format!("{RUN}{}", number(run, "/id")),
        name: text(run, "/name"),
        state,
        required: false,
        url: Some(text(run, "/details_url"))
            .filter(|url| !url.is_empty())
            .unwrap_or_else(|| text(run, "/html_url")),
        note: text(run, "/output/title"),
        // Only the application that made a run can start it again. For GitHub Actions the run is a
        // job with the same id, and the job has a request of its own.
        rerun: done && text(run, "/app/slug") == "github-actions",
    }
}

fn status(value: &Value) -> Check {
    let name = text(value, "/context");
    Check {
        id: format!("{STATUS}{name}"),
        name,
        state: match text(value, "/state").as_str() {
            "success" => CheckState::Passed,
            "pending" => CheckState::Running,
            _ => CheckState::Failed,
        },
        required: false,
        url: text(value, "/target_url"),
        note: text(value, "/description"),
        rerun: false,
    }
}

fn thread(value: &Value, who: &Identity) -> Thread {
    let line = number(value, "/line") as u32;
    let resolved = flag(value, "/isResolved");
    Thread {
        id: text(value, "/id"),
        // GitHub answers no line for a comment on a line that is gone.
        at: (line > 0).then(|| Anchor {
            path: text(value, "/path"),
            side: match text(value, "/diffSide").as_str() {
                "LEFT" => Side::Old,
                _ => Side::New,
            },
            line,
        }),
        resolved,
        resolvable: flag(
            value,
            if resolved {
                "/viewerCanUnresolve"
            } else {
                "/viewerCanResolve"
            },
        ),
        url: text(value, "/comments/nodes/0/url"),
        comments: list(value, "/comments/nodes")
            .iter()
            .map(|one| ThreadComment {
                author: person(one.get("author"), who),
                text: text(one, "/body"),
                created_at: when(one, "/createdAt"),
            })
            .collect(),
    }
}

/// A comment on the pull request itself, or the text of a review.
fn talk(value: &Value, at: &str, who: &Identity) -> Option<Thread> {
    let body = text(value, "/body");
    (!body.trim().is_empty()).then(|| Thread {
        id: format!("{TALK}{}", number(value, "/id")),
        at: None,
        resolved: false,
        resolvable: false,
        url: text(value, "/html_url"),
        comments: vec![ThreadComment {
            author: person(value.get("user"), who),
            text: body,
            created_at: when(value, at),
        }],
    })
}

/// Why GitHub does not merge it now.
fn blocked(pull: &Value, decision: &str) -> Option<String> {
    let why = match text(pull, "/mergeable_state").as_str() {
        _ if text(pull, "/state") != "open" => return None,
        _ if flag(pull, "/draft") => "It is a draft.",
        "dirty" => "It has conflicts with the target branch.",
        "behind" => "The branch does not have the last commits of the target branch.",
        "blocked" => match decision {
            "CHANGES_REQUESTED" => "A reviewer asked for changes.",
            "REVIEW_REQUIRED" => "It needs an approval.",
            _ => "A rule of the target branch is not met.",
        },
        "unknown" => "GitHub is still checking whether it can be merged.",
        // `unstable` is a failed check that is not required.
        _ => return None,
    };
    Some(why.into())
}

/// What the rules of the target branch ask for.
#[derive(Default)]
struct Rules {
    checks: Vec<String>,
    /// `None` is every strategy of the repository.
    methods: Option<Vec<String>>,
}

/// The rules of a branch, from the two places that a token with no administration can read: the
/// branch itself for a classic protection, and the rules for a ruleset. `None` when it reads
/// neither.
fn rules(api: &Api, repo: &str, branch: &str) -> Result<Option<Rules>, Refusal> {
    let branch = encode(branch);
    let classic = soft(api.get(&format!("{repo}/branches/{branch}")))?;
    let set = soft(api.get(&format!("{repo}/rules/branches/{branch}?per_page=100")))?;
    if classic.is_none() && set.is_none() {
        return Ok(None);
    }
    let mut rules = Rules::default();
    let classic = classic.unwrap_or_default();
    rules.checks.extend(
        list(&classic, "/protection/required_status_checks/contexts")
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string),
    );
    for rule in set.as_ref().and_then(Value::as_array).into_iter().flatten() {
        match text(rule, "/type").as_str() {
            "required_status_checks" => rules.checks.extend(
                list(rule, "/parameters/required_status_checks")
                    .iter()
                    .map(|one| text(one, "/context")),
            ),
            "pull_request" => {
                let methods: Vec<String> = list(rule, "/parameters/allowed_merge_methods")
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect();
                if !methods.is_empty() {
                    let held = rules.methods.take();
                    rules.methods = Some(match held {
                        Some(held) => held.into_iter().filter(|m| methods.contains(m)).collect(),
                        None => methods,
                    });
                }
            }
            _ => {}
        }
    }
    Ok(Some(rules))
}

fn method(strategy: Strategy) -> Result<&'static str, Refusal> {
    match strategy {
        Strategy::Merge => Ok("merge"),
        Strategy::Squash => Ok("squash"),
        Strategy::Rebase => Ok("rebase"),
        Strategy::SemiLinear => Err(Refusal::Absent),
    }
}

/// The event of a review.
fn event(verdict: Option<Verdict>) -> Result<&'static str, Refusal> {
    match verdict {
        Some(Verdict::Approve) => Ok("APPROVE"),
        Some(Verdict::Reject) => Ok("REQUEST_CHANGES"),
        Some(Verdict::Comment) | None => Ok("COMMENT"),
        Some(Verdict::ApproveWithNotes | Verdict::Wait) => Err(Refusal::Absent),
    }
}

/// A body that closes the issue on a merge, which is how GitHub links the two. `reference` is
/// `#88`, or `owner/name#88` for an issue of another repository.
fn closing(body: &str, reference: &str) -> String {
    const WORDS: [&str; 9] = [
        "close", "closes", "closed", "fix", "fixes", "fixed", "resolve", "resolves", "resolved",
    ];
    let words: Vec<String> = body.split_whitespace().map(str::to_lowercase).collect();
    let closes = words.windows(2).any(|pair| {
        WORDS.contains(&pair[0].trim_end_matches(':'))
            && pair[1].trim_end_matches(['.', ',', ';', ')']) == reference.to_lowercase()
    });
    match body.trim_end() {
        _ if closes => body.to_string(),
        "" => format!("Closes {reference}"),
        body => format!("{body}\n\nCloses {reference}"),
    }
}

/// How a pull request of `repo` names an item.
fn reference(binding: &Binding, item: &RemoteItemId, repo: &str) -> Result<String, Refusal> {
    let (held, at) = locate(binding, item)?;
    Ok(if held.eq_ignore_ascii_case(repo) {
        format!("#{at}")
    } else {
        format!("{held}#{at}")
    })
}

/// Link a pull request that exists to an issue.
pub fn link(
    api: &Api,
    binding: &Binding,
    item: &RemoteItemId,
    repo: &str,
    at: u64,
) -> Result<(), Refusal> {
    let path = format!("{}/pulls/{at}", ours(binding, repo)?);
    let body = text(&api.get(&path)?, "/body");
    let linked = closing(
        &body,
        &reference(binding, item, binding.container.as_str())?,
    );
    if linked != body {
        api.send("PATCH", &path, &json!({ "body": linked }))?;
    }
    Ok(())
}

const DETAIL: &str = "query($owner: String!, $name: String!, $number: Int!, $after: String) { \
    repository(owner: $owner, name: $name) { \
    mergeCommitAllowed squashMergeAllowed rebaseMergeAllowed \
    pullRequest(number: $number) { reviewDecision \
    closingIssuesReferences(first: 20) { nodes { number title url state stateReason \
    repository { nameWithOwner } } } \
    reviewThreads(first: 100, after: $after) { pageInfo { hasNextPage endCursor } nodes { \
    id isResolved viewerCanResolve viewerCanUnresolve path line diffSide \
    comments(first: 100) { nodes { author { login } body createdAt url } } } } } } }";

const REPLY: &str = "mutation($thread: ID!, $body: String!) { \
    addPullRequestReviewThreadReply(input: {pullRequestReviewThreadId: $thread, body: $body}) \
    { comment { id } } }";
const RESOLVE: &str = "mutation($thread: ID!) { \
    resolveReviewThread(input: {threadId: $thread}) { thread { id } } }";
const UNRESOLVE: &str = "mutation($thread: ID!) { \
    unresolveReviewThread(input: {threadId: $thread}) { thread { id } } }";
const AUTO_ON: &str = "mutation($pull: ID!, $method: PullRequestMergeMethod!, \
    $head: GitObjectID!) { enablePullRequestAutoMerge(input: {pullRequestId: $pull, \
    mergeMethod: $method, expectedHeadOid: $head}) \
    { pullRequest { id } } }";
const AUTO_OFF: &str = "mutation($pull: ID!) { \
    disablePullRequestAutoMerge(input: {pullRequestId: $pull}) { pullRequest { id } } }";

/// What GraphQL knows of one pull request.
#[derive(Default)]
struct Extra {
    decision: String,
    items: Vec<ItemShort>,
    threads: Vec<Thread>,
    strategies: Vec<Strategy>,
    refused: Option<Refusal>,
}

fn extra(api: &Api, binding: &Binding, who: &Identity, at: u64) -> Result<Extra, Refusal> {
    let (owner, name) = binding
        .container
        .as_str()
        .split_once('/')
        .unwrap_or_default();
    let mut extra = Extra::default();
    let mut after = Value::Null;
    loop {
        let asked = api.graphql(
            DETAIL,
            json!({ "owner": owner, "name": name, "number": at, "after": after }),
        );
        let data = match asked {
            Ok((data, refused)) => {
                extra.refused = extra.refused.or(refused);
                data
            }
            Err(refused @ (Refusal::Denied(_) | Refusal::Missing(_) | Refusal::Other(_))) => {
                extra.refused = Some(refused);
                return Ok(extra);
            }
            Err(refused) => return Err(refused),
        };
        let repo = data.get("repository").unwrap_or(&Value::Null);
        let pull = repo.get("pullRequest").unwrap_or(&Value::Null);
        if after.is_null() {
            extra.decision = text(pull, "/reviewDecision");
            extra.items = list(pull, "/closingIssuesReferences/nodes")
                .iter()
                .map(|issue| short(issue, binding))
                .collect();
            for (key, strategy) in [
                ("/mergeCommitAllowed", Strategy::Merge),
                ("/squashMergeAllowed", Strategy::Squash),
                ("/rebaseMergeAllowed", Strategy::Rebase),
            ] {
                if flag(repo, key) {
                    extra.strategies.push(strategy);
                }
            }
        }
        extra.threads.extend(
            list(pull, "/reviewThreads/nodes")
                .iter()
                .map(|one| thread(one, who)),
        );
        if !flag(pull, "/reviewThreads/pageInfo/hasNextPage") {
            return Ok(extra);
        }
        after = json!(text(pull, "/reviewThreads/pageInfo/endCursor"));
    }
}

impl Github {
    fn reply(
        &self,
        api: &Api,
        repo: &str,
        at: u64,
        thread: &str,
        text: &str,
    ) -> Result<(), Refusal> {
        if thread.starts_with(TALK) {
            api.send(
                "POST",
                &format!("{repo}/issues/{at}/comments"),
                &json!({ "body": text }),
            )?;
        } else {
            api.mutate(REPLY, json!({ "thread": thread, "body": text }))?;
        }
        Ok(())
    }

    /// The checks of a commit, and what could not be read of them.
    fn checks(
        &self,
        api: &Api,
        repo: &str,
        head: &str,
        missing: &mut Vec<String>,
    ) -> Result<Vec<Check>, Refusal> {
        let commit = format!("{repo}/commits/{}", encode(head));
        let mut checks = Vec::new();
        match api.all(&format!("{commit}/check-runs"), "check_runs") {
            Ok((runs, _)) => checks.extend(runs.iter().map(check_run)),
            Err(refused @ (Refusal::Denied(_) | Refusal::Missing(_) | Refusal::Other(_))) => {
                missing.push(format!(
                    "GitHub did not give the check runs to this token: {refused}"
                ))
            }
            Err(refused) => return Err(refused),
        }
        match api.all(&format!("{commit}/status"), "statuses") {
            Ok((rows, _)) => checks.extend(rows.iter().map(status)),
            Err(refused @ (Refusal::Denied(_) | Refusal::Missing(_) | Refusal::Other(_))) => {
                missing.push(format!(
                    "GitHub did not give the commit statuses to this token: {refused}"
                ))
            }
            Err(refused) => return Err(refused),
        }
        Ok(checks)
    }
}

impl Forge for Github {
    fn pulls(&self, who: &Identity, binding: &Binding) -> Result<Vec<PullRow>> {
        let repo = ours(binding, "")?;
        let (rows, _) = self.api(who)?.all(
            &format!("{repo}/pulls?state=open&sort=updated&direction=desc"),
            "",
        )?;
        Ok(rows.iter().map(|pull| row(pull, binding, who)).collect())
    }

    fn pulls_of(
        &self,
        who: &Identity,
        binding: &Binding,
        repo: &str,
        branch: &str,
    ) -> Result<Vec<PullRow>> {
        let path = ours(binding, repo)?;
        let owner = binding.container.as_str().split('/').next().unwrap_or("");
        // `head` needs the owner. Without it GitHub ignores the filter and answers everything.
        let head = encode(&format!("{owner}:{branch}"));
        let (rows, _) = self.api(who)?.all(
            &format!("{path}/pulls?state=all&sort=updated&direction=desc&head={head}"),
            "",
        )?;
        let mut rows: Vec<PullRow> = rows.iter().map(|pull| row(pull, binding, who)).collect();
        rows.sort_by_key(|row| row.state != PullState::Open);
        Ok(rows)
    }

    fn pull(&self, who: &Identity, binding: &Binding, at: &PullRef) -> Result<PullDetail> {
        let api = self.api(who)?;
        let repo = ours(binding, &at.repo)?;
        let path = format!("{repo}/pulls/{}", at.number);
        let pull = api.get(&path)?;
        let mut missing = Vec::new();
        let mut row = row(&pull, binding, who);

        let (files, more) = api.all(&format!("{path}/files"), "")?;
        if more {
            missing.push(format!("Only the first {} files are here.", files.len()));
        }
        let reviews = soft(api.all(&format!("{path}/reviews"), ""))?;
        if reviews.is_none() {
            missing.push("GitHub did not give the reviews to this token.".into());
        }
        let reviews = reviews.unwrap_or_default().0;
        add_verdicts(&mut row, &reviews, who);

        let extra = extra(&api, binding, who, at.number)?;
        let mut threads = extra.threads;
        if let Some(refused) = &extra.refused {
            missing.push(format!(
                "GitHub did not give all the threads and links to this token: {refused}"
            ));
        }
        threads.extend(
            reviews
                .iter()
                .filter_map(|review| talk(review, "/submitted_at", who)),
        );
        match soft(api.all(&format!("{repo}/issues/{}/comments", at.number), ""))? {
            Some((rows, _)) => {
                threads.extend(rows.iter().filter_map(|one| talk(one, "/created_at", who)))
            }
            None => missing.push("GitHub did not give the conversation to this token.".into()),
        }

        let head = text(&pull, "/head/sha");
        let mut checks = self.checks(&api, &repo, &head, &mut missing)?;
        let rules = rules(&api, &repo, &row.target)?;
        if rules.is_none() {
            missing.push("GitHub did not say which checks are required.".into());
        }
        let rules = rules.unwrap_or_default();
        for name in &rules.checks {
            let mut reported = false;
            for check in checks.iter_mut().filter(|check| check.name == *name) {
                check.required = true;
                reported = true;
            }
            if !reported && row.state == PullState::Open {
                checks.push(Check {
                    id: format!("{STATUS}{name}"),
                    name: name.clone(),
                    state: CheckState::Running,
                    required: true,
                    note: "Expected, and not reported yet.".into(),
                    ..Check::default()
                });
            }
        }
        checks.sort_by_key(|check| (check.state, !check.required));

        let mut strategies = extra.strategies;
        if strategies.is_empty() {
            strategies = vec![Strategy::Merge, Strategy::Squash, Strategy::Rebase];
            missing.push("GitHub did not say which merge strategies are allowed.".into());
        }
        if let Some(allowed) = &rules.methods {
            strategies.retain(|one| {
                method(*one).is_ok_and(|name| allowed.iter().any(|held| held == name))
            });
        }

        row.checks = checks.iter().map(|check| check.state).min();
        row.open_threads = extra.refused.is_none().then(|| {
            let open = threads.iter().filter(|one| one.resolvable && !one.resolved);
            open.count() as u32
        });
        Ok(PullDetail {
            row,
            body: text(&pull, "/body"),
            head,
            base: text(&pull, "/base/sha"),
            items: extra.items,
            files: files
                .iter()
                .map(|file| ChangedFile {
                    path: text(file, "/filename"),
                    old_path: Some(text(file, "/previous_filename")).filter(|p| !p.is_empty()),
                    additions: number(file, "/additions") as u32,
                    deletions: number(file, "/deletions") as u32,
                    patch: file
                        .get("patch")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    url: text(file, "/blob_url"),
                })
                .collect(),
            threads,
            checks,
            strategies,
            auto_merge: pull.get("auto_merge").is_some_and(Value::is_object),
            blocked: blocked(&pull, &extra.decision),
            missing,
        })
    }

    fn open(&self, who: &Identity, binding: &Binding, new: &NewPull) -> Result<PullRow> {
        let api = self.api(who)?;
        let repo = ours(binding, &new.repo)?;
        let target = match new.target.trim() {
            "" => text(&api.get(&repo)?, "/default_branch"),
            target => target.to_string(),
        };
        let body = match &new.item {
            Some(item) => closing(
                &new.body,
                &reference(binding, item, binding.container.as_str())?,
            ),
            None => new.body.clone(),
        };
        let made = api.send(
            "POST",
            &format!("{repo}/pulls"),
            &json!({
                "title": new.title,
                "head": new.source,
                "base": target,
                "body": body,
                "draft": new.draft,
            }),
        )?;
        Ok(row(&made, binding, who))
    }

    fn write(
        &self,
        who: &Identity,
        binding: &Binding,
        at: &PullRef,
        head: &str,
        write: &PullWrite,
    ) -> Result<()> {
        let api = self.api(who)?;
        let repo = ours(binding, &at.repo)?;
        let path = format!("{repo}/pulls/{}", at.number);
        match write {
            PullWrite::Reply { thread, text } => {
                self.reply(&api, &repo, at.number, thread, text)?;
            }
            PullWrite::Resolve { thread, resolved } => {
                if thread.starts_with(TALK) {
                    return Err(Refusal::Absent.into());
                }
                let change = if *resolved { RESOLVE } else { UNRESOLVE };
                api.mutate(change, json!({ "thread": thread }))?;
            }
            PullWrite::Vote(verdict) => {
                let mut review = json!({ "commit_id": head, "event": event(Some(*verdict))? });
                match verdict {
                    Verdict::Comment => {
                        return Err(Refusal::Other("A comment needs a text.".into()).into());
                    }
                    Verdict::Reject => review["body"] = json!(CHANGES),
                    _ => {}
                }
                api.send("POST", &format!("{path}/reviews"), &review)?;
            }
            PullWrite::Merge { strategy } => {
                let body = json!({ "merge_method": method(*strategy)?, "sha": head });
                api.send("PUT", &format!("{path}/merge"), &body)?;
            }
            PullWrite::AutoMerge { on, strategy } => {
                let method = method(*strategy)?.to_uppercase();
                let pull = text(&api.get(&path)?, "/node_id");
                if *on {
                    api.mutate(
                        AUTO_ON,
                        json!({ "pull": pull, "method": method, "head": head }),
                    )?;
                } else {
                    api.mutate(AUTO_OFF, json!({ "pull": pull }))?;
                }
            }
            PullWrite::Rerun { check } => {
                let job = check.strip_prefix(RUN).ok_or(Refusal::Absent)?;
                api.send(
                    "POST",
                    &format!("{repo}/actions/jobs/{}/rerun", encode(job)),
                    &json!({}),
                )?;
            }
        }
        Ok(())
    }

    fn publish(
        &self,
        who: &Identity,
        binding: &Binding,
        at: &PullRef,
        head: &str,
        entries: &[DraftEntry],
        verdict: Option<Verdict>,
    ) -> Result<Vec<std::result::Result<(), Refusal>>> {
        let api = self.api(who)?;
        let repo = ours(binding, &at.repo)?;
        let mut summary: Vec<&str> = Vec::new();
        let mut comments: Vec<Value> = Vec::new();
        for entry in entries {
            match &entry.at {
                DraftAt::Summary => summary.push(entry.text.trim()),
                DraftAt::Line(anchor) => comments.push(json!({
                    "path": anchor.path,
                    "line": anchor.line,
                    "side": match anchor.side {
                        Side::Old => "LEFT",
                        Side::New => "RIGHT",
                    },
                    "body": entry.text,
                })),
                DraftAt::Thread(_) => {}
            }
        }
        // Replies alone are no review, unless there is a verdict to give.
        let votes = matches!(verdict, Some(Verdict::Approve | Verdict::Reject));
        let event = event(verdict)?;
        if votes || !summary.is_empty() || !comments.is_empty() {
            let mut review = json!({ "commit_id": head, "event": event });
            if !summary.is_empty() {
                review["body"] = json!(summary.join("\n\n"));
            } else if verdict == Some(Verdict::Reject) {
                // GitHub refuses this event with no text. Its schema wants a text for `COMMENT`
                // too, and the server takes that one without it when it has line comments. No text
                // is sent then, because the user wrote none.
                review["body"] = json!(CHANGES);
            }
            if !comments.is_empty() {
                review["comments"] = json!(comments);
            }
            // A refusal here is the refusal of everything: no reply was sent yet.
            api.send(
                "POST",
                &format!("{repo}/pulls/{}/reviews", at.number),
                &review,
            )?;
        }
        Ok(entries
            .iter()
            .map(|entry| match &entry.at {
                DraftAt::Thread(thread) => self.reply(&api, &repo, at.number, thread, &entry.text),
                _ => Ok(()),
            })
            .collect())
    }

    fn head_ref(&self, at: &PullRef) -> String {
        format!("refs/pull/{}/head", at.number)
    }

    fn repo_of(&self, who: &Identity, binding: &Binding, remote: &str) -> Option<String> {
        let (host, path) = remote_parts(remote)?;
        let (web, _) = remote_parts(&format!("{}/x", self.api(who).ok()?.web))?;
        // github.com serves git over the port of HTTPS on a host of its own.
        let same = host == web || (web == "github.com" && host == "ssh.github.com");
        let ours = path.eq_ignore_ascii_case(binding.container.as_str());
        (same && ours).then(|| binding.container.to_string())
    }
}

/// The text of a rejection that has none.
const CHANGES: &str = "Changes requested.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closing_word_is_added_once() {
        assert_eq!(closing("", "#88"), "Closes #88");
        assert_eq!(closing("Text.\n", "#88"), "Text.\n\nCloses #88");
        for body in ["Fixes #88.", "It resolves: #88, and more", "closes #88"] {
            assert_eq!(closing(body, "#88"), body);
        }
        // Another issue, and a mention that closes nothing.
        assert!(closing("Closes #880", "#88").ends_with("Closes #88"));
        assert!(closing("See #88", "#88").ends_with("Closes #88"));
    }

    #[test]
    fn a_check_run_says_its_state_and_whether_it_runs_again() {
        assert_eq!(
            check_run(&json!({ "status": "in_progress", "conclusion": null })).state,
            CheckState::Running
        );
        let failed = check_run(&json!({
            "id": 5, "status": "completed", "conclusion": "timed_out",
            "app": { "slug": "github-actions" }
        }));
        assert_eq!(failed.state, CheckState::Failed);
        assert!(failed.rerun);
        assert_eq!(failed.id, "run:5");
    }
}
