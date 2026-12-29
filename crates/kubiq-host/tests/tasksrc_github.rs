//! GitHub against recorded answers. The script checks the method, the address and the body of
//! every request.

use kubiq_host::tasksrc::forge::Forge;
use kubiq_host::tasksrc::github::{self, CLOSED, Github};
use kubiq_host::tasksrc::scenario::{ReviewCase, Scenario, Script, entry, run};
use kubiq_host::tasksrc::wire::encode;
use kubiq_host::tasksrc::{Binding, Halfway, Identity, TaskProvider, Unsent, refusal};
use kubiq_proto::connectors::ProviderId;
use kubiq_proto::ids::ConnectionId;
use kubiq_proto::providers::{
    Anchor, Category, CheckState, DraftAt, ItemLink, ItemQuery, ItemWrite, NewItem, NewPull,
    PullRef, PullState, PullWrite, Reach, Refusal, Role, Side, StateLabel, Strategy, Verdict,
    Whose,
};
use kubiq_proto::tasksrc::{RemoteContainerId, RemoteItemId, Revision};
use serde_json::{Value, json};
use std::sync::Arc;

const TOKEN: &str = "ghp_secret";
const WAS: &str = "2026-12-20T10:00:00Z";
const IS: &str = "2026-12-22T09:00:00Z";

fn script() -> Script {
    Script::new("https://api.github.com", "Bearer ghp_secret")
}

fn provider(script: &Script) -> Github {
    Github::with_wire(Arc::new(script.clone()))
}

fn who() -> Identity {
    Identity {
        provider: ProviderId::Github,
        instance: None,
        account: "ada".into(),
        token: Some(TOKEN.into()),
        pin: None,
    }
}

fn binding() -> Binding {
    let mut binding = Binding::new(
        github::ID,
        ConnectionId::generate(),
        RemoteContainerId::new("acme/shop"),
    );
    binding.setup.forge = true;
    binding.setup.state_labels = vec![StateLabel {
        label: "status: doing".into(),
        category: Category::Active,
    }];
    binding
}

fn issue(number: u64, title: &str, labels: &[&str], people: &[&str], updated: &str) -> Value {
    json!({
        "id": 9000 + number,
        "number": number,
        "url": format!("https://api.github.com/repos/acme/shop/issues/{number}"),
        "repository_url": "https://api.github.com/repos/acme/shop",
        "html_url": format!("https://github.com/acme/shop/issues/{number}"),
        "title": title,
        "body": "It fails.",
        "state": "open",
        "state_reason": null,
        "locked": false,
        "user": { "login": "grace" },
        "labels": labels.iter().map(|name| json!({ "name": name })).collect::<Vec<_>>(),
        "assignees": people.iter().map(|login| json!({ "login": login })).collect::<Vec<_>>(),
        "milestone": null,
        "comments": 0,
        "type": { "name": "Bug" },
        "sub_issues_summary": { "total": 0, "completed": 0, "percent_completed": 0 },
        "created_at": "2026-12-01T10:00:00Z",
        "updated_at": updated
    })
}

fn with(mut value: Value, key: &str, field: Value) -> Value {
    value[key] = field;
    value
}

fn found(items: Vec<Value>) -> Value {
    json!({ "total_count": items.len(), "incomplete_results": false, "items": items })
}

fn search(query: &str, page: u32) -> String {
    format!(
        "/search/issues?q={}&sort=updated&order=desc&per_page=50&page={page}",
        encode(query)
    )
}

/// What a server without sub-issues answers with a 404.
const STEPS: &str = "/repos/acme/shop/issues/88/sub_issues?per_page=1";
const MILESTONES: &str = "/repos/acme/shop/milestones?state=open&per_page=100";

/// The GraphQL query for the links of an issue. A test compares its variables and its answer, and
/// takes the text from the request that is written here once.
fn links(number: u64) -> Value {
    json!({
        "query": "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { issue(number: $number) { parent { number title url state stateReason repository { nameWithOwner } } closedByPullRequestsReferences(first: 20, includeClosedPrs: true) { nodes { number repository { nameWithOwner } } } linkedBranches(first: 20) { nodes { ref { name repository { nameWithOwner } } } } } } }",
        "variables": { "owner": "acme", "name": "shop", "number": number }
    })
}

fn no_links() -> Value {
    json!({ "data": { "repository": { "issue": {
        "parent": null,
        "closedByPullRequestsReferences": { "nodes": [] },
        "linkedBranches": { "nodes": [] }
    } } } })
}

fn detail(number: u64, after: Value) -> Value {
    json!({
        "query": "query($owner: String!, $name: String!, $number: Int!, $after: String) { repository(owner: $owner, name: $name) { mergeCommitAllowed squashMergeAllowed rebaseMergeAllowed pullRequest(number: $number) { reviewDecision closingIssuesReferences(first: 20) { nodes { number title url state stateReason repository { nameWithOwner } } } reviewThreads(first: 100, after: $after) { pageInfo { hasNextPage endCursor } nodes { id isResolved viewerCanResolve viewerCanUnresolve path line diffSide comments(first: 100) { nodes { author { login } body createdAt url } } } } } } }",
        "variables": { "owner": "acme", "name": "shop", "number": number, "after": after }
    })
}

fn reply(thread: &str, body: &str) -> Value {
    json!({
        "query": "mutation($thread: ID!, $body: String!) { addPullRequestReviewThreadReply(input: {pullRequestReviewThreadId: $thread, body: $body}) { comment { id } } }",
        "variables": { "thread": thread, "body": body }
    })
}

fn pull(number: u64) -> Value {
    json!({
        "node_id": "PR_1",
        "number": number,
        "html_url": format!("https://github.com/acme/shop/pull/{number}"),
        "title": "Retry a failed payment",
        "body": "Closes #88",
        "state": "open",
        "draft": false,
        "merged_at": null,
        "mergeable_state": "blocked",
        "auto_merge": null,
        "user": { "login": "grace" },
        "requested_reviewers": [{ "login": "ada" }],
        "head": { "ref": "feature/88-retry", "sha": "h1", "repo": { "full_name": "acme/shop" } },
        "base": { "ref": "main", "sha": "b1", "repo": { "full_name": "acme/shop" } },
        "updated_at": IS
    })
}

