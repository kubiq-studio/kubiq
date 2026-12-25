//! The `kubiq-spaces` server: write, check, test, run and pack a space, as tools of an agent
//! (`crate::spaces`).
//!
//! The agent writes files with its own tools, in its project. These tools do what a file cannot:
//! the guide, the engine's checks, a run without a window, and a run in the window of the user.
//! The agent and the user look at the same running space.
//!
//! **A tool never answers the consent card.** `space_run` says that the space waits for the user,
//! and a test gets only what the user has allowed for that space before
//! (`kubiq_spaces::testing::Setup::saved`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kubiq_proto::ids::ProjectId;
use kubiq_proto::spaces::work::{Kind, Listed, Place as Home};
use kubiq_proto::spaces::{WorkOp, WorkReply, manifest_edit};
use kubiq_spaces::mirror::Mirror;
use kubiq_spaces::{assets, testing};
use serde_json::{Value, json};

use super::ServiceReach;
use super::catalogue::KUBIQ_SPACES;
use super::registry::AgentFacts;
use crate::spaces::{Place, Spaces};

/// How long `space_run` waits for the space to load.
const START: Duration = Duration::from_secs(20);
/// How long an `expect` step of `space_act` waits.
const EXPECT: Duration = Duration::from_secs(3);
/// A step has this long to show in the interface before the next one goes.
const SETTLE: Duration = Duration::from_millis(150);
/// The longest `wait` step, and the most steps of one call.
const LONGEST_WAIT: u64 = 10_000;
const STEPS: usize = 50;
/// The longest text that one answer holds.
const ANSWER: usize = 60_000;

pub fn reach(spaces: Spaces) -> ServiceReach {
    ServiceReach {
        slug: KUBIQ_SPACES,
        call: Arc::new(move |tool, args, facts| call(&spaces, tool, args, facts)),
    }
}

fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args[key].as_str().filter(|t| !t.trim().is_empty())
}

fn need<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    text(args, key).ok_or_else(|| format!("`{key}` is required"))
}

pub fn call(
    spaces: &Spaces,
    tool: &str,
    args: &Value,
    facts: &AgentFacts,
) -> Result<Value, String> {
    match tool {
        "space_docs" => return docs(text(args, "page")),
        "space_validate" => {
            let found = manifest_edit::diagnose(need(args, "text")?);
            return Ok(json!({
                "valid": found.manifest.is_some() && found.problems.is_empty(),
                "problems": found.problems,
                "asks": found.asks.iter().map(|a| &a.text).collect::<Vec<_>>(),
            }));
        }
        _ => {}
    }
    let project: ProjectId = facts
        .project
        .id
        .parse()
        .map_err(|_| "This agent has no project.".to_string())?;
    let place = spaces.shared().place(project, Some(facts.cwd.clone()));
    let place = place.ok_or("This agent's project is not in the catalogue.")?;
    let work = |op| spaces.work(Some(&place), op);
    match tool {
        "space_list" => list(spaces, &place),
        "space_new" => {
            let op = WorkOp::New {
                name: need(args, "name")?.into(),
                template: text(args, "template").unwrap_or("a2ui").into(),
                place: match text(args, "place") {
                    None | Some("project") => Home::Project,
                    Some("library") => Home::Library,
                    Some(other) => {
                        return Err(format!("`place` is `project` or `library`, not `{other}`"));
                    }
                },
            };
            match work(op)? {
                WorkReply::Space { space, .. } => Ok(json!({ "path": space.path, "id": space.id })),
                other => Err(odd(&other)),
            }
        }
        "space_check" | "space_test" | "space_pin_libs" | "space_pack" | "space_run"
        | "space_state" | "space_act" => {
            let space = find(spaces, &place, need(args, "path")?)?;
            let path = space.path.clone();
            match tool {
                "space_check" => match work(WorkOp::Check { path })? {
                    WorkReply::Checked(report) => Ok(json!(report)),
                    other => Err(odd(&other)),
                },
                "space_test" => {
                    mine(&space)?;
                    let file = text(args, "file").map(str::to_string);
                    match work(WorkOp::Test { path, file })? {
                        WorkReply::Tested(report) => Ok(json!({
                            "passed": report.failed() == 0,
                            "failed": report.failed(),
                            "cases": report.cases,
                        })),
                        other => Err(odd(&other)),
                    }
                }
                "space_pin_libs" => {
                    mine(&space)?;
                    work(WorkOp::PinLibs { path })?;
                    Ok(json!("The manifest has the hash of each library."))
                }
                "space_pack" => {
                    mine(&space)?;
                    match work(WorkOp::Pack { path })? {
                        WorkReply::Packed(packed) => Ok(json!(packed)),
                        other => Err(odd(&other)),
                    }
                }
                "space_run" => {
                    mine(&space)?;
                    let settled = spaces.show(&facts.key, &place, &path, START)?;
                    Ok(status(spaces, &place, &path, settled))
                }
                "space_state" => {
                    mine(&space)?;
                    state(spaces, &place, &path, text(args, "part").unwrap_or("all"))
                }
                _ => {
                    mine(&space)?;
                    act(spaces, &place, &path, args)
                }
            }
        }
        other => Err(format!("unknown tool: {other}")),
    }
}

