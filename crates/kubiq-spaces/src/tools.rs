//! `tools`: the tools of the MCP servers of Kubiq and of an edition, without MCP between.
//!
//! The table [`READS`] is plain data, because the card and the settings need it too. The rest is
//! for the host.

type Table = &'static [(&'static str, &'static [&'static str])];

/// The tools that only read. One that is not here can change something. A test of the host compares
/// this, [`WRITES`] and [`REFUSED`] with the catalogue, so a new tool of Kubiq needs a decision.
pub const READS: Table = &[
    ("project-info", &["project_info", "list_workspaces"]),
    (
        "manage-kubiq-tasks",
        &["overview", "search_tasks", "list_tags", "get_task"],
    ),
    (
        "kubiq-doc",
        &[
            "list_annotated_docs",
            "list_my_docs",
            "read_doc",
            "doc_changes",
        ],
    ),
    (
        "kubiq-kb",
        &["list_kb_sources", "list_kb_documents", "read_kb_document"],
    ),
    (
        "kubiq-archify",
        &[
            "archify_schema",
            "archify_guide",
            "archify_validate",
            "archify_layout",
        ],
    ),
    (
        "kubiq-help",
        &[
            "list_help_pages",
            "read_help_page",
            "search_help",
            "help_for_context",
        ],
    ),
    (
        "kubiq-nav",
        &["find_definition", "find_references", "project_symbols"],
    ),
    (
        "kubiq-runbook",
        &[
            "runbook_guide",
            "read_runbook",
            "ready_steps",
            "runbook_changes",
            "read_output",
            "list_runs",
        ],
    ),
    ("kubiq-notebook", &["list_notebooks", "read_notebook"]),
    ("kubiq-tests", &["tests_config_get", "tests_results"]),
    ("kubiq-items", &["my_item", "my_pull_request"]),
    ("kubiq-sql-read", SQL_READS),
    ("kubiq-sql-write", SQL_READS),
    ("kubiq-store-read", STORE_READS),
    ("kubiq-store-write", STORE_READS),
];

/// What both servers of the databases read.
const SQL_READS: &[&str] = &[
    "list_connections",
    "list_objects",
    "describe_table",
    "table_properties",
    "object_properties",
    "object_ddl",
    "list_roles",
    "list_tablespaces",
    "list_settings",
    "list_activity",
    "preview_changes",
    "export_dbml",
    "query",
    "collections",
    "find",
    "aggregate",
    "sample_schema",
    "get_blob",
    "explain",
    "analyze_plan",
    "read_plan",
    "compare_plans",
    "try_index",
];

/// What both servers of the stores read.
const STORE_READS: &[&str] = &["connections", "roots", "list", "stat", "read_text"];

/// What both servers of the databases do with a plan. It changes a file or a view, and no database.
const PLANS: &[&str] = &["save_plan", "show_plan", "annotate_plan"];

/// What changes a database.
const SQL_CHANGES: &[&str] = &[
    "execute",
    "apply_changes",
    "edit_rows",
    "edit_documents",
    "cancel_backend",
    "terminate_backend",
];

/// What changes a store.
const STORE_CHANGES: &[&str] = &["upload", "delete", "copy", "mkdir"];