/// Everything that one read of pull request 91 asks.
fn script_pull(script: &Script) {
    script
        .get("/repos/acme/shop/pulls/91", pull(91))
        .get(
            "/repos/acme/shop/pulls/91/files?per_page=100",
            json!([
                { "filename": "src/pay.rs", "status": "modified", "additions": 1, "deletions": 1,
                  "patch": "@@ -10,2 +10,2 @@\n fn pay() {\n-    once();\n+    twice();",
                  "blob_url": "https://github.com/acme/shop/blob/h1/src/pay.rs" },
                { "filename": "logo.png", "previous_filename": "old.png", "status": "renamed",
                  "additions": 0, "deletions": 0, "blob_url": "" }
            ]),
        )
        .get(
            "/repos/acme/shop/pulls/91/reviews?per_page=100",
            json!([
                { "id": 1, "user": { "login": "chen" }, "state": "CHANGES_REQUESTED",
                  "body": "Not yet.", "submitted_at": WAS },
                { "id": 2, "user": { "login": "chen" }, "state": "COMMENTED", "body": "",
                  "submitted_at": WAS },
                { "id": 3, "user": { "login": "chen" }, "state": "APPROVED", "body": "",
                  "submitted_at": IS }
            ]),
        )
        .on(
            "POST",
            "/graphql",
            detail(91, Value::Null),
            json!({ "data": { "repository": {
                "mergeCommitAllowed": true, "squashMergeAllowed": true, "rebaseMergeAllowed": false,
                "pullRequest": {
                    "reviewDecision": "REVIEW_REQUIRED",
                    "closingIssuesReferences": { "nodes": [{
                        "number": 88, "title": "Retry", "state": "OPEN", "stateReason": null,
                        "url": "https://github.com/acme/shop/issues/88",
                        "repository": { "nameWithOwner": "acme/shop" } }] },
                    "reviewThreads": {
                        "pageInfo": { "hasNextPage": true, "endCursor": "c1" },
                        "nodes": [{
                            "id": "T1", "isResolved": false, "viewerCanResolve": true,
                            "viewerCanUnresolve": false, "path": "src/pay.rs", "line": 11,
                            "diffSide": "LEFT",
                            "comments": { "nodes": [{ "author": { "login": "chen" }, "body": "Why?",
                                "createdAt": WAS, "url": "https://github.com/x" }] } }] } } } } }),
        )
        .on(
            "POST",
            "/graphql",
            detail(91, json!("c1")),
            json!({ "data": { "repository": { "pullRequest": { "reviewThreads": {
                "pageInfo": { "hasNextPage": false, "endCursor": null },
                "nodes": [{ "id": "T2", "isResolved": true, "viewerCanResolve": false,
                    "viewerCanUnresolve": true, "path": "src/pay.rs", "line": null,
                    "diffSide": "RIGHT", "comments": { "nodes": [] } }] } } } } }),
        )
        .get(
            "/repos/acme/shop/issues/91/comments?per_page=100",
            json!([{ "id": 7, "user": { "login": "ada" }, "body": "Nice.", "created_at": IS,
                     "html_url": "https://github.com/c7" }]),
        )
        .get(
            "/repos/acme/shop/commits/h1/check-runs?per_page=100",
            json!({ "total_count": 1, "check_runs": [
                { "id": 55, "name": "test", "status": "completed", "conclusion": "failure",
                  "details_url": "https://github.com/run/55", "output": { "title": "2 failed" },
                  "app": { "slug": "github-actions" } }] }),
        )
        .get(
            "/repos/acme/shop/commits/h1/status?per_page=100",
            json!({ "state": "success", "statuses": [
                { "context": "ci/lint", "state": "success", "description": "ok", "target_url": "" }] }),
        )
        .get(
            "/repos/acme/shop/branches/main",
            json!({ "name": "main", "protected": true, "protection": {
                "required_status_checks": { "contexts": ["test"] } } }),
        )
        .get(
            "/repos/acme/shop/rules/branches/main?per_page=100",
            json!([{ "type": "required_status_checks", "parameters": {
                "required_status_checks": [{ "context": "deploy" }] } },
                { "type": "pull_request", "parameters": {
                  "allowed_merge_methods": ["squash"] } }]),
        );
}

fn at(number: u64, binding: &Binding) -> PullRef {
    PullRef {
        provider: binding.id,
        repo: "acme/shop".into(),
        number,
    }
}

/// A read of issue 88, which has one comment and one sub-issue when they are given.
fn script_open(script: &Script, issue: Value, comments: Option<Value>, steps: Option<Value>) {
    let mut issue = issue;
    if comments.is_some() {
        issue["comments"] = json!(1);
    }
    if steps.is_some() {
        issue["sub_issues_summary"] = json!({ "total": 1, "completed": 0 });
    }
    script.get("/repos/acme/shop/issues/88", issue);
    if let Some(rows) = comments {
        script.get("/repos/acme/shop/issues/88/comments?per_page=100", rows);
    }
    if let Some(rows) = steps {
        script.get("/repos/acme/shop/issues/88/sub_issues?per_page=100", rows);
    }
    script.on("POST", "/graphql", links(88), no_links());
}

#[test]
fn github_passes_the_scenario() {
    let script = script();
    let binding = binding();
    let was = issue(88, "Retry", &["bug"], &["ada"], WAS);
    let is = issue(88, "Retry", &["bug", "status: doing"], &["ada"], IS);
    let free = issue(90, "Free", &[], &[], WAS);

    // The list.
    script.get(MILESTONES, json!([])).get(
        &search("repo:acme/shop is:issue", 1),
        found(vec![was.clone(), free.clone()]),
    );
    // Me and unassigned, not closed.
    script
        .get(MILESTONES, json!([]))
        .get(
            &search("repo:acme/shop is:issue is:open assignee:ada", 1),
            found(vec![was.clone()]),
        )
        .get(
            &search("repo:acme/shop is:issue is:open no:assignee", 1),
            found(vec![free]),
        );
    script_open(&script, was.clone(), None, None);
    // The state is a label, in one request with the open state.
    script.get("/repos/acme/shop/issues/88", was).on(
        "PATCH",
        "/repos/acme/shop/issues/88",
        json!({ "state": "open", "labels": ["bug", "status: doing"] }),
        is.clone(),
    );
    script_open(&script, is.clone(), None, None);
    // The conflict: a read, and no write after it.
    script.get("/repos/acme/shop/issues/88", is.clone());
    // The comment.
    let said = json!({ "id": 5, "user": { "login": "ada" }, "body": "Looking.", "created_at": IS });
    script.get("/repos/acme/shop/issues/88", is.clone()).on(
        "POST",
        "/repos/acme/shop/issues/88/comments",
        json!({ "body": "Looking." }),
        said.clone(),
    );
    script_open(&script, is.clone(), Some(json!([said])), None);
    // The step: an issue, and then its place under the parent, by the database id.
    let step = issue(92, "Write a test", &[], &[], IS);
    script
        .get("/repos/acme/shop/issues/88", is.clone())
        .get(STEPS, json!([]))
        .on(
            "POST",
            "/repos/acme/shop/issues",
            json!({ "title": "Write a test" }),
            step.clone(),
        )
        .on(
            "POST",
            "/repos/acme/shop/issues/88/sub_issues",
            json!({ "sub_issue_id": 9092 }),
            is.clone(),
        );
    script_open(&script, is, None, Some(json!([step])));
    // The pull request and the review. The reply goes after the review.
    script_pull(&script);
    script
        .on(
            "POST",
            "/repos/acme/shop/pulls/91/reviews",
            json!({
                "commit_id": "h1",
                "event": "APPROVE",
                "body": "Good, with one question.",
                "comments": [{ "path": "src/pay.rs", "line": 11, "side": "RIGHT", "body": "Why two?" }]
            }),
            json!({ "id": 4 }),
        )
        .on("POST", "/graphql", reply("T1", "Done."), json!({ "data": {} }));

    run(&Scenario {
        provider: &provider(&script),
        who: &who(),
        binding: &binding,
        item: RemoteItemId::new("88"),
        state: "label:status: doing",
        comment: "Looking.",
        step: "Write a test",
        pull: Some(ReviewCase {
            at: at(91, &binding),
            line: Anchor {
                path: "src/pay.rs".into(),
                side: Side::New,
                line: 11,
            },
            thread: "T1".into(),
        }),
    });
    script.done();
}