fn odd(reply: &WorkReply) -> String {
    tracing::warn!("the workshop of the spaces gave another answer: {reply:?}");
    "The workshop gave another answer.".into()
}

/// An agent changes and drives what is in its project or in the library of the user. What came from
/// elsewhere can have powers that the user gave to its author.
fn mine(space: &Listed) -> Result<(), String> {
    match space.kind {
        Kind::Project | Kind::Mine => Ok(()),
        _ => Err("This space is not of your project and not of the library. Make your own with space_new.".into()),
    }
}

fn docs(page: Option<&str>) -> Result<Value, String> {
    let Some(name) = page else {
        let start = assets::page("SKILL.md").map(|p| p.1).unwrap_or_default();
        let names: Vec<_> = assets::pages().into_iter().map(|p| p.0).collect();
        return Ok(json!(format!(
            "{start}\n\n## Pages\n\n{}",
            names.join("\n")
        )));
    };
    let (_, text) = assets::page(name).ok_or_else(|| {
        format!("There is no page `{name}`. Call space_docs without a page for the list.")
    })?;
    Ok(json!(text))
}

fn listed(spaces: &Spaces, place: &Place) -> Result<Vec<Listed>, String> {
    match spaces.work(Some(place), WorkOp::List)? {
        WorkReply::List { spaces } => Ok(spaces),
        other => Err(odd(&other)),
    }
}

fn list(spaces: &Spaces, place: &Place) -> Result<Value, String> {
    use kubiq_spaces::host::House;
    let running = spaces.running(place);
    let root = place.root.to_string();
    let rows = listed(spaces, place)?.into_iter().map(|s| {
        let rules = spaces.shared().rules(&s.id, Some(&root));
        json!({
            "path": s.path,
            "id": s.id,
            "name": s.name,
            "kind": s.kind,
            "enabled": rules.enabled,
            "running": running.contains(&s.path),
            "scopes": s.scopes.iter().map(|x| x.id()).collect::<Vec<_>>(),
            "scopes_off": rules.off.iter().filter(|o| s.scopes.contains(o)).map(|x| x.id()).collect::<Vec<_>>(),
            "error": s.error,
        })
    });
    Ok(json!({ "spaces": rows.collect::<Vec<_>>() }))
}

/// The space that `path` names: whole, in the project, or by its folder in `spaces/`.
fn find(spaces: &Spaces, place: &Place, path: &str) -> Result<Listed, String> {
    let given = Path::new(path);
    let folder = place.folder.clone().unwrap_or_default();
    let tries: Vec<PathBuf> = match given.is_absolute() {
        true => vec![given.into()],
        false => vec![folder.join(given), folder.join("spaces").join(given)],
    };
    let real: Vec<PathBuf> = tries.iter().filter_map(|p| p.canonicalize().ok()).collect();
    let all = listed(spaces, place)?;
    all.into_iter()
        .find(|s| real.iter().any(|r| r == Path::new(&s.path)))
        .ok_or_else(|| format!("`{path}` is no space. A space of the project is a folder in `spaces/` with a space.toml. space_list has them all."))
}

