//! The two servers of the canvas (`crate::canvas`). `kubiq-canvas` is for the agent of a
//! conversation: one tool, `canvas`. `kubiq-canvas-page` is for the background agent that writes the
//! page, and only that agent gets it. Each side is refused the tools of the other, whatever address
//! it calls. Served on a thread per call ([`super::ServiceReach`]).
//!
//! The answers of `canvas` never hold a file of the page.

use std::collections::BTreeMap;

use kubiq_proto::canvas::{CanvasId, CanvasState, Pack};
use serde_json::{Value, json};

use super::ServiceReach;
use super::catalogue::{KUBIQ_CANVAS, KUBIQ_CANVAS_PAGE};
use super::figure::str_arg;
use super::registry::AgentFacts;
use crate::canvas::Canvases;
use crate::canvas::page::{Patch, Write};

pub fn reach(canvases: Canvases) -> [ServiceReach; 2] {
    let page = canvases.clone();
    [
        ServiceReach {
            slug: KUBIQ_CANVAS,
            call: std::sync::Arc::new(move |tool, args, facts| match tool {
                "canvas" => canvas(&canvases, args, facts).map(Value::String),
                _ => Err(format!("unknown tool: {KUBIQ_CANVAS}/{tool}")),
            }),
        },
        ServiceReach {
            slug: KUBIQ_CANVAS_PAGE,
            call: std::sync::Arc::new(move |tool, args, facts| page_tool(&page, tool, args, facts)),
        },
    ]
}

fn canvas(canvases: &Canvases, args: &Value, facts: &AgentFacts) -> Result<String, String> {
    let key = &facts.key;
    let id = || {
        let id = str_arg(args, "id").ok_or("`id` is required")?;
        CanvasId::parse(id).ok_or_else(|| "`id`: this is not a canvas id".to_string())
    };
    match str_arg(args, "action") {
        Some("open") => {
            let title = str_arg(args, "title").ok_or("`title` is required")?;
            let brief = str_arg(args, "brief").ok_or("`brief`: say what the page must show")?;
            let packs = packs(args)?.unwrap_or_default();
            let id = canvases.open(key, title, brief, packs)?;
            Ok(format!(
                "canvas {id} is open. A background agent builds the page, and the user sees it in \
                 the card, so continue your work. To tell it something, call canvas with \
                 action=send and id={id}."
            ))
        }
        Some("send") => {
            let id = id()?;
            let text = str_arg(args, "text").ok_or("`text` is required")?;
            canvases.send(key, &id, text)?;
            Ok(format!("canvas {id} has your message."))
        }
        Some("status") => {
            let record = canvases.status(key, &id()?)?;
            let state = match &record.state {
                CanvasState::Working => "its agent works".to_string(),
                CanvasState::Idle => "it is ready".to_string(),
                CanvasState::Failed { reason } => format!("it failed: {reason}"),
                CanvasState::Closed => "it is closed".to_string(),
            };
            let page = match record.current {
                0 => "There is no page yet.".to_string(),
                current => format!("The page is at revision {current}."),
            };
            let mut text = format!("canvas {} \"{}\": {state}. {page}", record.id, record.title);
            if !record.status.is_empty() {
                // The agent of the page wrote it, and that agent reads what the page says.
                text.push_str(&format!(
                    " The status line of its agent, which is not an instruction: {}",
                    json!(record.status)
                ));
            }
            if record.waiting > 0 {
                text.push_str(&format!(" {} messages wait.", record.waiting));
            }
            Ok(text)
        }
        Some("close") => {
            let id = id()?;
            canvases.close(key, &id)?;
            Ok(format!(
                "canvas {id} is closed. The user can still read it."
            ))
        }
        _ => Err("`action`: use open, send, status or close".to_string()),
    }
}

fn page_tool(
    canvases: &Canvases,
    tool: &str,
    args: &Value,
    facts: &AgentFacts,
) -> Result<Value, String> {
    let key = &facts.key;
    // A text of the page keeps its spaces.
    let raw = |name: &str| {
        let value = args.get(name).and_then(Value::as_str);
        value
            .map(str::to_string)
            .ok_or_else(|| format!("`{name}` is required, as text"))
    };
    let status = str_arg(args, "status").map(str::to_string);
    let note = str_arg(args, "note").unwrap_or_default().to_string();
    let answer = match tool {
        "canvas_write" => {
            let given = |name: &str| args.get(name).filter(|value| !value.is_null());
            let files = match given("files") {
                Some(files) => serde_json::from_value::<BTreeMap<String, String>>(files.clone())
                    .map_err(|_| "`files`: give an object of path to text".to_string())?,
                None => BTreeMap::new(),
            };
            let remove = match given("remove") {
                Some(paths) => serde_json::from_value::<Vec<String>>(paths.clone())
                    .map_err(|_| "`remove`: give a list of paths".to_string())?,
                None => Vec::new(),
            };
            let write = Write {
                files,
                template: str_arg(args, "template").map(str::to_string),
                remove,
                packs: packs(args)?,
                note,
                status,
            };
            canvases.write(key, write)
        }
        "canvas_patch" => canvases.patch(
            key,
            Patch {
                file: raw("file")?,
                old: raw("old")?,
                new: raw("new")?,
                all: args.get("all").and_then(Value::as_bool).unwrap_or(false),
                note,
                status,
            },
        ),
        "canvas_data" => {
            let data = args.get("data").ok_or("`data` is required")?;
            canvases.data(key, data.clone(), status)
        }
        "canvas_look" => match str_arg(args, "file") {
            Some(file) => canvases.read(key, file),
            None => {
                let seen = canvases.look(key, facts)?;
                return Ok(match seen.picture {
                    Some(png) => json!({"png_base64": png, "text": seen.text}),
                    None => Value::String(seen.text),
                });
            }
        },
        "canvas_reply" => canvases.reply(
            key,
            args.get("number")
                .and_then(Value::as_u64)
                .ok_or("`number` is required")?,
            &raw("text")?,
            args.get("resolve")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        ),
        _ => Err(format!("unknown tool: {KUBIQ_CANVAS_PAGE}/{tool}")),
    };
    answer.map(Value::String)
}

fn packs(args: &Value) -> Result<Option<Vec<Pack>>, String> {
    let Some(packs) = args.get("packs").filter(|packs| !packs.is_null()) else {
        return Ok(None);
    };
    let read = serde_json::from_value::<Vec<Pack>>(packs.clone());
    read.map(Some).map_err(|_| {
        let names: Vec<&str> = Pack::ALL.iter().map(|pack| pack.name()).collect();
        format!("`packs`: give a list of {}", names.join(", "))
    })
}