#[test]
fn a_pull_request_has_its_votes_its_threads_and_its_required_checks() {
    let script = script();
    script_pull(&script);
    let binding = binding();
    let pull = provider(&script)
        .pull(&who(), &binding, &at(91, &binding))
        .expect("a pull request");
    script.done();

    assert!(pull.row.needs_me());
    let chen = &pull.row.reviewers[1];
    assert_eq!(chen.person.name, "chen");
    assert_eq!(chen.verdict, Some(Verdict::Approve));
    assert_eq!(pull.items[0].key.as_deref(), Some("#88"));
    // Two threads on lines, the text of a review, and a comment of the conversation.
    assert_eq!(pull.threads.len(), 4);
    assert_eq!(
        pull.threads[0].at.as_ref().map(|at| at.side),
        Some(Side::Old)
    );
    assert!(pull.threads[1].at.is_none() && pull.threads[1].resolved);
    assert_eq!(pull.row.open_threads, Some(1));
    // `deploy` is required by a ruleset and nothing reported it. `test` is required by the branch.
    let checks: Vec<_> = pull
        .checks
        .iter()
        .map(|check| {
            (
                check.name.as_str(),
                check.state,
                check.required,
                check.rerun,
            )
        })
        .collect();
    assert_eq!(
        checks,
        [
            ("test", CheckState::Failed, true, true),
            ("deploy", CheckState::Running, true, false),
            ("ci/lint", CheckState::Passed, false, false),
        ]
    );
    assert_eq!(pull.row.checks, Some(CheckState::Failed));
    // The repository allows a merge commit, and the rule of the branch does not.
    assert_eq!(pull.strategies, [Strategy::Squash]);
    assert_eq!(pull.blocked.as_deref(), Some("It needs an approval."));
    assert_eq!(pull.files[1].old_path.as_deref(), Some("old.png"));
    assert!(pull.files[1].patch.is_none());
    assert!(pull.missing.is_empty(), "{:?}", pull.missing);
}

/// A part that the token cannot read is one sentence, and the rest is there.
#[test]
fn a_refused_part_of_a_pull_request_does_not_fail_it() {
    let script = script();
    let no = || json!({ "message": "Resource not accessible by personal access token" });
    script
        .get("/repos/acme/shop/pulls/91", pull(91))
        .get("/repos/acme/shop/pulls/91/files?per_page=100", json!([]))
        .get("/repos/acme/shop/pulls/91/reviews?per_page=100", json!([]))
        .on(
            "POST",
            "/graphql",
            detail(91, Value::Null),
            json!({ "data": null, "errors": [{ "type": "FORBIDDEN", "message": "No." }] }),
        )
        .get(
            "/repos/acme/shop/issues/91/comments?per_page=100",
            json!([]),
        )
        .refuse(
            "GET",
            "/repos/acme/shop/commits/h1/check-runs?per_page=100",
            Value::Null,
            403,
            no(),
        )
        .refuse(
            "GET",
            "/repos/acme/shop/commits/h1/status?per_page=100",
            Value::Null,
            403,
            no(),
        )
        .refuse(
            "GET",
            "/repos/acme/shop/branches/main",
            Value::Null,
            404,
            no(),
        )
        .refuse(
            "GET",
            "/repos/acme/shop/rules/branches/main?per_page=100",
            Value::Null,
            403,
            no(),
        );
    let binding = binding();
    let pull = provider(&script)
        .pull(&who(), &binding, &at(91, &binding))
        .expect("the parts that can be read");
    script.done();
    assert_eq!(pull.missing.len(), 5, "{:?}", pull.missing);
    assert_eq!(pull.row.open_threads, None);
    assert_eq!(pull.row.checks, None);
    assert_eq!(pull.strategies.len(), 3);
}

/// A list pages each search on its own, and gives no pull request, no other role and no issue of
/// another repository.
#[test]
fn a_list_pages_and_drops_what_the_search_cannot() {
    let script = script();
    let mut binding = binding();
    binding.setup.types.insert("Epic".into(), Role::Task);
    binding.setup.types.insert("Chore".into(), Role::Hidden);
    binding.setup.query = "label:web OR label:api".into();
    let query = ItemQuery {
        text: "pay".into(),
        whose: Whose::start(),
        categories: vec![Category::Proposed],
        ..ItemQuery::default()
    };
    let due = json!([
        { "number": 1, "title": "Next", "due_on": "2999-01-01T00:00:00Z" },
        { "number": 2, "title": "Later", "due_on": "2999-06-01T00:00:00Z" }
    ]);
    let of = |person: &str| {
        format!(
            "repo:acme/shop is:issue is:open -label:\"status: doing\" -milestone:\"Later\" pay \
             in:title (label:web OR label:api) {person}"
        )
    };
    // Without this the search takes `OR` as a word.
    let search = |query: &str, page| format!("{}&advanced_search=true", search(query, page));
    let planned = |issue: Value, number: u64| {
        with(
            issue,
            "milestone",
            json!({ "number": number, "title": "M", "due_on": null }),
        )
    };
    let rows = vec![
        planned(issue(1, "in it", &[], &["ada"], WAS), 1),
        planned(issue(2, "in a closed milestone", &[], &["ada"], WAS), 9),
        with(
            issue(3, "epic", &[], &["ada"], WAS),
            "type",
            json!({ "name": "Epic" }),
        ),
        with(
            issue(4, "chore", &[], &["ada"], WAS),
            "type",
            json!({ "name": "Chore" }),
        ),
        with(
            issue(5, "pull", &[], &["ada"], WAS),
            "pull_request",
            json!({ "url": "x" }),
        ),
        with(
            issue(6, "elsewhere", &[], &["ada"], WAS),
            "url",
            json!("https://api.github.com/repos/acme/other/issues/6"),
        ),
    ];
    script
        .get(MILESTONES, due.clone())
        .get(
            &search(&of("assignee:ada"), 1),
            with(found(rows), "total_count", json!(51)),
        )
        .get(
            &search(&of("no:assignee"), 1),
            found(vec![issue(7, "free", &[], &[], IS)]),
        )
        .get(MILESTONES, due)
        .get(
            &search(&of("assignee:ada"), 2),
            with(
                found(vec![issue(8, "last", &[], &["ada"], WAS)]),
                "total_count",
                json!(51),
            ),
        );
    let github = provider(&script);
    let keys = |page: &kubiq_host::tasksrc::ItemPage| -> Vec<String> {
        page.items.iter().map(|item| item.id.to_string()).collect()
    };
    let first = github.page(&who(), &binding, &query, None).expect("a page");
    assert_eq!(keys(&first), ["7", "1", "3"]);
    assert!(first.items[1].facts.cycle.as_ref().unwrap().current);
    // Some were dropped here, so the count of GitHub is not the count of the list.
    assert_eq!(first.total, None);
    let last = github
        .page(&who(), &binding, &query, first.after.as_deref())
        .expect("the next page");
    assert_eq!(keys(&last), ["8"]);
    assert_eq!(last.after, None);
    script.done();
}

