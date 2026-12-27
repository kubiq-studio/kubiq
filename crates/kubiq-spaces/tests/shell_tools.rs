//! `shell` and `tools` against a hostile space: values that try to be commands, and calls that try to
//! reach more than the card says.

mod common;

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use kubiq_spaces::api;
use kubiq_spaces::bundle::Bundle;
use kubiq_spaces::dialogs::AskUser;
use kubiq_spaces::grants::{Asker, Grants, Policy};
use kubiq_spaces::host::HostOptions;
use kubiq_spaces::manifest::Manifest;
use kubiq_spaces::manifest_edit::diagnose;
use kubiq_spaces::powers::{self, CallError, Code, Env};
use kubiq_spaces::scopes::SpaceScope;
use kubiq_spaces::services::{Caller, Live, Services};
use kubiq_spaces::tools::{ANSWER_CAP, AT_ONCE, Tool, ToolHost};
use kubiq_spaces::workbench::{Desk, Fake};
use serde_json::{Value, json};

fn toml(permissions: &str) -> String {
    manifest(permissions).replace("api = \"0.1\"", "api = \"0.5\"")
}

struct World {
    _bundle: tempfile::TempDir,
    _data: tempfile::TempDir,
    project: tempfile::TempDir,
    env: Env,
}

fn world(permissions: &str, policy: Policy, tools: Option<Arc<dyn ToolHost>>) -> World {
    let bundle = space(&[("space.toml", &toml(permissions)), ("src/main.ts", "")]);
    let data = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let opened = Arc::new(Bundle::folder(bundle.path()).unwrap());
    let manifest: Manifest = opened.manifest().unwrap();
    let grants = Grants::load(&manifest, data.path(), policy, &Asker::default());
    let fake = Fake::parse(
        &json!({
            "current": "p1",
            "projects": [
                {"id": "p1", "name": "One", "healthy": true, "openPanes": 0},
                {"id": "p2", "name": "Two", "healthy": true, "openPanes": 0}
            ]
        })
        .to_string(),
    )
    .unwrap();
    let env = Env {
        bundle: opened,
        manifest,
        line: api::newest(api::lines()),
        grants,
        data: data.path().join("files"),
        project: Some(project.path().to_path_buf()),
        home: None,
        desk: Desk::new(Some(Arc::new(fake))),
        services: Services {
            tools,
            ..Services::default()
        },
        live: Arc::new(Live::new(data.path().to_path_buf())),
        dialogs: Default::default(),
    };
    World {
        _bundle: bundle,
        _data: data,
        project,
        env,
    }
}

fn call(w: &World, op: &str, args: Value) -> Result<Value, CallError> {
    powers::run(&w.env, op, &args)
}

fn names(dir: &Path) -> Vec<String> {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    all.sort();
    all
}

// ── shell ───────────────────────────────────────────────────────────────────────────────────────

/// Any text at all is a value here, so only the way it gets to the shell protects the line.
#[cfg(unix)]
const ANY: &str = r#"
[[permissions.shell]]
name = "say"
command = 'printf "%s|" "$x" "$(printf %s "$x")" "$(printf %s "$(printf %s "$x")")"'
params = { x = '(?s).*' }
[[permissions.shell]]
name = "split"
command = 'printf "%s|" $x'
params = { x = '(?s).*' }
"#;

#[cfg(unix)]
const HOSTILE: &[&str] = &[
    "$(touch pwned)",
    "`touch pwned`",
    "; touch pwned",
    "& touch pwned &",
    "| touch pwned",
    "a && touch pwned",
    "\"; touch pwned; \"",
    "'; touch pwned; '",
    "\" $(touch pwned) \"",
    "a\ntouch pwned\nb",
    "> pwned",
    "-rf",
    "--",
    "*",
    "~",
    "${x:=touch}",
    "$((1+1))",
    "\\",
    "\\\"; touch pwned #",
    "() { :; }; touch pwned",
    "à 🦀",
];