/// What a caller needs to know after a start.
fn status(spaces: &Spaces, place: &Place, path: &str, settled: bool) -> Value {
    let found = spaces.with_live(place, path, |_, live, _| {
        let console: Vec<_> = live.mirror.console.iter().rev().take(10).rev().collect();
        let status = match () {
            _ if !live.asks.is_empty() => "waits for the user",
            _ if live.mirror.crashed.is_some() => "stopped",
            _ if settled && live.mirror.ready => "ready",
            _ => "loading",
        };
        json!({
            "status": status,
            "reason": live.mirror.crashed,
            "asks": live.asks,
            "surfaces": live.mirror.surfaces.keys().collect::<Vec<_>>(),
            "console": console,
        })
    });
    found.unwrap_or_else(|| json!({ "status": "not running" }))
}

fn state(spaces: &Spaces, place: &Place, path: &str, part: &str) -> Result<Value, String> {
    let read = |mirror: &Mirror| match part {
        "surfaces" => Ok(json!(mirror.surfaces)),
        "layout" => Ok(
            json!({ "layout": mirror.layout, "commands": mirror.commands, "status": mirror.status }),
        ),
        "console" => Ok(json!({ "console": mirror.console, "toasts": mirror.toasts })),
        "all" => Ok(json!(mirror)),
        other => Err(format!(
            "`part` is surfaces, layout, console or all, not `{other}`"
        )),
    };
    let found = spaces.with_live(place, path, |_, live, _| read(&live.mirror));
    let value = found.ok_or("The space does not run. Start it with space_run.")??;
    let mut text = serde_json::to_string(&value).map_err(|e| e.to_string())?;
    if text.len() > ANSWER {
        let whole = text.len();
        let mut end = ANSWER;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str(&format!("\n… cut: {whole} bytes in all. Ask for one part."));
        return Ok(Value::String(text));
    }
    Ok(value)
}

fn act(spaces: &Spaces, place: &Place, path: &str, args: &Value) -> Result<Value, String> {
    let steps = args["steps"]
        .as_array()
        .ok_or("`steps` is a list of steps")?;
    if steps.len() > STEPS {
        return Err(format!("One call takes {STEPS} steps at most."));
    }
    for (i, step) in steps.iter().enumerate() {
        one(spaces, place, path, step).map_err(|why| format!("Step {}: {why}", i + 1))?;
    }
    Ok(status(spaces, place, path, true))
}

fn one(spaces: &Spaces, place: &Place, path: &str, step: &Value) -> Result<(), String> {
    let gone = "the space does not run. Start it with space_run";
    let (kind, body) = testing::parts(step)?;
    match kind {
        "wait" => {
            let ms = body.as_u64().ok_or("`wait` takes milliseconds")?;
            std::thread::sleep(Duration::from_millis(ms.min(LONGEST_WAIT)));
        }
        "kubiq" => {
            return Err(
                "the step `kubiq` is for a test, because a running space has the real Kubiq".into(),
            );
        }
        "answer" => return Err("a dialog of a running space is for the user to answer".into()),
        "expect" => {
            let end = Instant::now() + EXPECT;
            loop {
                let met =
                    spaces.with_live(place, path, |_, live, _| testing::met(&live.mirror, body));
                match met.ok_or(gone)? {
                    Ok(()) => return Ok(()),
                    Err(why) if Instant::now() >= end => return Err(why),
                    Err(_) => std::thread::sleep(Duration::from_millis(50)),
                }
            }
        }
        _ => {
            let sent = spaces.with_live(place, path, |id, live, client| {
                if !live.asks.is_empty() {
                    return Err(
                        "the space waits for the user, who must answer its card".to_string()
                    );
                }
                let request = testing::act(&live.mirror, id, step)?;
                if let Some(request) = request {
                    live.act(client, request);
                }
                Ok(())
            });
            sent.ok_or(gone)??;
            std::thread::sleep(SETTLE);
        }
    }
    Ok(())
}