/// GitHub answers 200 and leaves out what this account cannot set. That is a refusal.
#[test]
fn a_change_that_github_drops_is_refused() {
    let script = script();
    let held = issue(88, "Retry", &[], &[], WAS);
    script.get("/repos/acme/shop/issues/88", held.clone()).on(
        "PATCH",
        "/repos/acme/shop/issues/88",
        json!({ "assignees": ["chen"] }),
        held,
    );
    let error = TaskProvider::write(
        &provider(&script),
        &who(),
        &binding(),
        &RemoteItemId::new("88"),
        &ItemWrite::Assign(vec!["chen".into()]),
        &Revision::new(WAS),
    )
    .expect_err("a refusal");
    script.done();
    assert!(matches!(refusal(&error), Refusal::Other(note) if note.contains("chen")));
}

fn write(script: &Script, write: ItemWrite) -> anyhow::Result<kubiq_proto::tasksrc::RemoteItem> {
    let (id, seen) = (RemoteItemId::new("88"), Revision::new(WAS));
    TaskProvider::write(&provider(script), &who(), &binding(), &id, &write, &seen)
}

/// Somebody took or changed the issue after the user looked at it.
#[test]
fn no_write_goes_on_an_issue_that_changed() {
    for one in [
        ItemWrite::AssignMe,
        ItemWrite::CreateStep { title: "S".into() },
        ItemWrite::Step {
            step: Default::default(),
            done: true,
        },
    ] {
        let script = script();
        script.get(
            "/repos/acme/shop/issues/88",
            issue(88, "Retry", &[], &["chen"], IS),
        );
        let error = write(&script, one).expect_err("a conflict");
        assert!(matches!(refusal(&error), Refusal::Conflict(_)));
        script.done();
    }
}

#[test]
fn a_step_is_a_sub_issue_of_this_issue_in_this_repository() {
    let step = |id: &str| ItemWrite::Step {
        step: kubiq_proto::providers::ItemShort {
            id: RemoteItemId::new(id),
            ..Default::default()
        },
        done: true,
    };
    let held = issue(88, "Retry", &[], &[], WAS);
    let script = script();
    script.get("/repos/acme/shop/issues/88", held.clone());
    let error = write(&script, step("acme/plan#4")).expect_err("elsewhere");
    assert!(matches!(refusal(&error), Refusal::Other(_)));
    script.get("/repos/acme/shop/issues/88", held).get(
        "/repos/acme/shop/issues/88/sub_issues?per_page=100",
        json!([issue(92, "Another", &[], &[], WAS)]),
    );
    let error = write(&script, step("93")).expect_err("no step of this one");
    assert!(matches!(refusal(&error), Refusal::Conflict(_)));
    script.done();
}

/// GitHub ignores a new reason on a closed issue, and still answers 200.
#[test]
fn a_closed_issue_opens_before_it_gets_another_reason() {
    let path = "/repos/acme/shop/issues/88";
    let open = issue(88, "Retry", &[], &[], WAS);
    let closed = |reason: &str| {
        let closed = with(open.clone(), "state", json!("closed"));
        with(closed, "state_reason", json!(reason))
    };
    let not_planned = json!({ "state": "closed", "state_reason": "not_planned" });
    let script = script();
    script
        .get(path, closed("completed"))
        .on("PATCH", path, json!({ "state": "open" }), open.clone())
        .on("PATCH", path, not_planned.clone(), closed("not_planned"));
    script_open(&script, closed("not_planned"), None, None);
    let item = write(&script, ItemWrite::State("not_planned".into())).expect("the new reason");
    assert_eq!(item.lane.as_str(), "not_planned");
    // An answer without the change is no change.
    script
        .get(path, open.clone())
        .on("PATCH", path, not_planned, closed("completed"));
    let error = write(&script, ItemWrite::State("not_planned".into())).expect_err("ignored");
    assert!(matches!(refusal(&error), Refusal::Other(_)));
    script.done();
}

/// The issue was closed, and it is open after the first half.
#[test]
fn a_new_reason_that_stops_halfway_says_that_the_issue_is_open() {
    let path = "/repos/acme/shop/issues/88";
    let open = issue(88, "Retry", &[], &[], WAS);
    let closed = with(
        with(open.clone(), "state", json!("closed")),
        "state_reason",
        json!("completed"),
    );
    let script = script();
    script
        .get(path, closed)
        .on("PATCH", path, json!({ "state": "open" }), open)
        .refuse(
            "PATCH",
            path,
            json!({ "state": "closed", "state_reason": "not_planned" }),
            503,
            json!({ "message": "Busy" }),
        );
    let error = write(&script, ItemWrite::State("not_planned".into())).expect_err("half");
    script.done();
    assert!(error.downcast_ref::<Halfway>().is_some());
    assert!(refusal(&error).to_string().contains("open now"));
}

/// The answer to the first half is lost, so the issue can be open.
#[test]
fn a_new_reason_whose_first_answer_is_lost_is_read_again() {
    let path = "/repos/acme/shop/issues/88";
    let closed = with(
        with(issue(88, "Retry", &[], &[], WAS), "state", json!("closed")),
        "state_reason",
        json!("completed"),
    );
    let script = script();
    script.get(path, closed);
    script.lose("PATCH", path, json!({ "state": "open" }));
    let error = write(&script, ItemWrite::State("not_planned".into())).expect_err("lost");
    script.done();
    assert!(error.downcast_ref::<Halfway>().is_some());
}