/// The tools that a space may call and that change something: a file, the board, a view of the
/// window. A tool of an edition is in no table and counts as one of these.
pub const WRITES: Table = &[
    (
        "manage-kubiq-tasks",
        &[
            "create_tag",
            "create_task",
            "update_task",
            "delete_task",
            "add_todo",
            "update_todo",
            "delete_todo",
        ],
    ),
    // `list_annotations` can write the file beside a document that has none.
    (
        "kubiq-doc",
        &[
            "write_doc",
            "list_annotations",
            "annotate_doc",
            "reply_annotation",
            "resolve_annotation",
        ],
    ),
    (
        "kubiq-kb",
        &[
            "write_kb_document",
            "create_kb_entry",
            "rename_kb_entry",
            "delete_kb_entry",
            "sync_kb_source",
        ],
    ),
    ("kubiq-archify", &["archify_render", "archify_new"]),
    (
        "kubiq-runbook",
        &[
            "write_runbook",
            "move_cell",
            "delete_cell",
            "rename_cell",
            "edit_cell",
            "insert_cell",
        ],
    ),
    ("kubiq-runbook", RUN_STEPS),
    (
        "kubiq-notebook",
        &["edit_cell", "insert_cell", "delete_cell", "move_cell"],
    ),
    ("kubiq-notebook", RUN_CELLS),
    ("kubiq-tests", RUN_CODE),
    ("kubiq-browser", BROWSER),
    (
        "kubiq-items",
        &["propose_line_comment", "propose_reply", "propose_summary"],
    ),
    ("kubiq-sql-read", PLANS),
    ("kubiq-sql-write", PLANS),
    ("kubiq-sql-write", SQL_CHANGES),
    ("kubiq-store-write", STORE_CHANGES),
];

/// The browser of Kubiq, only in tabs of the space and on sites that the user allowed one by one. No
/// one of them counts as a read, because what it reads is what the user sees after a sign-in. So the
/// card has one row, and each site and tab is bound to it.
const BROWSER: &[&str] = &[
    "browser_list_tabs",
    "browser_open",
    "browser_navigate",
    "browser_back",
    "browser_forward",
    "browser_reload",
    "browser_stop",
    "browser_close",
    "browser_get_content",
    "browser_eval",
    "browser_info",
    "browser_set_viewport",
    "browser_wait_load",
];
/// The tools of `kubiq-runbook` that need the user each time.
const RUN_STEPS: &[&str] = &["request_run", "request_check"];

/// The tools of `kubiq-notebook` that need the user each time.
const RUN_CELLS: &[&str] = &["run_cells", "kernel"];

/// The tools of `kubiq-tests` that start a program of the project. The card says so.
const RUN_CODE: &[&str] = &["tests_list", "tests_run"];

/// Single tools that no space may call, with the reason. `manifest::NO_TOOLS` has whole servers.
pub const REFUSED: &[(&str, &[&str], &str)] = &[
    ("project-info", &["whoami"], "a space is not an agent"),
    (
        "project-info",
        &["create_workspace"],
        "only the definition of an agent can allow it",
    ),
    (
        "manage-kubiq-tasks",
        &["add_comment"],
        "the comment would carry the name of an agent. `tasks.comment` carries the name of the space",
    ),
    (
        "kubiq-tests",
        &["tests_cancel"],
        "it can stop a run of another project",
    ),
    (
        "kubiq-items",
        &["comment_on_item", "set_item_state", "open_pull_request"],
        "it acts with the account of the user. Use `connections`",
    ),
    ("kubiq-sql-read", EDITORS, EDITORS_WHY),
    ("kubiq-sql-write", EDITORS, EDITORS_WHY),
    ("kubiq-sql-read", &["export_table"], EXPORT_WHY),
    ("kubiq-sql-write", &["export_table"], EXPORT_WHY),
    (
        "kubiq-sql-write",
        &["run_maintenance", "import_table", "backup_database"],
        "it can run for an hour on a session that the agents share. Use `execute`",
    ),
    (
        "kubiq-sql-write",
        &["restore_database"],
        "an archive can hold any statement, and no dialog can show them all. Use `execute`",
    ),
    ("kubiq-store-read", &["download"], DOWNLOAD_WHY),
    ("kubiq-store-write", &["download"], DOWNLOAD_WHY),
    (
        "kubiq-browser",
        &["browser_screenshot"],
        "a picture also shows frames and pictures of sites that are not allowed. Use `browser_get_content`",
    ),
    (
        "kubiq-store-write",
        &["presign"],
        "the address opens the object for everybody who has it",
    ),
];