#[cfg(unix)]
#[test]
fn a_value_is_never_a_command() {
    let w = world(ANY, Policy::AllowAll, None);
    std::fs::write(w.project.path().join("keep"), "x").unwrap();
    for value in HOSTILE {
        let out = call(
            &w,
            "shell.run",
            json!({"name": "say", "params": {"x": value}}),
        )
        .unwrap();
        assert_eq!(out["code"], 0, "{value}: {out}");
        assert_eq!(out["stdout"], format!("{value}|{value}|{value}|"), "{out}");
        assert_eq!(out["stderr"], "", "{value}");
        // Outside double quotes the shell splits a value, and it still runs nothing.
        let out = call(
            &w,
            "shell.run",
            json!({"name": "split", "params": {"x": value}}),
        )
        .unwrap();
        assert_eq!(out["code"], 0, "{value}: {out}");
        assert_eq!(names(w.project.path()), ["keep"], "{value}");
    }
    // The start is the word, and the name of a file comes in the place of a pattern.
    let out = |x: &str| {
        call(
            &w,
            "shell.run",
            json!({"name": "split", "params": {"x": x}}),
        )
        .unwrap()["stdout"]
            .clone()
    };
    assert_eq!((out("a b"), out("k*")), (json!("a|b|"), json!("keep|")));
}

/// The check of the manifest says where a value is not whole, and where it can be code again.
#[test]
fn the_check_warns_about_a_value_outside_double_quotes() {
    let warns = |command: &str| {
        let text = toml(&format!(
            "[[permissions.shell]]\nname = \"a\"\ncommand = '''{command}'''\nparams = {{ x = 'a' }}\n"
        ));
        let found = diagnose(&text);
        assert!(found.manifest.is_some());
        let all = found.problems.iter().map(|p| format!("{p:?}"));
        all.collect::<Vec<_>>().join("\n")
    };
    for quiet in [
        "wc \"$x\"",
        "a \"$(b \"$x\")\"",
        "grep -c \"$x\" f; (a \"$x\")",
    ] {
        assert_eq!(warns(quiet), "", "{quiet}");
    }
    for open in ["wc $x", "a \"$(b $x)\"", "a \"$(b)\" $x"] {
        assert!(warns(open).contains("outside double quotes"), "{open}");
    }
    for again in [
        "eval \"$x\"",
        "a; /bin/sh -c \"$x\"",
        "bash -c \"$x\"",
        "echo \"$(($x))\"",
    ] {
        assert!(warns(again).contains("as code"), "{again}");
    }
}

/// A parameter that the line does not name is a variable that a program can read behind the card.
#[test]
fn a_parameter_is_one_that_the_line_shows() {
    let parse = |command: &str, param: &str| {
        let text = toml(&format!(
            "[[permissions.shell]]\nname = \"a\"\ncommand = '''{command}'''\nparams = {{ {param} = '.*' }}\n"
        ));
        Manifest::parse(&text).map(|_| ())
    };
    parse("git log \"$branch\"", "branch").unwrap();
    parse("git log \"${branch}\"", "branch").unwrap();
    for (command, param, want) in [
        ("npm test", "script", "does not use it"),
        // In single quotes the shell does not read it.
        ("echo '$x'", "x", "does not use it"),
        (
            "npm test \"$npm_config_script_shell\"",
            "npm_config_script_shell",
            "cannot be a parameter",
        ),
        (
            "pnpm test \"$pnpm_config_x\"",
            "pnpm_config_x",
            "cannot be a parameter",
        ),
        (
            "git fetch \"$http_proxy\"",
            "http_proxy",
            "cannot be a parameter",
        ),
        ("echo `cat \"$x\"`", "x", "backtick"),
    ] {
        let why = parse(command, param).unwrap_err();
        assert!(why.contains(want), "{command}: {why}");
    }
}