/// The repository of the binding does not have it any more, so nothing is written to it.
#[test]
fn an_issue_that_moved_to_another_repository_is_missing() {
    let path = "/repos/acme/shop/issues/88";
    let moved = with(
        issue(5, "Moved", &[], &[], WAS),
        "url",
        json!("https://api.github.com/repos/acme/plan/issues/5"),
    );
    let script = script();
    let here = || json!({ "full_name": "acme/shop" });
    for _ in 0..3 {
        script
            .get(path, moved.clone())
            .get("/repos/acme/shop", here());
    }
    let id = RemoteItemId::new("88");
    let opened = TaskProvider::open(&provider(&script), &who(), &binding(), &id);
    assert!(matches!(
        refusal(&opened.expect_err("moved")),
        Refusal::Missing(_)
    ));
    for one in [
        ItemWrite::Title("New".into()),
        ItemWrite::Comment("Hi".into()),
    ] {
        let error = write(&script, one).expect_err("moved");
        assert!(matches!(refusal(&error), Refusal::Missing(_)));
    }
    script.done();
    // The case of the name is not another repository.
    let mut upper = binding();
    upper.container = kubiq_proto::tasksrc::RemoteContainerId::new("Acme/Shop");
    let mut graph = links(88);
    graph["variables"]["owner"] = json!("Acme");
    graph["variables"]["name"] = json!("Shop");
    let script = self::script();
    script
        .get(
            "/repos/Acme/Shop/issues/88",
            issue(88, "Retry", &[], &[], WAS),
        )
        .on("POST", "/graphql", graph, no_links());
    TaskProvider::open(&provider(&script), &who(), &upper, &id).expect("the issue");
}

/// GitHub sends every request for the old name of a repository to another address. The issues are
/// still there, so no read says that one is gone and none has the new name.
#[test]
fn a_repository_with_a_new_name_is_said_and_loses_no_issue() {
    let gone = || json!({ "message": "Moved Permanently", "url": "https://api.github.com/repositories/7" });
    let renamed = |script: &Script, path: &str, read: &dyn Fn(&Github) -> anyhow::Error| {
        script.refuse("GET", path, Value::Null, 301, gone()).refuse(
            "GET",
            "/repos/acme/shop",
            Value::Null,
            301,
            gone(),
        );
        let why = refusal(&read(&provider(script)));
        assert_eq!(
            why,
            Refusal::Other(
                "The repository has a new name. Choose it again in the settings.".into()
            )
        );
        script.done();
    };
    let one = "/repos/acme/shop/issues/88";
    let id = RemoteItemId::new("88");
    let list = "/repos/acme/shop/issues?state=open&per_page=100";
    renamed(&script(), list, &|github| {
        github.query(&who(), &binding()).expect_err("renamed")
    });
    renamed(&script(), one, &|github| {
        let ids = std::slice::from_ref(&id);
        github.fetch(&who(), &binding(), ids).expect_err("renamed")
    });
    renamed(&script(), one, &|github| {
        TaskProvider::open(github, &who(), &binding(), &id).expect_err("renamed")
    });
    let milestones = "/repos/acme/shop/milestones?state=open&per_page=100";
    renamed(&script(), milestones, &|github| {
        let query = ItemQuery::default();
        let page = github.page(&who(), &binding(), &query, None);
        page.map(|page| page.items).expect_err("renamed")
    });
    // The same when something on the way follows the address.
    let new = with(
        issue(88, "Retry", &[], &[], WAS),
        "url",
        json!("https://api.github.com/repos/acme/store/issues/88"),
    );
    for (path, answer) in [(one, new.clone()), (list, json!([new]))] {
        let script = script();
        script
            .get(path, answer)
            .get("/repos/acme/shop", json!({ "full_name": "acme/store" }));
        let github = provider(&script);
        let read = match path == one {
            true => github.fetch(&who(), &binding(), std::slice::from_ref(&id)),
            false => github.query(&who(), &binding()),
        };
        assert!(matches!(
            refusal(&read.expect_err("renamed")),
            Refusal::Other(why) if why.contains("a new name")
        ));
        script.done();
    }
    // The repository is where it was, and one issue is not.
    let script = script();
    script
        .refuse("GET", one, Value::Null, 301, gone())
        .get("/repos/acme/shop", json!({ "full_name": "Acme/Shop" }));
    let read = provider(&script).fetch(&who(), &binding(), std::slice::from_ref(&id));
    assert!(read.expect("the pass goes on").is_empty());
    script.done();
}

/// A new child whose first read fails can be asked for again. After the request for it, it cannot.
#[test]
fn a_new_step_says_whether_it_was_sent() {
    let path = "/repos/acme/shop/issues/88";
    let step = || ItemWrite::CreateStep { title: "S".into() };
    let unsent = |script: &Script| {
        let error = write(script, step()).expect_err("no answer");
        script.done();
        assert!(matches!(refusal(&error), Refusal::Unreachable(_)));
        error.is::<Unsent>()
    };
    let first = script();
    first.lose("GET", path, Value::Null);
    assert!(unsent(&first));
    let second = script();
    second
        .get(path, issue(88, "Retry", &[], &[], WAS))
        .get(&format!("{path}/sub_issues?per_page=1"), json!([]))
        .lose("POST", "/repos/acme/shop/issues", json!({ "title": "S" }));
    assert!(!unsent(&second));
}

/// A pass reads the issues that have a link. GitHub answers a moved one from its new repository.
#[test]
fn a_fetch_has_the_owners_and_leaves_out_an_issue_that_moved() {
    let script = script();
    let moved = with(
        issue(5, "Moved", &[], &[], WAS),
        "repository_url",
        json!("https://api.github.com/repos/acme/plan"),
    );
    script
        .get(
            "/repos/acme/shop/issues/88",
            issue(88, "Retry", &[], &["ada"], WAS),
        )
        .get("/repos/acme/shop/issues/89", moved)
        .get("/repos/acme/shop", json!({ "full_name": "acme/shop" }))
        .get("/user", json!({ "login": "ada", "name": "Ada" }));
    let ids = ["88", "89"].map(RemoteItemId::new);
    let github = provider(&script);
    let items = github.fetch(&who(), &binding(), &ids).expect("the issues");
    let me = github.whoami(&who()).expect("me");
    script.done();
    let held: Vec<_> = items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(held, ["88"]);
    assert!(items[0].facts.people_read);
    assert_eq!(items[0].facts.people[0].id, me.id);
}

/// The number of sub-issues stays when the list is refused, so nobody takes it for an empty list.
#[test]
fn a_refused_list_of_sub_issues_is_not_an_empty_one() {
    let script = script();
    let path = "/repos/acme/shop/issues/88";
    let held = with(
        issue(88, "Retry", &[], &[], WAS),
        "sub_issues_summary",
        json!({ "total": 2, "completed": 0 }),
    );
    script
        .get(path, held)
        .refuse(
            "GET",
            &format!("{path}/sub_issues?per_page=100"),
            Value::Null,
            403,
            json!({ "message": "No" }),
        )
        .on("POST", "/graphql", links(88), no_links());
    let item = TaskProvider::open(
        &provider(&script),
        &who(),
        &binding(),
        &RemoteItemId::new("88"),
    )
    .expect("the issue");
    script.done();
    assert_eq!((item.facts.steps.len(), item.facts.steps_total), (0, 2));
}

