//! The `kubiq-cli` server and the command behind it: `kubiq mcp-tool`, which calls the tools of a
//! run's own Kubiq servers from its shell (`D326`).
//!
//! A script, or a subagent of a harness, often has no MCP connection. A definition that names
//! `kubiq-cli` gets four environment variables in each run ([`env`]), and the command reads them.
//! It is a client of the same listener, with the bearer token of the run, so each rule of a tool
//! call holds and the call is the agent's own. Without the server, a run gets none of the variables.

use std::io::{Read, Write};
use std::sync::Arc;

use serde_json::{Value, json};

use super::ServiceReach;
use super::catalogue::KUBIQ_CLI;

/// The hidden subcommand of the Kubiq executable.
pub const SUBCOMMAND: &str = "mcp-tool";

/// The path of the executable.
pub const EXE_VAR: &str = "KUBIQ_CLI";
/// The listener's address for this run: a server's name follows it.
pub const URL_VAR: &str = "KUBIQ_CLI_URL";
/// The bearer of the run. Its name has no word that a harness filters out of the environment of
/// its shell.
pub const AUTH_VAR: &str = "KUBIQ_CLI_AUTH";
/// The servers of the run, with a comma between them.
pub const SERVERS_VAR: &str = "KUBIQ_CLI_SERVERS";

/// All of them. A launch removes them first, or a Kubiq that an agent started would give the
/// token of that agent to its own runs.
pub const VARS: [&str; 4] = [EXE_VAR, URL_VAR, AUTH_VAR, SERVERS_VAR];

const USAGE: &str = "\
Call the tools of your Kubiq servers from a shell, with the environment of this run:

\"$KUBIQ_CLI\" mcp-tool                             lists your servers
\"$KUBIQ_CLI\" mcp-tool <server>                    lists the tools of a server
\"$KUBIQ_CLI\" mcp-tool <server>.<tool>             shows what a tool does and its arguments
\"$KUBIQ_CLI\" mcp-tool <server>.<tool> '<json>'    calls it. With - for the json, it reads standard input

The exit code is 0 for a result, 1 for a refused or failed call, and 2 for a wrong command. A call \
is your own call: the rules and the approvals are the same. An answer that comes \"as your next \
message\" goes to you and not to the script.";

/// The server. Its one tool says how to use the command.
pub fn reach() -> ServiceReach {
    ServiceReach {
        slug: KUBIQ_CLI,
        call: Arc::new(|tool, _, _| match tool {
            "how_to_call" => Ok(Value::String(USAGE.to_string())),
            other => Err(format!("unknown tool: {other}")),
        }),
    }
}

/// What a run gets in its environment. Nothing when its servers do not include `kubiq-cli`.
pub fn env(url: &str, token: &str, servers: &[String]) -> Vec<(String, String)> {
    if !servers.iter().any(|it| it == KUBIQ_CLI) {
        return Vec::new();
    }
    let Ok(exe) = std::env::current_exe() else {
        return Vec::new();
    };
    let rest: Vec<&str> =
        servers.iter().map(String::as_str).filter(|it| *it != KUBIQ_CLI).collect();
    [
        (EXE_VAR, exe.to_string_lossy().into_owned()),
        (URL_VAR, url.to_string()),
        (AUTH_VAR, token.to_string()),
        (SERVERS_VAR, rest.join(",")),
    ]
    .map(|(name, value)| (name.to_string(), value))
    .to_vec()
}

/// Run the command. Answers the exit code.
pub fn run(args: &[String]) -> i32 {
    let var = |name| std::env::var(name).unwrap_or_default();
    let line = Line {
        url: var(URL_VAR),
        token: var(AUTH_VAR),
        servers: var(SERVERS_VAR)
            .split(',')
            .filter(|it| !it.is_empty())
            .map(str::to_string)
            .collect(),
    };
    match line.answer(args, &mut std::io::stdin()) {
        Ok(text) => {
            // A reader such as `head` can close the pipe early.
            let _ = writeln!(std::io::stdout(), "{text}");
            0
        }
        Err((code, why)) => {
            eprintln!("{why}");
            code
        }
    }
}

pub(super) struct Line {
    pub(super) url: String,
    pub(super) token: String,
    pub(super) servers: Vec<String>,
}

/// The exit code, and why.
type Failure = (i32, String);