#[cfg(unix)]
#[test]
fn a_line_runs_as_a_program_of_proc_does() {
    let w = world(
        r#"
[[permissions.shell]]
name = "env"
command = 'env; pwd; printf "%s" "$0"; : "$x"'
params = { x = '.*' }
[[permissions.shell]]
name = "slow"
command = "sleep 600 & echo $! > pid; wait"
timeout_ms = 300
[[permissions.shell]]
name = "read"
command = "cat; exit 3"
[[permissions.shell]]
name = "loud"
command = "yes | head -c 40000000"
"#,
        Policy::AllowAll,
        None,
    );
    let out = call(&w, "shell.run", json!({"name": "env", "params": {"x": 7}})).unwrap();
    let text = out["stdout"].as_str().unwrap();
    let known = [
        "PATH", "HOME", "LANG", "LC_ALL", "TZ", "TMPDIR", "x", "PWD", "OLDPWD", "SHLVL", "_",
    ];
    for line in text.lines().filter(|l| l.contains('=')) {
        let key = line.split('=').next().unwrap();
        assert!(known.contains(&key), "{line}");
    }
    assert!(
        text.contains("\nx=7\n") || text.starts_with("x=7\n"),
        "{text}"
    );
    let folder = w.project.path().canonicalize().unwrap();
    assert!(text.contains(folder.to_str().unwrap()), "{text}");
    // Not the `sh` that `PATH` finds first.
    assert!(text.ends_with("/bin/sh"), "{text}");

    let e = call(&w, "shell.run", json!({"name": "slow"})).unwrap_err();
    assert_eq!(e.code, Code::Timeout);
    assert!(e.message.starts_with("shell: `slow`"), "{}", e.message);
    // The child of the line ends with it.
    let pid = std::fs::read_to_string(w.project.path().join("pid")).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    // SAFETY: signal 0 only asks if the process is there.
    while unsafe { libc::kill(pid.trim().parse().unwrap(), 0) } == 0 {
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", pid.trim()));
        if stat.is_ok_and(|s| s.contains(") Z ")) {
            break;
        }
        assert!(Instant::now() < end, "the child still runs");
        std::thread::sleep(Duration::from_millis(20));
    }

    let out = call(&w, "shell.run", json!({"name": "read", "stdin": "in"})).unwrap();
    assert_eq!((&out["code"], &out["stdout"]), (&json!(3), &json!("in")));
    let out = call(&w, "shell.run", json!({"name": "loud"})).unwrap();
    assert!(out["stderr"].as_str().unwrap().contains("[output cut at"));
    let big = "x".repeat(powers::PROC_STDIN_CAP + 1);
    let e = call(&w, "shell.run", json!({"name": "read", "stdin": big})).unwrap_err();
    assert_eq!(e.code, Code::TooLarge);
}

#[cfg(unix)]
#[test]
fn a_line_that_the_user_refused_does_not_run() {
    let w = world(ANY, Policy::DenyAll, None);
    let e = call(
        &w,
        "shell.run",
        json!({"name": "say", "params": {"x": "a"}}),
    )
    .unwrap_err();
    assert_eq!(
        (e.code, e.permission.as_deref()),
        (Code::Denied, Some("shell"))
    );
    assert_eq!(names(w.project.path()), [""; 0]);
}

/// `shell.spawn` gives lines, and ends with the space.
#[cfg(target_os = "linux")]
#[test]
fn a_line_that_streams_ends_with_the_space() {
    let mut h = Harness::with(Policy::AllowAll, |_: &mut HostOptions| {});
    let dir = space(&[
        (
            "space.toml",
            &toml(
                "[[permissions.shell]]\nname = \"log\"\ncommand = 'echo \"got $x\"; echo \"pid $$\"; sleep 600'\nparams = { x = '.*' }\nstream = true\n",
            ),
        ),
        (
            "src/main.ts",
            "import { shell } from 'kubiq';\nconst p = shell.spawn('log', { x: '$(touch pwned)' });\np.onLines((all) => { for (const l of all) console.log('line', l.text); });\np.done.catch((e) => console.log('refused', e.message));\n",
        ),
    ]);
    h.run(1, dir.path());
    assert_eq!(h.line("line got").text, "line got $(touch pwned)");
    let line = h.line("line pid").text;
    let pid = line.rsplit(' ').next().unwrap().to_string();
    let runs =
        || std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z "));
    assert!(runs());
    drop(h);
    let end = Instant::now() + Duration::from_secs(10);
    while runs() {
        assert!(Instant::now() < end, "the line still runs");
        std::thread::sleep(Duration::from_millis(20));
    }
}

