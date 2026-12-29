//! The `kubiq-spaces` server: write, check, test, run and pack a space, as tools of an agent
//! (`crate::spaces`).
//!
//! The agent writes files with its own tools, in its project. These tools do what a file cannot:
//! the guide, the engine's checks, a run without a window, and a run in the window of the user.
//! The agent and the user look at the same running space, so a picture (`space_screenshot`) comes
//! from that window and holds the space alone.
//!
//! **A tool never answers the consent card.** `space_run` says that the space waits for the user,
//! and a test gets only what the user has allowed for that space before
//! (`kubiq_spaces::testing::Setup::saved`).
//!
//! **Code of an agent runs only in a space that the agent can write** ([`own`]). A space of the
//! library can have powers that the user gave to the code in it, and other code must not borrow
//! them.
//!
//! The tools for the functions and the events of a running space are in `super::space_channel`.
//!
//! **No tool signs.** `space_pack` writes a package with no signature. A signed version keeps the
//! answers and the data of the one before, so only the user publishes (`WorkOp::Publish`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use kubiq_proto::ids::ProjectId;
use kubiq_proto::spaces::work::{Kind, Listed, Place as Home, Problem, Report, Severity};
use kubiq_proto::spaces::{WorkOp, WorkReply, manifest_edit};
use kubiq_spaces::mirror::Mirror;
use kubiq_spaces::proto::{ConsoleLine, Level};
use kubiq_spaces::{assets, testing};
use serde_json::{Value, json};

use super::ServiceReach;
use super::catalogue::KUBIQ_SPACES;
use super::registry::AgentFacts;
use crate::spaces::{Live, Place, Spaces, Went};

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
pub(super) const ANSWER: usize = 60_000;
/// How long the window has for a picture. It gives up by itself before that.
const PICTURE: Duration = Duration::from_secs(15);
/// The longest side of a picture in pixels: the usual one, and what an agent can ask for.
const SIDE: u64 = 1568;
const SIDES: (u64, u64) = (64, 4096);
/// How long the space has to end after `space_stop`.
const STOP: Duration = Duration::from_secs(10);
/// How long the code of `space_eval` has for its answer.
const EVAL: Duration = Duration::from_secs(10);
/// How long a space has to say what the Inspector shows.
const LOOK: Duration = Duration::from_secs(5);
/// The problems of one check, errors first.
const PROBLEMS: usize = 100;
/// The console lines of one `space_logs`: the usual number, and the most.
const LINES: u64 = 100;
const MOST_LINES: u64 = 500;

pub fn reach(spaces: Spaces) -> ServiceReach {
    ServiceReach {
        slug: KUBIQ_SPACES,
        call: Arc::new(move |tool, args, facts| call(&spaces, tool, args, facts)),
    }
}

pub(super) fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args[key].as_str().filter(|t| !t.trim().is_empty())
}