/// An older Enterprise server has no sub-issues. Nothing is made there.
#[test]
fn no_step_is_made_on_a_server_that_has_none() {
    let script = script();
    let gone = json!({ "message": "Not Found", "status": "404" });
    script
        .get(
            "/repos/acme/shop/issues/88",
            issue(88, "Retry", &[], &[], WAS),
        )
        .refuse("GET", STEPS, Value::Null, 404, gone.clone());
    let error = write(&script, ItemWrite::CreateStep { title: "S".into() }).expect_err("absent");
    assert_eq!(refusal(&error), Refusal::Absent);
    script.refuse("GET", STEPS, Value::Null, 404, gone);
    let new = NewItem {
        title: "S".into(),
        parent: Some(RemoteItemId::new("88")),
        ..NewItem::default()
    };
    let error = provider(&script)
        .make(&who(), &binding(), &new)
        .expect_err("absent");
    assert_eq!(refusal(&error), Refusal::Absent);
    script.done();
}

/// What was written stays written when the read after it fails.
#[test]
fn a_failed_read_does_not_hide_what_was_made() {
    let path = "/repos/acme/shop/issues/88";
    let busy = json!({ "message": "Busy" });
    let held = issue(88, "Retry", &[], &[], WAS);
    let script = script();
    script
        .get(path, held.clone())
        .on(
            "PATCH",
            path,
            json!({ "title": "T" }),
            with(held, "title", json!("T")),
        )
        .refuse("GET", path, Value::Null, 503, busy.clone());
    let error = write(&script, ItemWrite::Title("T".into())).expect_err("no read");
    assert!(
        error
            .downcast_ref::<kubiq_host::tasksrc::Unread>()
            .is_some()
    );

    // The issue is made, its parent is refused, and it is not read.
    script
        .get(STEPS, json!([]))
        .on(
            "POST",
            "/repos/acme/shop/issues",
            json!({ "title": "New", "body": "" }),
            issue(93, "New", &[], &[], IS),
        )
        .refuse(
            "POST",
            "/repos/acme/shop/issues/88/sub_issues",
            json!({ "sub_issue_id": 9093 }),
            403,
            json!({ "message": "No" }),
        )
        .refuse("GET", "/repos/acme/shop/issues/93", Value::Null, 503, busy);
    let new = NewItem {
        title: "New".into(),
        parent: Some(RemoteItemId::new("88")),
        ..NewItem::default()
    };
    let item = provider(&script)
        .make(&who(), &binding(), &new)
        .expect("the item");
    assert_eq!((item.id.as_str(), item.parent), ("93", None));
    script.done();
}

/// The branch of a fork can have the name of a branch here.
#[test]
fn a_pull_request_of_a_fork_names_the_fork() {
    let script = script();
    let mut fork = pull(91);
    fork["head"]["repo"]["full_name"] = json!("chen/shop");
    fork["head"]["user"] = json!({ "login": "chen" });
    script.get(
        "/repos/acme/shop/pulls?state=open&sort=updated&direction=desc&per_page=100",
        json!([fork]),
    );
    let rows = Forge::pulls(&provider(&script), &who(), &binding()).expect("a list");
    assert_eq!(rows[0].source, "chen:feature/88-retry");
}

#[test]
fn a_new_step_is_an_issue_under_its_parent_and_opens_with_its_links() {
    let script = script();
    let made = issue(93, "New", &[], &["ada"], IS);
    script
        .get(STEPS, json!([]))
        .on(
            "POST",
            "/repos/acme/shop/issues",
            json!({ "title": "New", "body": "Text", "type": "Bug", "assignees": ["ada"] }),
            made.clone(),
        )
        .on(
            "POST",
            "/repos/acme/shop/issues/88/sub_issues",
            json!({ "sub_issue_id": 9093 }),
            json!({}),
        )
        .get("/repos/acme/shop/issues/93", made)
        .on(
            "POST",
            "/graphql",
            links(93),
            json!({ "data": { "repository": { "issue": {
                "parent": { "number": 4, "title": "Epic", "url": "https://github.com/acme/plan/issues/4",
                    "state": "CLOSED", "stateReason": "NOT_PLANNED",
                    "repository": { "nameWithOwner": "acme/plan" } },
                "closedByPullRequestsReferences": { "nodes": [
                    { "number": 91, "repository": { "nameWithOwner": "acme/shop" } }] },
                "linkedBranches": { "nodes": [{ "ref": null }, { "ref": {
                    "name": "x", "repository": { "nameWithOwner": "acme/shop" } } }] } } } } }),
        );
    let item = provider(&script)
        .make(
            &who(),
            &binding(),
            &NewItem {
                title: "New".into(),
                body: "Text".into(),
                kind: Some("Bug".into()),
                assign_me: true,
                parent: Some(RemoteItemId::new("88")),
                ..NewItem::default()
            },
        )
        .expect("an item");
    script.done();
    // The parent is in another repository, so its id says which one.
    let parent = item.facts.parent.expect("a parent");
    assert_eq!(parent.id.as_str(), "acme/plan#4");
    assert_eq!(parent.category, Category::Dropped);
    assert_eq!(
        item.facts.links,
        [
            ItemLink::Pull {
                repo: "acme/shop".into(),
                number: 91
            },
            ItemLink::Branch {
                repo: "acme/shop".into(),
                name: "x".into()
            },
        ]
    );
}

#[test]
fn a_pull_request_opens_as_a_draft_with_a_closing_word() {
    let script = script();
    script.on(
        "POST",
        "/repos/acme/shop/pulls",
        json!({ "title": "T", "head": "feature/88-retry", "base": "main",
                "body": "Text\n\nCloses #88", "draft": true }),
        with(pull(91), "draft", json!(true)),
    );
    let row = Forge::open(
        &provider(&script),
        &who(),
        &binding(),
        &NewPull {
            repo: "acme/shop".into(),
            source: "feature/88-retry".into(),
            target: "main".into(),
            title: "T".into(),
            body: "Text".into(),
            draft: true,
            item: Some(RemoteItemId::new("88")),
        },
    )
    .expect("a pull request");
    script.done();
    assert!(row.draft);
    assert_eq!((row.key.as_str(), row.state), ("#91", PullState::Open));
}