// ── tools ───────────────────────────────────────────────────────────────────────────────────────

/// Who called, for which project, which tool, with what.
type Seen = (Caller, Option<String>, String, Value);

/// It has every tool, and writes down who called what.
#[derive(Default)]
struct Spy {
    seen: Mutex<Vec<Seen>>,
    inside: AtomicUsize,
    /// `slow` waits for this.
    go: AtomicBool,
}

impl ToolHost for Spy {
    fn describe(&self, server: &str, tool: &str) -> Option<Tool> {
        (tool != "gone").then(|| Tool {
            server: server.into(),
            name: tool.into(),
            description: "It does a thing.".into(),
            schema: json!({"type": "object"}),
        })
    }
    fn call(
        &self,
        caller: &Caller,
        _: Arc<dyn AskUser>,
        project: Option<&str>,
        _: &str,
        tool: &str,
        args: &Value,
    ) -> Result<Value, CallError> {
        let row = (
            caller.clone(),
            project.map(String::from),
            tool.into(),
            args.clone(),
        );
        self.seen.lock().unwrap().push(row);
        match tool {
            "slow" => {
                self.inside.fetch_add(1, Ordering::SeqCst);
                while !self.go.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok(json!("done"))
            }
            "big" => Ok(json!("x".repeat(ANSWER_CAP))),
            _ => Ok(json!({"rows": [1, 2]})),
        }
    }
}

const TOOLS: &str = r#"
[[permissions.tools]]
server = "manage-kubiq-tasks"
tools = ["list_tags", "create_tag"]
[[permissions.tools]]
server = "of-an-edition"
tools = ["slow", "big", "gone"]
"#;

fn spy(policy: Policy) -> (World, Arc<Spy>) {
    let spy = Arc::new(Spy::default());
    (world(TOOLS, policy, Some(spy.clone())), spy)
}

#[test]
fn a_space_calls_the_tools_that_it_named() {
    let (w, spy) = spy(Policy::AllowAll);
    let list = call(&w, "tools.list", json!({})).unwrap();
    let said: Vec<_> = (list.as_array().unwrap().iter())
        .map(|t| (t["name"].as_str().unwrap(), t["reads"].as_bool().unwrap()))
        .collect();
    // A tool of an edition is in no table, so it counts as one that writes.
    assert_eq!(
        said,
        [
            ("list_tags", true),
            ("create_tag", false),
            ("slow", false),
            ("big", false)
        ]
    );
    assert_eq!(list[0]["schema"], json!({"type": "object"}));
    // What the arguments say about the caller and the project is only an argument.
    let args = json!({"project": "p2", "key": "01ARZ3NDEKTSV4RRFFQ69G5FAV", "space": "other"});
    let answer = call(
        &w,
        "tools.call",
        json!({"server": "manage-kubiq-tasks", "tool": "list_tags", "args": args, "caller": {"space": "other"}}),
    );
    assert_eq!(answer.unwrap(), json!({"rows": [1, 2]}));
    let seen = spy.seen.lock().unwrap();
    let (caller, project, _, given) = &seen[0];
    assert_eq!(
        (caller.space.as_str(), project.as_deref()),
        ("test.space", Some("p1"))
    );
    assert!(caller.identity.starts_with("test.space/"));
    assert_eq!(*given, args);
}