const EDITORS: &[&str] = &[
    "open_editor",
    "read_editor",
    "edit_editor",
    "run_editor",
    "propose",
];
const EDITORS_WHY: &str =
    "the editor is one of the user, and its text could change just before the user runs it";
const EXPORT_WHY: &str =
    "it writes a file of any name, and the card would not say where. Use `query` and `fs`";
const DOWNLOAD_WHY: &str =
    "it can replace any file of the project, also one that runs. Use `read_text` and `fs`";

/// The tools that run only after the user read the step and said yes, each time
/// (`dialogs::AskUser::confirm`). Each one is in [`WRITES`] too. A test of an author asks for them in
/// the same way.
pub const CONFIRMS: Table = &[
    ("kubiq-runbook", RUN_STEPS),
    ("kubiq-notebook", RUN_CELLS),
    ("kubiq-sql-write", SQL_CHANGES),
    ("kubiq-store-write", STORE_CHANGES),
];

fn has(table: Table, server: &str, tool: &str) -> bool {
    table
        .iter()
        .any(|(s, tools)| *s == server && tools.contains(&tool))
}

pub fn reads(server: &str, tool: &str) -> bool {
    has(READS, server, tool)
}

/// Is the tool in one of the two tables of what a space may call?
pub fn known(server: &str, tool: &str) -> bool {
    reads(server, tool) || has(WRITES, server, tool)
}

/// Why no space may call this tool, when that is so.
pub fn refused(server: &str, tool: &str) -> Option<&'static str> {
    let mut rows = REFUSED.iter();
    rows.find(|(s, tools, _)| *s == server && tools.contains(&tool))
        .map(|(_, _, why)| *why)
}

/// Does the user confirm this call? The state of a kernel needs nobody, and `analyze` runs the
/// statement of a tool that else only reads.
#[cfg(feature = "engine")]
pub fn confirms(server: &str, tool: &str, args: &serde_json::Value) -> bool {
    match (server, tool) {
        ("kubiq-notebook", "kernel") => args["action"] != "status",
        ("kubiq-sql-read" | "kubiq-sql-write", "explain") => args["analyze"] == true,
        _ => has(CONFIRMS, server, tool),
    }
}

/// Does the tool start a program of the project?
pub fn runs_code(server: &str, tool: &str) -> bool {
    match server {
        "kubiq-tests" => RUN_CODE.contains(&tool),
        "kubiq-notebook" => RUN_CELLS.contains(&tool),
        "kubiq-runbook" => tool == "request_run",
        _ => false,
    }
}

#[cfg(feature = "engine")]
pub use engine::*;

#[cfg(feature = "engine")]
mod engine {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use serde::{Deserialize, Serialize};
    use serde_json::{Value, json};

    use super::{confirms, reads, refused};
    use crate::dialogs::{AskUser, Confirm};
    use crate::grants::tools_key;
    use crate::instances::{self, Instance, InstanceKind};
    use crate::picks::{self, Browsing};
    use crate::powers::{CallError, Code, Env, text};
    use crate::proto::Verb;
    use crate::services::{self, Caller};
    use crate::workbench::{self, Fake};

    /// The arguments of one call, and its answer, as JSON.
    pub const ARGS_CAP: usize = 256 << 10;
    pub const ANSWER_CAP: usize = 1 << 20;
    /// Calls of one space at the same time.
    pub const AT_ONCE: usize = 4;
    /// The script waits this long for one answer. The time of a dialog of Kubiq does not count.
    pub const WAIT: Duration = Duration::from_secs(120);

    /// The calls of one space that run now.
    #[derive(Debug, Default)]
    pub struct Gate(Arc<AtomicUsize>);

    /// One call that runs. Its place is free again when this goes. The thread of the handler holds it,
    /// so a call that ran out of time still counts until its handler ends.
    pub(crate) struct Place(Arc<AtomicUsize>);

