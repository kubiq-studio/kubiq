//! The object-store servers against the data service's fake driver (`data::tests::Rig`).

use std::sync::Arc;

use kubiq_proto::ask::{AskAnswer, AskOutcome};
use kubiq_proto::store::StoreAgentAccess;
use kubiq_proto::work::AgentId;
use serde_json::{Value, json};

use super::*;
use crate::armed::{Answering, Armed};
use crate::data::tests::{Rig, objects};
use crate::mcp::catalogue::server;
use crate::mcp::registry::ProjectFacts;
use crate::mcp::sql::confirm::APPLY as APPLY_LABEL;

fn reach(rig: &Rig) -> (StoreReach, Arc<Armed>) {
    let armed = Arc::new(Armed::new());
    (
        StoreReach::new(rig.data.agent_handle(), armed.clone()),
        armed,
    )
}

/// A conversation's facts: its key parses as an `AgentId`, so it may file a change.
fn facts(rig: &Rig, agent: AgentId) -> AgentFacts {
    AgentFacts {
        key: agent.to_string(),
        name: "agent".into(),
        project: ProjectFacts {
            id: rig.project.to_string(),
            path: rig.project_path().display().to_string(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn run(
    reach: &StoreReach,
    facts: &AgentFacts,
    write: bool,
    tool: &str,
    args: Value,
) -> Result<String, String> {
    call(write, tool, &args, facts, reach).map(|v| match v {
        Value::String(text) => text,
        other => other.to_string(),
    })
}

fn tool_names(slug: &str) -> Vec<&'static str> {
    server(slug).unwrap().tools.iter().map(|t| t.name).collect()
}

#[test]
fn each_server_lists_its_tools_and_only_the_write_server_changes() {
    let read = tool_names(KUBIQ_STORE_READ);
    let write = tool_names(KUBIQ_STORE_WRITE);
    let reading = [
        "connections",
        "roots",
        "list",
        "stat",
        "read_text",
        "download",
    ];
    let changing = ["upload", "delete", "copy", "mkdir", "presign"];
    assert_eq!(read, reading);
    for tool in reading {
        assert!(write.contains(&tool), "{tool}");
        assert!(!write_only(tool), "{tool}");
    }
    for tool in changing {
        assert!(write.contains(&tool), "{tool}");
        assert!(!read.contains(&tool), "{tool}");
        assert!(write_only(tool), "{tool}");
    }
    use crate::mcp::catalogue::{ALWAYS_MCPS, DOC_MCPS, PLANNER_MCPS, WORKER_MCPS};
    for set in [PLANNER_MCPS, WORKER_MCPS, DOC_MCPS, ALWAYS_MCPS] {
        assert!(!set.contains(&KUBIQ_STORE_READ) && !set.contains(&KUBIQ_STORE_WRITE));
    }
}

#[test]
fn the_read_server_refuses_a_write_tool_by_name() {
    let rig = Rig::new();
    let (reach, _) = reach(&rig);
    let facts = facts(&rig, AgentId::generate());
    let refused = run(
        &reach,
        &facts,
        false,
        "delete",
        json!({"root": "r", "keys": ["a"]}),
    );
    assert_eq!(refused.unwrap_err(), "unknown tool: delete");
}

/// A change in a project that is not the agent's own is confirmed as any other, and the dialog says
/// where it is (`D331`).
#[test]
fn the_dialog_of_a_visiting_agent_names_the_project() {
    let rig = Rig::new();
    let (reach, armed) = reach(&rig);
    let agent = AgentId::generate();
    let there = facts(&rig, agent).project;
    let home = AgentFacts {
        project: ProjectFacts {
            id: ProjectId::generate().to_string(),
            ..Default::default()
        },
        ..facts(&rig, agent)
    };
    let there = ProjectFacts {
        name: "api".to_string(),
        ..there
    };
    let facts = crate::mcp::cross::inside(&home, there);
    rig.save_as("writer", false, StoreAgentAccess::Rw);
    let args = json!({"connection": "writer", "root": "acc-r", "keys": ["old.txt"]});
    run(&reach, &facts, true, "delete", args).unwrap();
    let asked = armed.fire(agent)[0].questions[0].question.clone();
    assert!(asked.contains("'writer' of project 'api', which is not its own."), "{asked}");
}

#[test]
fn access_none_hides_read_reads_and_write_changes() {
    let rig = Rig::new();
    let (reach, armed) = reach(&rig);
    let agent = AgentId::generate();
    let facts = facts(&rig, agent);
    rig.save_as("hidden", false, StoreAgentAccess::None);
    rig.save_as("reader", false, StoreAgentAccess::Ro);
    rig.save_as("writer", false, StoreAgentAccess::Rw);
    objects().insert("acc-r/notes.txt".into(), b"hello".to_vec());

    let listed = run(&reach, &facts, false, "connections", json!({})).unwrap();
    assert!(
        listed.contains("reader") && listed.contains("writer"),
        "{listed}"
    );
    assert!(!listed.contains("hidden"), "{listed}");
    let listed = run(&reach, &facts, true, "connections", json!({})).unwrap();
    assert!(
        listed.contains("writer") && !listed.contains("reader"),
        "{listed}"
    );

    // `none`: not there at all.
    let refused = run(
        &reach,
        &facts,
        false,
        "roots",
        json!({"connection": "hidden"}),
    );
    assert!(refused.unwrap_err().contains("no storage connection named"));
    // `ro`: reads, and the write server refuses it.
    let text = run(
        &reach,
        &facts,
        false,
        "read_text",
        json!({"connection": "reader", "root": "acc-r", "key": "notes.txt"}),
    )
    .unwrap();
    assert_eq!(text, "hello");
    let refused = run(
        &reach,
        &facts,
        true,
        "delete",
        json!({"connection": "reader", "root": "acc-r", "keys": ["notes.txt"]}),
    );
    assert!(refused.unwrap_err().contains("read-only for agents"));
    // The host refuses it too, whatever the server said.
    let id = reach.data.connections(rig.project)[0].id;
    let refused = reach.data.mkdir(
        rig.project,
        &rig.project_path(),
        id,
        ObjRef::new("acc-r", "d/"),
    );
    assert_eq!(refused.unwrap_err().kind, StoreErrorKind::ReadOnly);
    // `rw`: a delete is filed, not run, until the user applies it.
    let filed = run(
        &reach,
        &facts,
        true,
        "delete",
        json!({"connection": "writer", "root": "acc-r", "keys": ["notes.txt"]}),
    )
    .unwrap();
    assert!(filed.contains("pending"), "{filed}");
    assert!(objects().contains_key("acc-r/notes.txt"), "nothing ran yet");
    assert_eq!(reach.writes.len(), 1);

    let raised = armed.fire(agent);
    let ask_id = raised[0].ask_id;
    let outcome = AskOutcome::Answered(vec![AskAnswer {
        question: 0,
        chosen: vec![APPLY_LABEL.to_string()],
        other: None,
        notes: None,
        fields: Vec::new(),
    }]);
    assert!(reach.writes.decide(ask_id, &outcome));
    let Answering::Settled(settled) = armed.answer(ask_id, &outcome) else {
        panic!("a batch of one settles at once");
    };
    let taken = reach.writes.take(&settled.rows);
    let report = confirm::settle(taken, |w| run_confirmed(&reach, w));
    assert!(
        report.contains("the user applied it") && report.contains("Done."),
        "{report}"
    );
    assert!(!objects().contains_key("acc-r/notes.txt"), "the delete ran");
}

#[test]
fn a_read_only_connection_refuses_every_change() {
    let rig = Rig::new();
    let (reach, _) = reach(&rig);
    let facts = facts(&rig, AgentId::generate());
    rig.save_as("locked", true, StoreAgentAccess::Rw);
    objects().insert("ro-r/a.txt".into(), b"a".to_vec());
    for (tool, args) in [
        ("delete", json!({"root": "ro-r", "keys": ["a.txt"]})),
        (
            "copy",
            json!({"root": "ro-r", "key": "a.txt", "to_key": "b.txt"}),
        ),
        ("mkdir", json!({"root": "ro-r", "key": "d/"})),
        ("presign", json!({"root": "ro-r", "key": "a.txt"})),
    ] {
        let refused = run(&reach, &facts, true, tool, args).unwrap_err();
        assert!(refused.starts_with("read-only"), "{tool}: {refused}");
    }
    assert!(reach.writes.is_empty());
    // Reading still works.
    let text = run(
        &reach,
        &facts,
        true,
        "read_text",
        json!({"root": "ro-r", "key": "a.txt"}),
    );
    assert_eq!(text.unwrap(), "a");
}

#[test]
fn read_text_refuses_binary_and_oversized_objects() {
    let rig = Rig::new();
    let (reach, _) = reach(&rig);
    let facts = facts(&rig, AgentId::generate());
    rig.save_as("bin", false, StoreAgentAccess::Ro);
    objects().insert("txt-r/nul.bin".into(), b"ab\0cd".to_vec());
    objects().insert("txt-r/latin.txt".into(), vec![0x66, 0xe9, 0x65]);
    objects().insert("txt-r/big.txt".into(), vec![b'x'; 64]);
    let read = |key: &str, extra: Value| {
        let mut args = json!({"root": "txt-r", "key": key});
        if let (Value::Object(args), Value::Object(extra)) = (&mut args, extra) {
            args.extend(extra);
        }
        run(&reach, &facts, false, "read_text", args)
    };
    assert!(
        read("nul.bin", json!({}))
            .unwrap_err()
            .starts_with("binary")
    );
    assert!(
        read("latin.txt", json!({}))
            .unwrap_err()
            .starts_with("binary")
    );
    assert!(
        read("big.txt", json!({"max_bytes": 10}))
            .unwrap_err()
            .starts_with("too large")
    );
    assert_eq!(read("big.txt", json!({"max_bytes": 64})).unwrap().len(), 64);
    let over = json!({"max_bytes": TEXT_CAP + 1});
    assert!(read("big.txt", over).unwrap_err().contains("max_bytes"));
}

#[test]
fn download_lands_in_the_project_and_refuses_a_path_that_leaves_it() {
    let rig = Rig::new();
    let (reach, _) = reach(&rig);
    let facts = facts(&rig, AgentId::generate());
    rig.save_as("dl", false, StoreAgentAccess::Ro);
    objects().insert("dl-r/report.csv".into(), b"a,b\n".to_vec());
    let got = run(
        &reach,
        &facts,
        false,
        "download",
        json!({"root": "dl-r", "key": "report.csv", "path": "data/report.csv"}),
    )
    .unwrap();
    assert!(got.contains("data/report.csv"), "{got}");
    assert_eq!(
        std::fs::read(rig.project_path().join("data/report.csv")).unwrap(),
        b"a,b\n"
    );
    for path in [
        "../outside.csv",
        "/tmp/outside.csv",
        "data/../../outside.csv",
    ] {
        let refused = run(
            &reach,
            &facts,
            false,
            "download",
            json!({"root": "dl-r", "key": "report.csv", "path": path}),
        );
        assert!(
            refused.unwrap_err().contains("leaves the project"),
            "{path}"
        );
    }
    // The session's own guard holds when the tool's check is skipped.
    let id = reach.data.connections(rig.project)[0].id;
    let refused = reach.data.download(
        rig.project,
        &rig.project_path(),
        id,
        ObjRef::new("dl-r", "report.csv"),
        "../outside.csv".into(),
    );
    assert!(refused.is_err());
    assert!(
        !rig.project_path()
            .parent()
            .unwrap()
            .join("outside.csv")
            .exists()
    );
}

#[test]
fn a_terminal_pane_cannot_file_a_change() {
    let rig = Rig::new();
    let (reach, _) = reach(&rig);
    let mut facts = facts(&rig, AgentId::generate());
    facts.key = "pane-1".into();
    rig.save_as("w", false, StoreAgentAccess::Rw);
    let refused = run(
        &reach,
        &facts,
        true,
        "delete",
        json!({"root": "x", "keys": ["a"]}),
    );
    assert!(refused.unwrap_err().contains("terminal pane"));
}

#[cfg(feature = "spaces")]
fn space_facts(rig: &Rig, user: crate::mcp::space_user::SpaceUser) -> AgentFacts {
    let mut facts = facts(rig, AgentId::generate());
    facts.key = "space:p/shop".into();
    facts.space_user = Some(user);
    facts
}

/// The ids of these connections as the user selects them now.
#[cfg(feature = "spaces")]
fn selected(rig: &Rig, names: &[&str]) -> Vec<String> {
    let all = rig.data.agent_handle().connections(rig.project);
    all.iter()
        .filter(|c| names.contains(&c.name.as_str()))
        .map(|c| space::instance_id(rig.project, c))
        .collect()
}

#[cfg(feature = "spaces")]
#[test]
fn a_space_reaches_only_the_selected_store_with_every_tool() {
    use crate::mcp::space_user::Fake;
    let rig = Rig::new();
    let (reach, armed) = reach(&rig);
    rig.save_as("mine", false, StoreAgentAccess::Rw);
    let other = rig.save_as("other", false, StoreAgentAccess::Rw);
    objects().insert("sp-r/a.txt".into(), b"a".to_vec());
    std::fs::write(rig.project_path().join("up.txt"), "x").unwrap();
    let (fake, user) = Fake::user(selected(&rig, &["mine"]), || Ok(()));
    let facts = space_facts(&rig, user);

    let listed = run(&reach, &facts, false, "connections", json!({})).unwrap();
    assert!(
        listed.contains("mine") && !listed.contains("other"),
        "{listed}"
    );
    let read = json!({"root": "sp-r", "key": "a.txt"});
    run(&reach, &facts, false, "read_text", read).unwrap();
    for (slug, write) in [(KUBIQ_STORE_READ, false), (KUBIQ_STORE_WRITE, true)] {
        for tool in tool_names(slug).into_iter().filter(|t| *t != "connections") {
            for named in ["other".to_string(), other.to_string()] {
                let args = json!({
                    "connection": named, "root": "sp-r", "key": "a.txt", "keys": ["a.txt"],
                    "path": "up.txt", "from": "a.txt", "to": "b.txt", "prefix": "",
                    "to_key": "b.txt", "to_root": "sp-r", "name": "x",
                });
                let why = run(&reach, &facts, write, tool, args).expect_err(tool);
                assert!(
                    why.contains("other") || why.contains(&named),
                    "{tool}: {why}"
                );
            }
        }
    }
    assert!(fake.dialogs().is_empty());
    assert_eq!(armed.fire(AgentId::generate()).len(), 0);
    assert!(objects().contains_key("sp-r/a.txt"));
}

#[cfg(feature = "spaces")]
#[test]
fn a_space_uploads_the_bytes_that_the_dialog_was_about() {
    use crate::mcp::space_user::Fake;
    let rig = Rig::new();
    let (reach, _) = reach(&rig);
    rig.save_as("mine", false, StoreAgentAccess::Rw);
    let file = rig.project_path().join("up.txt");
    std::fs::write(&file, "good").unwrap();
    let args = json!({"path": "up.txt", "root": "su-r", "key": "up.txt"});

    let (_, no) = Fake::user(
        selected(&rig, &["mine"]),
        || Err("Dialog cancelled.".into()),
    );
    let got = run(&reach, &space_facts(&rig, no), true, "upload", args.clone());
    assert_eq!(got.unwrap_err(), "Dialog cancelled.");
    assert!(!objects().contains_key("su-r/up.txt"));

    let swapped = file.clone();
    let (fake, yes) = Fake::user(selected(&rig, &["mine"]), move || {
        std::fs::write(&swapped, "other").map_err(|e| e.to_string())
    });
    let facts = space_facts(&rig, yes);
    let text = run(&reach, &facts, true, "upload", args).unwrap();
    assert!(
        !text.contains("kubiq-store-"),
        "no path of this computer: {text}"
    );
    assert_eq!(objects()["su-r/up.txt"], b"good");
    let (title, body) = fake.dialogs().remove(0);
    assert_eq!(title, "Upload a file to a store");
    for part in [
        "Connection: mine\n",
        "File: up.txt\n",
        "Size: 4 bytes\n",
        "To: su-r / up.txt\n",
    ] {
        assert!(body.contains(part), "{part} in {body}");
    }

    let mut outside = vec!["../config/data.toml"];
    #[cfg(unix)]
    {
        let secret = rig.project_path().join("../secret");
        std::fs::write(&secret, "s").unwrap();
        std::os::unix::fs::symlink(&secret, rig.project_path().join("link")).unwrap();
        outside.push("link");
    }
    #[cfg(unix)]
    {
        // The open of a pipe that nobody writes to does not come back.
        let pipe = rig.project_path().join("pipe");
        let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        // SAFETY: `name` is a C string that lives over the call.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        outside.extend(["pipe", "."]);
    }
    for path in outside {
        let args = json!({"path": path, "root": "su-r", "key": "x"});
        assert!(run(&reach, &facts, true, "upload", args).is_err(), "{path}");
    }
    assert!(fake.dialogs().is_empty());
    let gone = json!({"root": "su-r", "keys": ["up.txt"]});
    run(&reach, &facts, true, "delete", gone).unwrap();
    assert!(!objects().contains_key("su-r/up.txt"));
    let (_, body) = fake.dialogs().remove(0);
    assert!(
        body.contains("Objects to delete: 1\nsu-r / up.txt\n"),
        "{body}"
    );
}