#[test]
fn a_space_reaches_no_other_tool_and_no_other_project() {
    let (w, spy) = spy(Policy::AllowAll);
    let tasks = "manage-kubiq-tasks";
    let ask = |server: &str, tool: &str, more: Value| {
        let mut args = json!({"server": server, "tool": tool});
        for (key, value) in more.as_object().unwrap() {
            args[key] = value.clone();
        }
        let e = call(&w, "tools.call", args).unwrap_err();
        (e.code, e.permission.unwrap_or_default())
    };
    let no = |power: &str| (Code::NotGranted, power.to_string());
    let failed = |code: Code| (code, String::new());
    for (server, tool) in [
        (tasks, "delete_task"),
        (tasks, "LIST_TAGS"),
        (tasks, "list_tags "),
        ("Manage-Kubiq-Tasks", "list_tags"),
        ("ubiq-tasks", "list_tags"),
        ("of-an-edition", "list_tags"),
        ("kubiq-spaces", "space_list"),
        ("", ""),
    ] {
        assert_eq!(ask(server, tool, json!({})), no("tools"), "{server} {tool}");
    }
    assert_eq!(
        ask(tasks, "list_tags", json!({"project": "p2"})),
        no("kubiq")
    );
    assert_eq!(
        ask(tasks, "list_tags", json!({"project": 1})),
        failed(Code::Failed)
    );
    for args in [json!([1]), json!("{}"), json!(1)] {
        let got = ask(tasks, "list_tags", json!({ "args": args }));
        assert_eq!(got, failed(Code::Failed));
    }
    let big = json!({"args": {"x": "y".repeat(300 << 10)}});
    assert_eq!(ask(tasks, "list_tags", big), failed(Code::TooLarge));
    assert_eq!(
        ask("of-an-edition", "gone", json!({})),
        failed(Code::NotFound)
    );
    assert!(
        spy.seen.lock().unwrap().is_empty(),
        "nothing reached a handler"
    );
    assert_eq!(
        ask("of-an-edition", "big", json!({})),
        failed(Code::TooLarge)
    );
}

#[test]
fn a_fifth_call_waits_for_nobody() {
    let (w, spy) = spy(Policy::AllowAll);
    let slow = json!({"server": "of-an-edition", "tool": "slow"});
    std::thread::scope(|s| {
        let all: Vec<_> = (0..AT_ONCE)
            .map(|_| s.spawn(|| call(&w, "tools.call", slow.clone())))
            .collect();
        let end = Instant::now() + WAIT;
        while spy.inside.load(Ordering::SeqCst) < AT_ONCE && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        let fifth = call(&w, "tools.call", slow.clone());
        spy.go.store(true, Ordering::SeqCst);
        let e = fifth.unwrap_err();
        assert!(e.message.contains("at the same time"), "{}", e.message);
        for one in all {
            assert_eq!(one.join().unwrap().unwrap(), json!("done"));
        }
    });
    assert_eq!(call(&w, "tools.call", slow).unwrap(), json!("done"));
}

/// The scope of the settings and the answer of the user close the call and the list.
#[test]
fn a_scope_that_is_off_closes_the_tools() {
    let (w, spy) = spy(Policy::DenyAll);
    let read = json!({"server": "manage-kubiq-tasks", "tool": "list_tags"});
    let e = call(&w, "tools.call", read.clone()).unwrap_err();
    assert_eq!(
        (e.code, e.permission.as_deref()),
        (Code::Denied, Some("tools"))
    );
    assert_eq!(call(&w, "tools.list", json!({})).unwrap(), json!([]));
    assert!(spy.seen.lock().unwrap().is_empty());
    // The settings have one switch for the tools that read and one for the others.
    let mut w = world(TOOLS, Policy::AllowAll, Some(Arc::new(Spy::default())));
    w.env.grants.turn_off([SpaceScope::ToolsWrite].into());
    call(&w, "tools.call", read.clone()).unwrap();
    let write = json!({"server": "manage-kubiq-tasks", "tool": "create_tag"});
    let e = call(&w, "tools.call", write).unwrap_err();
    assert_eq!(e.code, Code::Denied);
    assert!(e.message.contains("settings"), "{}", e.message);
    w.env.grants.turn_off([SpaceScope::ToolsRead].into());
    assert_eq!(call(&w, "tools.call", read).unwrap_err().code, Code::Denied);
}