#[test]
fn each_write_on_a_pull_request_is_the_right_request() {
    let script = script();
    let binding = binding();
    let review = "/repos/acme/shop/pulls/91/reviews";
    let auto = "mutation($pull: ID!, $method: PullRequestMergeMethod!, $head: GitObjectID!) { enablePullRequestAutoMerge(input: {pullRequestId: $pull, mergeMethod: $method, expectedHeadOid: $head}) { pullRequest { id } } }";
    let resolve = "mutation($thread: ID!) { resolveReviewThread(input: {threadId: $thread}) { thread { id } } }";
    script
        .on("POST", review, json!({ "commit_id": "h1", "event": "APPROVE" }), json!({}))
        .on(
            "POST",
            review,
            json!({ "commit_id": "h1", "event": "REQUEST_CHANGES", "body": "Changes requested." }),
            json!({}),
        )
        .on(
            "PUT",
            "/repos/acme/shop/pulls/91/merge",
            json!({ "merge_method": "squash", "sha": "h1" }),
            json!({ "merged": true }),
        )
        .get("/repos/acme/shop/pulls/91", pull(91))
        .on(
            "POST",
            "/graphql",
            json!({ "query": auto, "variables": { "pull": "PR_1", "method": "REBASE", "head": "h1" } }),
            json!({ "data": {} }),
        )
        .on(
            "POST",
            "/repos/acme/shop/actions/jobs/55/rerun",
            json!({}),
            json!({}),
        )
        .on(
            "POST",
            "/graphql",
            json!({ "query": resolve, "variables": { "thread": "T1" } }),
            json!({ "data": {} }),
        )
        .on(
            "POST",
            "/repos/acme/shop/issues/91/comments",
            json!({ "body": "Hi" }),
            json!({ "id": 1 }),
        );
    let github = provider(&script);
    let write =
        |write: PullWrite| Forge::write(&github, &who(), &binding, &at(91, &binding), "h1", &write);
    for one in [
        PullWrite::Vote(Verdict::Approve),
        PullWrite::Vote(Verdict::Reject),
        PullWrite::Merge {
            strategy: Strategy::Squash,
        },
        PullWrite::AutoMerge {
            on: true,
            strategy: Strategy::Rebase,
        },
        PullWrite::Rerun {
            check: "run:55".into(),
        },
        PullWrite::Resolve {
            thread: "T1".into(),
            resolved: true,
        },
        PullWrite::Reply {
            thread: "talk:7".into(),
            text: "Hi".into(),
        },
    ] {
        write(one.clone()).unwrap_or_else(|error| panic!("{one:?}: {error}"));
    }
    script.done();
    // What GitHub does not have makes no request.
    for one in [
        PullWrite::Vote(Verdict::Wait),
        PullWrite::Merge {
            strategy: Strategy::SemiLinear,
        },
        PullWrite::Rerun {
            check: "status:ci/lint".into(),
        },
        PullWrite::Resolve {
            thread: "talk:7".into(),
            resolved: true,
        },
    ] {
        assert_eq!(refusal(&write(one).expect_err("absent")), Refusal::Absent);
    }
}

/// The review is one request. When it is refused, no reply was sent. When a reply is refused, the
/// others are still told apart.
#[test]
fn a_review_says_which_entries_arrived() {
    let script = script();
    let binding = binding();
    let review = "/repos/acme/shop/pulls/91/reviews";
    let body = json!({ "commit_id": "h1", "event": "COMMENT", "body": "S" });
    script
        .refuse(
            "POST",
            review,
            body.clone(),
            422,
            json!({ "message": "No" }),
        )
        .on("POST", review, body, json!({}))
        .on("POST", "/graphql", reply("T1", "R"), json!({ "data": {} }))
        .on(
            "POST",
            "/graphql",
            reply("T9", "R"),
            json!({ "data": null, "errors": [{ "type": "NOT_FOUND", "message": "Gone" }] }),
        );
    let github = provider(&script);
    let entries = [
        entry(DraftAt::Summary, "S"),
        entry(DraftAt::Thread("T1".into()), "R"),
        entry(DraftAt::Thread("T9".into()), "R"),
    ];
    let publish = || github.publish(&who(), &binding, &at(91, &binding), "h1", &entries, None);
    let refused = publish().expect_err("nothing arrived");
    assert_eq!(refusal(&refused), Refusal::Other("No".into()));
    assert_eq!(
        publish().expect("a review"),
        [Ok(()), Ok(()), Err(Refusal::Missing("Gone".into()))]
    );
    script.done();
}

#[test]
fn an_enterprise_server_has_its_own_addresses() {
    let script = Script::new("https://git.example.com", "Bearer ghp_secret");
    script
        .get("/api/v3/user", json!({ "login": "ada" }))
        .get(
            "/api/v3/repos/acme/shop/issues/88",
            issue(88, "x", &[], &[], WAS),
        )
        .on("POST", "/api/graphql", links(88), no_links());
    let github = provider(&script);
    let who = Identity {
        instance: Some("https://git.example.com/".into()),
        ..who()
    };
    assert!(github.whoami(&who).expect("me").me);
    TaskProvider::open(&github, &who, &binding(), &RemoteItemId::new("88")).expect("an issue");
    script.done();
    let repo = |remote: &str| github.repo_of(&who, &binding(), remote);
    assert_eq!(
        repo("git@git.example.com:acme/shop.git").as_deref(),
        Some("acme/shop")
    );
    assert_eq!(repo("git@github.com:acme/shop.git"), None);
    assert_eq!(repo("git@git.example.com:acme/other.git"), None);
}

#[test]
fn a_container_is_described_and_a_part_that_is_refused_is_empty() {
    let script = script();
    script
        .get(
            "/repos/acme/shop",
            json!({ "full_name": "acme/shop", "owner": { "login": "acme", "type": "Organization" } }),
        )
        .get(
            "/orgs/acme/issue-types?per_page=100",
            json!([{ "name": "Bug", "is_enabled": true }, { "name": "Epic", "is_enabled": true },
                   { "name": "Old", "is_enabled": false }]),
        )
        .get("/repos/acme/shop/labels?per_page=100", json!([{ "name": "bug" }]))
        .header(
            "link",
            "<https://api.github.com/repositories/1/labels?per_page=100&page=2>; rel=\"next\"",
        )
        .get("/repositories/1/labels?per_page=100&page=2", json!([{ "name": "web" }]))
        .refuse(
            "GET",
            "/repos/acme/shop/assignees?per_page=100",
            Value::Null,
            403,
            json!({ "message": "No" }),
        )
        .get(MILESTONES, json!([{ "number": 1, "title": "M1", "due_on": null }]));
    let described = provider(&script)
        .describe(&who(), &binding())
        .expect("a description");
    script.done();
    let types: Vec<_> = described
        .types
        .iter()
        .map(|kind| (kind.name.as_str(), kind.role, kind.custom))
        .collect();
    assert_eq!(
        types,
        [
            ("Issue", Role::Task, false),
            ("Bug", Role::Task, false),
            ("Epic", Role::Group, true)
        ]
    );
    assert_eq!(described.labels, ["bug", "web"]);
    let ids: Vec<_> = described
        .states
        .iter()
        .map(|state| state.id.as_str())
        .collect();
    assert_eq!(ids, ["open", "label:status: doing", CLOSED, "not_planned"]);
    assert_eq!(described.cycles.len(), 1);
    assert!(described.people.is_empty());
}