pub(super) fn need<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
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
    let shared = spaces.shared();
    let place = shared.place_of(project, Some(facts.cwd.clone()), Some(facts.key.clone()));
    let place = place.ok_or("This agent's project is not in the catalogue.")?;
    let work = |op| spaces.work(Some(&place), op);
    if let Some(done) = super::space_channel::call(spaces, &place, tool, args, facts) {
        return done;
    }
    match tool {
        "space_list" => list(spaces, &place),
        "space_new" => {
            let op = WorkOp::New {
                name: need(args, "name")?.into(),
                template: text(args, "template").unwrap_or("a2ui").into(),
                // The one place that the agent can write into.
                place: Home::Project,
            };
            match work(op)? {
                WorkReply::Space { space, .. } => Ok(json!({ "path": space.path, "id": space.id })),
                other => Err(odd(&other)),
            }
        }
        "space_check" | "space_test" | "space_pin_libs" | "space_pack" | "space_run"
        | "space_state" | "space_act" | "space_screenshot" | "space_stop" | "space_logs"
        | "space_eval" | "space_restart" | "space_devtools" => {
            let space = find(spaces, &place, need(args, "path")?)?;
            let path = space.path.clone();
            match tool {
                "space_check" => {
                    let op = match (text(args, "file"), args["text"].as_str()) {
                        (None, None) => WorkOp::Check { path },
                        (Some(file), Some(text)) => WorkOp::CheckText {
                            path,
                            file: file.into(),
                            text: text.into(),
                        },
                        _ => return Err("`file` and `text` go together: the path in the space, and the text to check in its place".into()),
                    };
                    match work(op)? {
                        WorkReply::Checked(report) => Ok(checked(&report)),
                        other => Err(odd(&other)),
                    }
                }
                "space_test" => {
                    mine(&space)?;
                    let file = text(args, "file").map(str::to_string);
                    let mut check = None;
                    if args["check"].as_bool().unwrap_or(true) {
                        let report = match work(WorkOp::Check { path: path.clone() })? {
                            WorkReply::Checked(report) => report,
                            other => return Err(odd(&other)),
                        };
                        // A bad test file fails as a case of its own, and the others still run.
                        let stops =
                            |p: &Problem| p.level == Severity::Error && !testing::is_test(&p.file);
                        if report.problems.iter().any(stops) {
                            return Ok(json!({
                                "passed": false,
                                "ran": false,
                                "reason": "The check has errors, so no test ran.",
                                "check": checked(&report),
                            }));
                        }
                        check = Some(checked(&report));
                    }
                    match work(WorkOp::Test { path, file })? {
                        WorkReply::Tested(report) => {
                            let mut answer = json!({
                                "passed": report.failed() == 0,
                                "ran": true,
                                "failed": report.failed(),
                                "cases": report.cases,
                            });
                            if let Some(check) = check {
                                answer["check"] = check;
                            }
                            Ok(answer)
                        }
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
                "space_restart" => {
                    mine(&space)?;
                    restart(spaces, &place, &path)
                }
                "space_devtools" => {
                    mine(&space)?;
                    devtools(spaces, &place, &path, args)
                }
                "space_state" => {
                    mine(&space)?;
                    state(spaces, &place, &path, text(args, "part").unwrap_or("all"))
                }
                "space_screenshot" => {
                    mine(&space)?;
                    screenshot(spaces, &place, &path, args)
                }
                "space_stop" => {
                    mine(&space)?;
                    match spaces.stop(&place, &path, STOP) {
                        Some(true) => Ok(json!({ "status": "stopped" })),
                        None => Ok(json!({ "status": "not running" })),
                        Some(false) => Err(format!(
                            "Not stopped after {} s. Call space_state to see the state.",
                            STOP.as_secs()
                        )),
                    }
                }
                "space_logs" => {
                    mine(&space)?;
                    let ask = Ask::read(args)?;
                    let running = spaces.with_live(&place, &path, |_, live, _| {
                        logs(live, word(live, true), &ask)
                    });
                    let ended =
                        || spaces.with_ended(&place, &path, |live| logs(live, "not running", &ask));
                    running.or_else(ended).ok_or_else(|| {
                        "Not running, and no console is left. Start the space with space_run."
                            .into()
                    })
                }
                "space_eval" => {
                    own(&space)?;
                    let code = need(args, "code")?.to_string();
                    Ok(match spaces.eval(&place, &path, code, EVAL)? {
                        Ok(value) => json!({ "value": value }),
                        Err(error) => json!({ "error": error }),
                    })
                }
                _ => {
                    mine(&space)?;
                    act(spaces, &place, &space, args)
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
        _ => Err("Not available: only spaces of your project and of the library are. Make your own with space_new.".into()),
    }
}

/// An agent runs code of its own only in a space of its project, whose files it can write. There
/// the user allows what the agent wrote. A space of the library can have powers that the user gave
/// to other code.
fn own(space: &Listed) -> Result<(), String> {
    match space.kind {
        Kind::Project => Ok(()),
        _ => Err("Not allowed: code runs only in a space of your project. This space is outside it, and can have permissions that the user gave to other code.".into()),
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
pub(super) fn find(spaces: &Spaces, place: &Place, path: &str) -> Result<Listed, String> {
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
        .ok_or_else(|| format!("`{path}` is no space. A space of the project is a folder in `spaces/` with a space.toml, or the project itself, which is `.`. space_list has them all."))
}

/// How a running space goes, in the words of the answers.
pub(super) fn word(live: &Live, settled: bool) -> &'static str {
    match () {
        _ if !live.asks.is_empty() => "waits for the user",
        _ if live.mirror.crashed.is_some() => "stopped",
        _ if settled && live.mirror.ready => "ready",
        _ => "loading",
    }
}

/// The answer of a check. An agent that made many errors reads the first ones.
fn checked(report: &Report) -> Value {
    let errors = report.errors();
    let all = report.problems.len();
    json!({
        "ok": errors == 0,
        "errors": errors,
        "warnings": all - errors,
        "problems": report.problems.iter().take(PROBLEMS).collect::<Vec<_>>(),
        "more": all.saturating_sub(PROBLEMS),
        "api": report.api,
        "modules": report.modules,
        "permissions": report.permissions,
    })
}

/// Start a running space again. The console lines are the ones since then.
fn restart(spaces: &Spaces, place: &Place, path: &str) -> Result<Value, String> {
    let done = spaces.restart(place, path, START);
    let done = done.ok_or("Not running. Start the space with space_run.")?;
    let ask = Ask {
        level: 0,
        after: Some((done.run, done.line)),
        limit: LINES as usize,
    };
    let settled = !matches!(done.went, Went::Late);
    let read = |live: &Live| {
        let console = logs(live, "", &ask);
        json!({
            "status": word(live, settled),
            "reason": live.mirror.crashed,
            "asks": live.asks,
            "cursor": console["cursor"],
            "more": console["more"],
            "lines": console["lines"],
        })
    };
    let answer = spaces.with_live(place, path, |_, live, _| read(live));
    let mut answer = answer.unwrap_or_else(|| json!({ "status": "not running" }));
    if let Went::Kept(why) = done.went {
        answer["status"] = json!("not restarted");
        answer["reason"] = json!(format!("{why}. The version of before still runs."));
    }
    Ok(answer)
}

/// What the developer tools of the window show, read from the host. No tab of the user changes.
fn devtools(spaces: &Spaces, place: &Place, path: &str, args: &Value) -> Result<Value, String> {
    let part = text(args, "part").unwrap_or("summary");
    let live = |read: &dyn Fn(&Live) -> Value| {
        let found = spaces.with_live(place, path, |_, live, _| read(live));
        found.ok_or("Not running. Start the space with space_run.")
    };
    let look = || -> Result<Value, String> {
        // The runtime of a space that stopped is gone, and its card has none yet.
        if let Some(why) = spaces
            .with_live(place, path, |_, live, _| live.refuses())
            .ok_or("Not running. Start the space with space_run.")?
        {
            return Err(why);
        }
        spaces.look(place, path, LOOK)
    };
    let errors = |live: &Live| {
        let bad = |l: &&ConsoleLine| weight(l.level) == 3;
        let mut last: Vec<_> = live
            .mirror
            .console
            .iter()
            .filter(bad)
            .rev()
            .take(20)
            .collect();
        last.reverse();
        json!({
            "status": word(live, true),
            "reason": live.mirror.crashed,
            "errors": live.mirror.console.iter().filter(bad).count(),
            "last": last,
        })
    };
    match part {
        "errors" => Ok(live(&errors)?),
        "messages" => {
            let after = cursor(args)?;
            let limit = args["limit"].as_u64().unwrap_or(LINES).clamp(1, MOST_LINES) as usize;
            Ok(live(&|live| {
                let from = after.map(|(run, n)| if run == live.run { n } else { 0 });
                let (messages, next, rest) = live.trace.since(from, limit, ANSWER);
                json!({
                    "status": word(live, true),
                    "cursor": format!("{}:{next}", live.run),
                    "opened_again": after.is_some_and(|(run, _)| run != live.run),
                    (if from.is_some() { "more" } else { "earlier" }): rest,
                    "messages": messages,
                })
            })?)
        }
        "stats" => {
            let mut found = look()?;
            Ok(found["stats"].take())
        }
        "inspector" => {
            let mut found = look()?;
            if let Some(all) = found.as_object_mut() {
                all.remove("stats");
            }
            whole(found, "Use space_state for the content of the surfaces.")
        }
        "summary" => {
            let mut answer = live(&|live| {
                let mut answer = errors(live);
                answer["asks"] = json!(live.asks);
                answer["starts"] = json!(live.starts);
                answer["surfaces"] = json!(live.mirror.surfaces.keys().collect::<Vec<_>>());
                answer["messages"] = json!(live.trace.count());
                answer
            })?;
            // A space that hangs or that stopped still has the rest.
            match look() {
                Ok(found) => {
                    let s = &found["stats"];
                    answer["stats"] = json!({
                        "memory": s["memory"],
                        "memoryLimit": s["memoryLimit"],
                        "cpuPercent": s["host"]["cpuPercent"],
                        "busy": s["worker"]["busy"],
                        "stepP95Us": s["worker"]["stepP95Us"],
                        "longestUs": s["longestUs"],
                        "timers": s["timers"],
                        "pendingCalls": found["pendingCalls"],
                    });
                }
                Err(why) => answer["stats"] = json!(why),
            }
            Ok(answer)
        }
        other => Err(format!(
            "`part` is summary, messages, stats, inspector or errors, not `{other}`"
        )),
    }
}

/// A value, or the start of its text when it is longer than one answer.
fn whole(value: Value, hint: &str) -> Result<Value, String> {
    let mut text = serde_json::to_string(&value).map_err(|e| e.to_string())?;
    if text.len() <= ANSWER {
        return Ok(value);
    }
    let size = text.len();
    let mut end = ANSWER;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.push_str(&format!("\n… cut: {size} bytes in all. {hint}"));
    Ok(Value::String(text))
}

/// What a caller needs to know after a start.
fn status(spaces: &Spaces, place: &Place, path: &str, settled: bool) -> Value {
    let found = spaces.with_live(place, path, |_, live, _| {
        let console: Vec<_> = live.mirror.console.iter().rev().take(10).rev().collect();
        json!({
            "status": word(live, settled),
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
    let value = found.ok_or("Not running. Start the space with space_run.")??;
    whole(value, "Ask for one part.")
}

fn screenshot(spaces: &Spaces, place: &Place, path: &str, args: &Value) -> Result<Value, String> {
    let view = text(args, "view").map(str::to_string);
    let max = args["max"].as_u64().unwrap_or(SIDE);
    let max = max.clamp(SIDES.0, SIDES.1) as u32;
    let what = match &view {
        Some(view) => format!("The view `{view}`"),
        None => "The whole space".into(),
    };
    let picture = spaces.picture(place, path, view, max, PICTURE)?;
    let mut says = vec![format!(
        "{what}: {} \u{d7} {} pixels, {:.2} pixels of the picture for each logical pixel.",
        picture.width, picture.height, picture.scale
    )];
    says.extend(picture.notes);
    let png = base64::engine::general_purpose::STANDARD.encode(&picture.png);
    Ok(json!({ "png_base64": png, "text": says.join(" ") }))
}

/// The place that `after` names: the number of a space, and the next line or event of it.
pub(super) fn cursor(args: &Value) -> Result<Option<(u64, u64)>, String> {
    let read = |t: &str| {
        let (id, next) = t.split_once(':')?;
        Some((id.parse().ok()?, next.parse().ok()?))
    };
    let bad = "`after` is the `cursor` of an answer before this one";
    let after = text(args, "after").map(|t| read(t).ok_or(bad));
    Ok(after.transpose()?)
}

/// What `space_logs` asks for.
struct Ask {
    level: u8,
    after: Option<(u64, u64)>,
    limit: usize,
}

impl Ask {
    fn read(args: &Value) -> Result<Ask, String> {
        let level = match text(args, "level").unwrap_or("debug") {
            "debug" => 0,
            "info" => 1,
            "warn" => 2,
            "error" => 3,
            other => {
                return Err(format!(
                    "`level` is debug, info, warn or error, not `{other}`"
                ));
            }
        };
        let limit = args["limit"].as_u64().unwrap_or(LINES);
        Ok(Ask {
            level,
            after: cursor(args)?,
            limit: limit.clamp(1, MOST_LINES) as usize,
        })
    }
}

fn weight(level: Level) -> u8 {
    match level {
        Level::Debug => 0,
        Level::Info | Level::System | Level::Eval => 1,
        Level::Warn => 2,
        Level::Error => 3,
    }
}

/// The console of a space, the oldest line first. A cursor is the number of the run and of the
/// next line. Without a cursor the answer has the newest lines, and with one the lines after it.
fn logs(live: &Live, status: &str, ask: &Ask) -> Value {
    let end = live.dropped + live.mirror.console.len() as u64;
    // The space was opened again, so the cursor says nothing about this console.
    let after = ask.after.map(|(of, line)| match of == live.run {
        true => line.min(end),
        false => 0,
    });
    let from = after.unwrap_or(0);
    let numbered = (live.dropped..).zip(&live.mirror.console);
    let rows: Vec<_> = numbered
        .filter(|(n, line)| *n >= from && weight(line.level) >= ask.level)
        .map(|(n, line)| (n, json!(line)))
        .collect();
    let all = rows.len();
    let mut room = ANSWER;
    let mut first = true;
    let mut fits = |row: &(u64, Value)| {
        let size = row.1.to_string().len();
        let fits = first || size <= room;
        first = false;
        room = room.saturating_sub(size);
        fits
    };
    let taken: Vec<_> = match after {
        Some(_) => rows
            .into_iter()
            .take(ask.limit)
            .take_while(|row| fits(row))
            .collect(),
        None => {
            let newest = rows.into_iter().rev().take(ask.limit);
            let mut newest: Vec<_> = newest.take_while(|row| fits(row)).collect();
            newest.reverse();
            newest
        }
    };
    let left = all - taken.len();
    let (earlier, later) = match after {
        Some(_) => (0, left),
        None => (left, 0),
    };
    let next = match (later, taken.last()) {
        (1.., Some((n, _))) => n + 1,
        _ => end,
    };
    json!({
        "status": status,
        "reason": live.mirror.crashed,
        "cursor": format!("{}:{next}", live.run),
        // Gone before anyone read them, because the copy holds only so many.
        "dropped": live.dropped.saturating_sub(from),
        "earlier": earlier,
        "more": later,
        "opened_again": ask.after.is_some_and(|(of, _)| of != live.run),
        "lines": taken.into_iter().map(|(_, line)| line).collect::<Vec<_>>(),
    })
}

fn act(spaces: &Spaces, place: &Place, space: &Listed, args: &Value) -> Result<Value, String> {
    let steps = args["steps"]
        .as_array()
        .ok_or("`steps` is a list of steps")?;
    if steps.len() > STEPS {
        return Err(format!("One call takes {STEPS} steps at most."));
    }
    let path = &space.path;
    for (i, step) in steps.iter().enumerate() {
        let evals = testing::parts(step).is_ok_and(|(kind, _)| kind == "eval");
        let may = if evals { own(space) } else { Ok(()) };
        may.and_then(|_| one(spaces, place, path, step))
            .map_err(|why| format!("Step {}: {why}", i + 1))?;
    }
    Ok(status(spaces, place, path, true))
}

fn one(spaces: &Spaces, place: &Place, path: &str, step: &Value) -> Result<(), String> {
    let gone = "not running. Start the space with space_run";
    let (kind, body) = testing::parts(step)?;
    match kind {
        "wait" => {
            let ms = body.as_u64().ok_or("`wait` takes milliseconds")?;
            std::thread::sleep(Duration::from_millis(ms.min(LONGEST_WAIT)));
        }
        "kubiq" => {
            return Err(
                "the step `kubiq` is only for a test. A running space uses the real Kubiq".into(),
            );
        }
        "answer" => return Err("only the user answers a dialog of a running space".into()),
        "pick" => {
            return Err("only the user selects something for a running space".into());
        }
        "start" => return Err("only the user starts an agent for a running space".into()),
        "confirm" => return Err("only the user confirms a step of a running space".into()),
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
                if !live.asks.is_empty()
                    && let Some(why) = live.refuses()
                {
                    return Err(why);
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