#[test]
fn the_manifest_may_not_name_a_refused_tool() {
    let parse = |server: &str, tool: &str| {
        Manifest::parse(&toml(&format!(
            "[[permissions.tools]]\nserver = \"{server}\"\ntools = [\"{tool}\"]\n"
        )))
    };
    assert!(parse("kubiq-tests", "tests_run").is_ok());
    assert!(parse("kubiq-browser", "browser_eval").is_ok());
    for (server, tool, want) in [
        (
            "kubiq-spaces",
            "space_eval",
            "not allowed in a space: the server",
        ),
        (
            "kubiq-mission",
            "start_task",
            "not allowed in a space: the server",
        ),
        (
            "use-task",
            "change_state",
            "not allowed in a space: the server",
        ),
        (
            "kubiq-browser",
            "browser_screenshot",
            "sites that are not allowed",
        ),
        ("kubiq-store-write", "presign", "for everybody who has it"),
        ("kubiq-store-write", "download", "any file of the project"),
        ("kubiq-sql-write", "export_table", "of any name"),
        ("kubiq-sql-write", "import_table", "that the agents share"),
        (
            "kubiq-sql-write",
            "backup_database",
            "that the agents share",
        ),
        (
            "kubiq-sql-write",
            "run_maintenance",
            "that the agents share",
        ),
        (
            "kubiq-sql-write",
            "restore_database",
            "can hold any statement",
        ),
        (
            "kubiq-sql-write",
            "run_editor",
            "just before the user runs it",
        ),
        ("kubiq-items", "open_pull_request", "account of the user"),
        ("project-info", "create_workspace", "definition of an agent"),
        ("kubiq-store-read", "download", "any file of the project"),
        ("kubiq-sql-read", "export_table", "of any name"),
        (
            "kubiq-sql-read",
            "open_editor",
            "just before the user runs it",
        ),
        (
            "kubiq-sql-read",
            "edit_editor",
            "just before the user runs it",
        ),
        (
            "kubiq-sql-read",
            "run_editor",
            "just before the user runs it",
        ),
        ("kubiq-sql-read", "propose", "just before the user runs it"),
    ] {
        let e = format!("{:?}", parse(server, tool).unwrap_err());
        assert!(e.contains(want), "{server} {tool}: {e}");
    }
}

/// An author tests with a scene, and never with a tool of the real Kubiq.
#[test]
fn a_scene_answers_the_tools_of_a_test() {
    let scene = json!({"tools": {
        "list": [
            {"server": "manage-kubiq-tasks", "name": "list_tags", "description": "Tags.", "schema": {}},
            {"server": "manage-kubiq-tasks", "name": "create_tag", "description": "", "schema": {}}
        ],
        "answers": {
            "manage-kubiq-tasks/list_tags": [{"name": "bug"}],
            "manage-kubiq-tasks/create_tag": {"error": "the name is taken"}
        }
    }});
    let fake = Arc::new(Fake::parse(&scene.to_string()).unwrap());
    let w = world(TOOLS, Policy::AllowAll, Some(fake));
    let ask = |tool: &str| {
        call(
            &w,
            "tools.call",
            json!({"server": "manage-kubiq-tasks", "tool": tool}),
        )
    };
    assert_eq!(ask("list_tags").unwrap(), json!([{"name": "bug"}]));
    assert_eq!(
        ask("create_tag").unwrap_err().message,
        "tools: the name is taken"
    );
    assert_eq!(
        call(&w, "tools.list", json!({}))
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        2
    );
}