/// A page of another server never gets the token.
#[test]
fn the_next_page_is_followed_on_the_same_server_only() {
    let script = script();
    script
        .get(
            "/user/repos?sort=pushed&per_page=100",
            json!([{ "full_name": "acme/shop" }]),
        )
        .header(
            "link",
            "<https://api.github.com.evil.example/x>; rel=\"next\"",
        );
    let rows = provider(&script).containers(&who()).expect("a list");
    assert_eq!(rows.len(), 1);
    script.done();
}

// ── what a sign-in can reach ─────────────────────────────────────────

const INSTALLATIONS: &str = "/user/installations?per_page=100";
const APPS: &str = "https://github.com/settings/apps";
const APPLICATIONS: &str = "https://github.com/settings/applications";

/// A script and an identity for a token of another kind.
fn signed(token: &str) -> (Script, Identity) {
    let script = Script::new("https://api.github.com", &format!("Bearer {token}"));
    script.get("/user", json!({ "login": "ada" }));
    let who = Identity {
        token: Some(token.into()),
        ..who()
    };
    (script, who)
}

/// An installation with every permission that Kubiq uses.
fn installation(login: &str, selection: &str) -> Value {
    json!({
        "html_url": format!("https://github.com/organizations/{login}/settings/installations/7"),
        "account": { "login": login },
        "repository_selection": selection,
        "permissions": {
            "metadata": "read", "contents": "write", "issues": "write", "pull_requests": "write"
        },
        "suspended_at": null
    })
}

/// The rows after the sign-in, for a GitHub App with these installations.
fn reached(held: Vec<Value>) -> Vec<Reach> {
    let (script, who) = signed("ghu_secret");
    // GitHub can send the header with no scope in it. It says nothing about an App.
    script.header("x-oauth-scopes", "");
    script.get(
        INSTALLATIONS,
        json!({ "total_count": held.len(), "installations": held }),
    );
    let mut rows = provider(&script).reach(&who, None).expect("rows");
    script.done();
    assert!(rows[0].ok && rows[0].label == "Signed in as ada");
    rows.remove(0);
    rows
}

#[test]
fn an_app_that_is_not_installed_reaches_no_private_repository() {
    let rows = reached(Vec::new());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].label, "Private repositories");
    assert!(!rows[0].ok);
    assert!(rows[0].note.contains("public repositories only"));
    assert_eq!(rows[0].link.as_deref(), Some(APPS));
}

#[test]
fn an_app_installed_for_all_repositories_has_nothing_to_add() {
    let rows = reached(vec![installation("acme", "all")]);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].ok);
    assert!(rows[0].note.contains("acme (all repositories)"));
    assert_eq!(rows[0].link, None);
}

#[test]
fn a_missing_permission_and_selected_repositories_link_to_the_installation() {
    let mut acme = installation("acme", "selected");
    acme["permissions"]
        .as_object_mut()
        .unwrap()
        .remove("issues");
    let page = acme["html_url"].as_str().map(str::to_string);
    let rows = reached(vec![acme, installation("ada", "selected")]);
    let said: Vec<(&str, bool)> = rows
        .iter()
        .map(|row| (row.label.as_str(), row.ok))
        .collect();
    assert_eq!(
        said,
        [
            ("Private repositories", true),
            ("Private repositories of ada", true),
            ("Issues of acme", false),
        ]
    );
    assert_eq!(rows[0].link, page);
    assert!(rows[1].link.as_deref().unwrap().contains("/ada/"));
    assert_eq!(rows[2].link, page);
}

#[test]
fn a_suspended_installation_is_no_reach() {
    let suspended = with(
        installation("acme", "all"),
        "suspended_at",
        json!("2026-12-01T10:00:00Z"),
    );
    let page = suspended["html_url"].as_str().map(str::to_string);
    let rows = reached(vec![suspended.clone()]);
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].ok && rows[0].note.contains("acme is suspended"));
    assert_eq!(rows[0].link, page);

    let rows = reached(vec![suspended, installation("ada", "all")]);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].ok && !rows[0].note.contains("acme"));
}

#[test]
fn a_link_to_another_server_is_dropped() {
    for url in [
        "https://evil.example.com/settings/installations/7",
        "https://github.com.evil.example.com/settings/installations/7",
    ] {
        let rows = reached(vec![with(
            installation("acme", "selected"),
            "html_url",
            json!(url),
        )]);
        assert!(rows[0].ok);
        assert_eq!(rows[0].link, None);
    }
}

#[test]
fn installations_that_cannot_be_read_do_not_fail_the_sign_in() {
    let (script, who) = signed("ghu_secret");
    script.refuse(
        "GET",
        INSTALLATIONS,
        Value::Null,
        403,
        json!({ "message": "No" }),
    );
    let rows = provider(&script).reach(&who, None).expect("rows");
    script.done();
    assert!(rows[0].ok && !rows[1].ok);
}

#[test]
fn only_an_oauth_app_is_told_about_the_approval_of_an_organization() {
    for (token, scopes, ok, link) in [
        ("gho_secret", "read:org, repo", true, Some(APPLICATIONS)),
        ("gho_secret", "read:org", false, None),
        ("ghp_secret", "repo", true, None),
        ("ghp_secret", "public_repo", false, None),
    ] {
        let (script, who) = signed(token);
        script.header("x-oauth-scopes", scopes);
        let rows = provider(&script).reach(&who, None).expect("rows");
        script.done();
        assert_eq!(rows.len(), 2, "{token} {scopes}");
        assert_eq!(rows[1].ok, ok, "{token} {scopes}");
        assert_eq!(rows[1].link.as_deref(), link, "{token} {scopes}");
        assert_eq!(rows[1].note.is_empty(), ok && link.is_none());
    }
}

#[test]
fn a_repository_that_is_not_found_says_that_it_can_be_private() {
    let missing = |token: &str, held: Option<Vec<Value>>| {
        let (script, who) = signed(token);
        script.refuse(
            "GET",
            "/repos/acme/shop",
            Value::Null,
            404,
            json!({ "message": "Not Found" }),
        );
        if let Some(held) = held {
            script.get(INSTALLATIONS, json!({ "installations": held }));
        }
        let rows = provider(&script)
            .reach(&who, Some(&binding()))
            .expect("rows");
        script.done();
        assert_eq!(rows.len(), 2);
        assert!(!rows[1].ok && rows[1].note.contains("private repository"));
        rows[1].clone()
    };
    let row = missing("ghu_secret", Some(vec![installation("ada", "all")]));
    assert!(row.note.contains("not installed for acme"));
    assert_eq!(row.link.as_deref(), Some(APPS));

    let row = missing("ghu_secret", Some(vec![installation("Acme", "selected")]));
    assert!(row.link.unwrap().contains("/installations/7"));

    let row = missing("gho_secret", None);
    assert_eq!(row.link.as_deref(), Some(APPLICATIONS));
    assert_eq!(missing("ghp_secret", None).link, None);
}