impl Line {
    pub(super) fn answer(&self, args: &[String], input: &mut dyn Read) -> Result<String, Failure> {
        let wrong = |why: String| (2, why);
        if self.url.is_empty() || self.token.is_empty() {
            return Err(wrong(format!(
                "kubiq: {SUBCOMMAND} works only in the run of an agent whose definition has the \
                 {KUBIQ_CLI} server"
            )));
        }
        let (target, arguments) = match args {
            [] => return Ok(self.servers.join("\n")),
            [help] if matches!(help.as_str(), "-h" | "--help" | "help") => {
                return Ok(USAGE.to_string());
            }
            [target] => (target, None),
            [target, arguments] => (target, Some(arguments)),
            _ => return Err(wrong(format!("kubiq: too many arguments\n\n{USAGE}"))),
        };
        let (server, tool) = match target.split_once('.') {
            Some((server, tool)) => (server, Some(tool)),
            None => (target.as_str(), None),
        };
        if !self.servers.iter().any(|it| it == server) {
            return Err(wrong(format!(
                "kubiq: this run has no server '{server}'. It has: {}",
                self.servers.join(", ")
            )));
        }
        match (tool, arguments) {
            (None, None) => Ok(self
                .tools(server)?
                .iter()
                .map(|tool| format!("{server}.{}  {}", text(tool, "name"), first_sentence(tool)))
                .collect::<Vec<_>>()
                .join("\n")),
            (None, Some(_)) => Err(wrong(format!("kubiq: name a tool, as {server}.<tool>"))),
            (Some(name), None) => {
                let tools = self.tools(server)?;
                let tool = tools.iter().find(|it| text(it, "name") == name).ok_or_else(|| {
                    let names: Vec<&str> = tools.iter().map(|it| text(it, "name")).collect();
                    wrong(format!("kubiq: {server} has no tool '{name}'. It has: {}", names.join(", ")))
                })?;
                let schema = serde_json::to_string_pretty(&tool["inputSchema"]).unwrap_or_default();
                Ok(format!("{}\n\n{schema}", text(tool, "description")))
            }
            (Some(name), Some(arguments)) => {
                let mut read = String::new();
                let arguments = match arguments.as_str() {
                    "-" => {
                        input
                            .read_to_string(&mut read)
                            .map_err(|error| wrong(format!("kubiq: standard input: {error}")))?;
                        &read
                    }
                    given => given,
                };
                let arguments: Value = serde_json::from_str(arguments)
                    .ok()
                    .filter(Value::is_object)
                    .ok_or_else(|| wrong("kubiq: the arguments must be one JSON object".into()))?;
                self.call(server, name, arguments)
            }
        }
    }

    fn tools(&self, server: &str) -> Result<Vec<Value>, Failure> {
        let mut result = self.post(server, "tools/list", json!({}))?;
        match result["tools"].take() {
            Value::Array(tools) => Ok(tools),
            _ => Ok(Vec::new()),
        }
    }

    fn call(&self, server: &str, tool: &str, arguments: Value) -> Result<String, Failure> {
        let params = json!({"name": tool, "arguments": arguments});
        let result = self.post(server, "tools/call", params)?;
        let said = result["content"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|part| match part["type"].as_str() {
                Some("text") => text(part, "text").to_string(),
                kind => format!("({}: not shown here)", kind.unwrap_or("content")),
            })
            .collect::<Vec<_>>()
            .join("\n");
        match result["isError"].as_bool() {
            Some(true) => Err((1, said)),
            _ => Ok(said),
        }
    }

    /// One request to the listener, which keeps nothing between two of them.
    fn post(&self, server: &str, method: &str, params: Value) -> Result<Value, Failure> {
        let failed = |why: String| (1, format!("kubiq: {why}"));
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let answer = super::relay::agent()
            .post(&format!("{}/{server}", self.url))
            .set("Authorization", &format!("Bearer {}", self.token))
            .set("Accept", "application/json")
            .set("Content-Type", "application/json")
            .send_string(&body.to_string());
        let answer = match answer {
            Ok(answer) => answer,
            Err(ureq::Error::Status(401 | 404, _)) => {
                return Err(failed("the run of this agent has ended".to_string()));
            }
            Err(error) => return Err(failed(format!("Kubiq did not answer: {error}"))),
        };
        // A large result is a table or a file, so there is no limit here.
        let mut body = String::new();
        answer
            .into_reader()
            .read_to_string(&mut body)
            .map_err(|error| failed(error.to_string()))?;
        let mut answer: Value =
            serde_json::from_str(&body).map_err(|error| failed(error.to_string()))?;
        match answer["error"]["message"].as_str() {
            Some(why) => Err(failed(why.to_string())),
            None => Ok(answer["result"].take()),
        }
    }
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}

fn first_sentence(tool: &Value) -> &str {
    let all = text(tool, "description");
    all.split_once(". ").map_or(all, |(first, _)| first)
}