    impl Gate {
        pub(crate) fn enter(&self) -> Result<Place, CallError> {
            let place = Place(self.0.clone());
            match self.0.fetch_add(1, Ordering::SeqCst) < AT_ONCE {
                true => Ok(place),
                false => Err(CallError::fail(format!(
                    "tools: {AT_ONCE} calls run at the same time. Wait for one."
                ))),
            }
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// What a tool says about itself.
    #[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
    #[serde(default, deny_unknown_fields)]
    pub struct Tool {
        pub server: String,
        pub name: String,
        pub description: String,
        pub schema: Value,
    }

    /// The tools of the application. The names are ones that the manifest has and the user allowed.
    pub trait ToolHost: Send + Sync {
        /// `None` when there is no such tool in this edition.
        fn describe(&self, server: &str, tool: &str) -> Option<Tool>;
        /// Run the handler that an agent would reach. `project` is one that the space may see. The
        /// answer is JSON, or a text where the tool gives a text. `user` is how the handler asks the
        /// user of the space.
        fn call(
            &self,
            caller: &Caller,
            user: Arc<dyn AskUser>,
            project: Option<&str>,
            server: &str,
            tool: &str,
            args: &Value,
        ) -> Result<Value, CallError>;
    }

    /// May the space call this tool?
    fn may_call(env: &Env, server: &str, tool: &str) -> Result<(), CallError> {
        let mut rows = env.manifest.permissions.tools.iter();
        let named = rows.any(|r| r.server == server && r.tools.iter().any(|t| t == tool));
        let never = crate::manifest::NO_TOOLS.contains(&server) || refused(server, tool).is_some();
        if !named || never {
            let cut = |text| crate::runtime::cut(text, 64);
            return Err(CallError::not_granted(
                "tools",
                format!(
                    "tools: this space may not call `{}` of `{}`. Add it to `[[permissions.tools]]` in space.toml.",
                    cut(tool),
                    cut(server)
                ),
            ));
        }
        match env.grants.allowed(&tools_key(server, reads(server, tool))) {
            true => Ok(()),
            false => Err(CallError::denied(
                "tools",
                format!("tools: the user does not let this space call `{tool}` of `{server}`."),
            )),
        }
    }

    pub(crate) fn run(env: &Env, op: &str, args: &Value) -> Result<Value, CallError> {
        match op {
            "tools.list" => {
                let host = services::of(&env.services.tools, "tools")?;
                let rows = env.manifest.permissions.tools.iter();
                let named = rows.flat_map(|r| r.tools.iter().map(|tool| (&r.server, tool)));
                let list = named
                    .filter(|(server, tool)| may_call(env, server, tool).is_ok())
                    .filter_map(|(server, tool)| host.describe(server, tool))
                    .map(|t| {
                        json!({
                            "server": t.server,
                            "name": t.name,
                            "description": t.description,
                            "schema": t.schema,
                            "reads": reads(&t.server, &t.name),
                        })
                    });
                Ok(Value::Array(list.collect()))
            }
            "tools.call" => {
                let (server, tool) = (text(args, "server")?, text(args, "tool")?);
                may_call(env, &server, &tool)?;
                let given = match args.get("args") {
                    None | Some(Value::Null) => json!({}),
                    Some(given @ Value::Object(_)) => given.clone(),
                    Some(_) => return Err(CallError::fail("tools: `args` must be an object.")),
                };
                if given.to_string().len() > ARGS_CAP {
                    return Err(CallError::new(
                        Code::TooLarge,
                        format!("tools: `args` is larger than {} KiB.", ARGS_CAP >> 10),
                    ));
                }
                let project = workbench::project_for(env, args)?;
                let host = services::of(&env.services.tools, "tools")?.clone();
                if host.describe(&server, &tool).is_none() {
                    return Err(CallError::new(
                        Code::NotFound,
                        format!("tools: this Kubiq has no tool `{tool}` of `{server}`."),
                    ));
                }
                let place = env.live.gate.enter()?;
                let caller = Caller::of(env);
                let name = tool.clone();
                let handler = move |user| {
                    host.call(&caller, user, project.as_deref(), &server, &tool, &given)
                };
                let answer = in_time(place, WAIT, &name, handler, |want| match want {
                    Want::Confirm(step) => picks::confirm(env, step).map(|()| Given::Yes),
                    Want::Site(origin, name_it) => {
                        picks::site(env, &origin, name_it).map(|()| Given::Yes)
                    }
                    Want::Instances(kind) => instances::need(env, kind).map(Given::Instances),
                    Want::Browser => picks::browsing(env).map(Given::Browser),
                    Want::Opened(tab) => {
                        picks::opened(env, &tab);
                        Ok(Given::Yes)
                    }
                })?;
                if answer.to_string().len() > ANSWER_CAP {
                    return Err(CallError::new(
                        Code::TooLarge,
                        format!(
                            "tools: the answer of `{name}` is larger than {} MiB. Ask for less.",
                            ANSWER_CAP >> 20
                        ),
                    ));
                }
                Ok(answer)
            }
            _ => Err(CallError::fail(format!("unknown call `{op}`"))),
        }
    }

    /// What a handler wants from the user, or from what the user gave before.
    enum Want {
        Confirm(Confirm),
        /// The origin, and if the error names it.
        Site(String, bool),
        Instances(InstanceKind),
        Browser,
        Opened(String),
    }

    enum Given {
        Yes,
        Instances(Vec<Instance>),
        Browser(Browsing),
    }

    type Got = Result<Given, CallError>;

    /// What a handler says to the thread of its call.
    enum Word {
        Ask(Want, flume::Sender<Got>),
        Done(Result<Value, CallError>),
    }

    /// The end of the handler. The thread of the call shows the dialog, so a call that is over opens
    /// none.
    struct User(flume::Sender<Word>);

    impl User {
        fn ask(&self, want: Want) -> Got {
            let (tell, told) = flume::bounded(1);
            let _ = self.0.send(Word::Ask(want, tell));
            let over = |_| {
                Err(CallError::fail(
                    "The call is over, so nobody asks the user.",
                ))
            };
            told.recv().unwrap_or_else(over)
        }
    }

    impl AskUser for User {
        fn confirm(&self, step: Confirm) -> Result<(), CallError> {
            self.ask(Want::Confirm(step)).map(|_| ())
        }
        fn site(&self, origin: &str, name_it: bool) -> Result<(), CallError> {
            self.ask(Want::Site(origin.into(), name_it)).map(|_| ())
        }
        fn instances(&self, kind: InstanceKind) -> Result<Vec<Instance>, CallError> {
            Ok(match self.ask(Want::Instances(kind))? {
                Given::Instances(all) => all,
                _ => Vec::new(),
            })
        }
        fn browser(&self) -> Result<Browsing, CallError> {
            Ok(match self.ask(Want::Browser)? {
                Given::Browser(now) => now,
                _ => Browsing::default(),
            })
        }
        fn opened(&self, tab: &str) -> Result<(), CallError> {
            self.ask(Want::Opened(tab.into())).map(|_| ())
        }
    }

    /// Run a handler on a thread of its own and wait for it. Nothing can stop a handler, so one that
    /// is too slow ends by itself, and keeps its place until then. `ask` shows a dialog on this thread,
    /// and its time does not count.
    fn in_time(
        place: Place,
        wait: Duration,
        tool: &str,
        handler: impl FnOnce(Arc<dyn AskUser>) -> Result<Value, CallError> + Send + 'static,
        ask: impl Fn(Want) -> Got,
    ) -> Result<Value, CallError> {
        let (tell, told) = flume::unbounded();
        std::thread::Builder::new()
            .name("space-tool".into())
            .spawn(move || {
                let answer = handler(Arc::new(User(tell.clone())));
                drop(place);
                let _ = tell.send(Word::Done(answer));
            })
            .map_err(|_| CallError::fail("The host cannot start a worker thread."))?;
        let mut left = wait;
        // A handler gives an error as a text. The one of the dialog says more.
        let mut refused = None;
        loop {
            let began = Instant::now();
            let word = told.recv_timeout(left);
            left = left.saturating_sub(began.elapsed());
            match word {
                Ok(Word::Ask(want, answer)) => {
                    let got = ask(want);
                    refused = got.as_ref().err().cloned();
                    let _ = answer.send(got);
                }
                Ok(Word::Done(Err(e))) => return Err(refused.unwrap_or(e)),
                Ok(Word::Done(answer)) => return answer,
                Err(flume::RecvTimeoutError::Timeout) => {
                    return Err(CallError::new(
                        Code::Timeout,
                        format!(
                            "tools: `{tool}` gave no answer in {} s. What it started can still run.",
                            wait.as_secs()
                        ),
                    ));
                }
                Err(flume::RecvTimeoutError::Disconnected) => {
                    return Err(CallError::fail("The call failed inside the host."));
                }
            }
        }
    }

    /// `tools` of the scene of a test.
    #[derive(Serialize, Deserialize, Clone, Debug, Default)]
    #[serde(default, deny_unknown_fields)]
    pub struct Scene {
        pub list: Vec<Tool>,
        /// What each tool answers, by `server/tool`. `{"error": "…"}` alone is a failure.
        pub answers: std::collections::BTreeMap<String, Value>,
        /// The tools, as `server/tool`, that ask the user first. The step `confirm` answers.
        pub confirms: Vec<String>,
    }

    impl ToolHost for Fake {
        fn describe(&self, server: &str, tool: &str) -> Option<Tool> {
            self.scene(|s| {
                let mut all = s.tools.list.iter();
                all.find(|t| t.server == server && t.name == tool).cloned()
            })
        }
        fn call(
            &self,
            _: &Caller,
            user: Arc<dyn AskUser>,
            _: Option<&str>,
            server: &str,
            tool: &str,
            args: &Value,
        ) -> Result<Value, CallError> {
            let key = format!("{server}/{tool}");
            if confirms(server, tool, args) || self.scene(|s| s.tools.confirms.contains(&key)) {
                user.confirm(Confirm {
                    title: format!("Run `{tool}` of `{server}`"),
                    body: serde_json::to_string_pretty(args).unwrap_or_default(),
                    verb: Verb::Run,
                })?;
            }
            let answer = self.scene(|s| s.tools.answers.get(&key).cloned());
            let answer = answer.ok_or_else(|| {
                CallError::fail(format!("tools: the scene has no answer for `{key}`."))
            })?;
            match answer.as_object() {
                Some(only) if only.len() == 1 && only.contains_key("error") => {
                    let why = only["error"].as_str().unwrap_or("The tool failed.");
                    Err(CallError::fail(format!("tools: {why}")))
                }
                _ => Ok(answer),
            }
        }
    }

    #[cfg(test)]
    fn nobody(_: Want) -> Got {
        Err(CallError::denied("dialog", "nobody is here"))
    }

    /// The user reads for longer than the handler may run, and the call still has its place. The
    /// refusal of the user is the error of the call, whatever the handler makes of it.
    #[test]
    fn the_time_of_a_dialog_does_not_count() {
        let gate = Gate::default();
        let step = || Confirm {
            title: "Run it".into(),
            body: "x".into(),
            verb: Verb::Run,
        };
        let wait = Duration::from_millis(300);
        let slow_user = |_: Want| {
            std::thread::sleep(wait * 2);
            assert_eq!(gate.0.load(Ordering::SeqCst), 1);
            Ok(Given::Yes)
        };
        let handler = move |user: Arc<dyn AskUser>| user.confirm(step()).map(|()| json!("ran"));
        let ran = in_time(gate.enter().unwrap(), wait, "t", handler, slow_user);
        assert_eq!(ran.unwrap(), json!("ran"));
        let handler = move |user: Arc<dyn AskUser>| {
            let e = user.confirm(step()).unwrap_err();
            Err(CallError::fail(format!("tools: {}", e.message)))
        };
        let e = in_time(gate.enter().unwrap(), wait, "t", handler, nobody).unwrap_err();
        assert_eq!(
            (e.code, e.message.as_str()),
            (Code::Denied, "nobody is here")
        );
    }

    /// A handler that is too late cannot open a dialog, so it does nothing.
    #[test]
    fn what_changes_something_outside_needs_the_user() {
        let asks = |server: &str, tool: &str, args: Value| confirms(server, tool, &args);
        for (server, tool) in [
            ("kubiq-notebook", "run_cells"),
            ("kubiq-runbook", "request_run"),
            ("kubiq-runbook", "request_check"),
            ("kubiq-sql-write", "execute"),
            ("kubiq-sql-write", "terminate_backend"),
            ("kubiq-store-write", "delete"),
        ] {
            assert!(asks(server, tool, json!({})), "{tool}");
        }
        assert!(asks("kubiq-notebook", "kernel", json!({})));
        assert!(!asks(
            "kubiq-notebook",
            "kernel",
            json!({"action": "status"})
        ));
        assert!(asks("kubiq-sql-read", "explain", json!({"analyze": true})));
        assert!(!asks("kubiq-sql-read", "explain", json!({})));
        assert!(!asks("kubiq-sql-write", "query", json!({})));
    }

    #[test]
    fn a_call_that_is_over_asks_nobody() {
        let gate = Gate::default();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let (tell, told) = std::sync::mpsc::channel();
        let late = move |user: Arc<dyn AskUser>| {
            let _ = wait.recv();
            let _ = tell.send(user.site("https://example.com", true));
            Ok(Value::Null)
        };
        let short = Duration::from_millis(20);
        let e = in_time(gate.enter().unwrap(), short, "t", late, |_| Ok(Given::Yes));
        assert_eq!(e.unwrap_err().code, Code::Timeout);
        go.send(()).unwrap();
        assert!(told.recv().unwrap().is_err());
    }

    #[test]
    fn only_so_many_calls_run_at_the_same_time() {
        let gate = Gate::default();
        let mut inside: Vec<_> = (0..AT_ONCE).map(|_| gate.enter().unwrap()).collect();
        assert!(gate.enter().is_err());
        assert!(gate.enter().is_err());
        inside.pop();
        assert!(gate.enter().is_ok());
    }

    /// The script goes on, and the slow handler still has its place.
    #[test]
    fn a_slow_handler_keeps_its_place_after_the_time_is_up() {
        let gate = Gate::default();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let slow = in_time(
            gate.enter().unwrap(),
            Duration::from_millis(20),
            "slow",
            move |_| {
                let _ = wait.recv();
                Ok(Value::Null)
            },
            nobody,
        );
        assert_eq!(slow.unwrap_err().code, Code::Timeout);
        assert_eq!(gate.0.load(Ordering::SeqCst), 1);
        let empty = || {
            let end = std::time::Instant::now() + Duration::from_secs(5);
            while gate.0.load(Ordering::SeqCst) > 0 && std::time::Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
            gate.0.load(Ordering::SeqCst) == 0
        };
        go.send(()).unwrap();
        assert!(empty());
        // A handler that panics gives an error, and its place is free again.
        let bad = |_| panic!("on purpose");
        let e = in_time(gate.enter().unwrap(), WAIT, "bad", bad, nobody);
        assert_eq!(e.unwrap_err().code, Code::Failed);
        assert!(empty());
    }
}
