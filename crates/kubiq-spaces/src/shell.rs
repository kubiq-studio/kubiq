//! `shell`: lines of the shell that the manifest writes down. A parameter becomes a variable of that
//! shell and is never a part of the text, so a value cannot become a command.

use serde_json::Value;

use crate::grants::shell_key;
use crate::manifest::{Proc, Shell, arg_pattern};
use crate::powers::{self, CallError, Env, text};
use crate::programs::Ready;

/// By its full path, so nothing in `PATH` can stand in its place.
const SH: &str = "/bin/sh";

/// The variables of the shell, each with its value.
pub(crate) type Variables = Vec<(String, String)>;

/// The line of a call and the variables of its parameters, when the manifest and the user allow
/// exactly this. `stream` is for `shell.spawn`.
pub(crate) fn row<'a>(
    env: &'a Env,
    args: &Value,
    stream: bool,
) -> Result<(&'a Shell, Variables), CallError> {
    let name = text(args, "name")?;
    let rows = &env.manifest.permissions.shell;
    let Some(spec) = rows.iter().find(|s| s.name == name) else {
        let shown = crate::runtime::cut(&name, 64);
        return Err(CallError::not_granted(
            "shell",
            format!(
                "shell: not allowed in the manifest: the command `{shown}`. Add `[[permissions.shell]]` with `name = \"{shown}\"` and `command` to space.toml."
            ),
        ));
    };
    if !env.grants.allowed(&shell_key(&name)) {
        return Err(CallError::denied(
            "shell",
            format!("shell: the command `{name}` was denied by the user."),
        ));
    }
    if stream && !spec.stream {
        return Err(CallError::not_granted(
            "shell",
            format!(
                "shell: not allowed in the manifest: `{name}` with no time limit. Add `stream = true` to its entry in space.toml, or use `shell.run`."
            ),
        ));
    }
    let given = match args.get("params") {
        None | Some(Value::Null) => Default::default(),
        Some(Value::Object(map)) => map.clone(),
        Some(_) => return Err(CallError::fail("shell: `params` must be an object.")),
    };
    if let Some(name) = given.keys().find(|k| !spec.params.contains_key(*k)) {
        return Err(CallError::fail(format!(
            "shell: the command has no parameter `{}`.",
            crate::runtime::cut(name, 64)
        )));
    }
    let mut variables = Vec::new();
    for (param, expr) in &spec.params {
        let value = match given.get(param) {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Number(n)) => n.to_string(),
            None => {
                return Err(CallError::fail(format!(
                    "shell: the parameter `{param}` is missing."
                )));
            }
            Some(_) => {
                return Err(CallError::fail(format!(
                    "shell: the parameter `{param}` must be a string or a number."
                )));
            }
        };
        if value.contains('\0') {
            return Err(CallError::fail("shell: a parameter holds a NUL."));
        }
        let re = arg_pattern(expr)
            .map_err(|e| CallError::fail(format!("shell: bad expression `{expr}`: {e}")))?;
        if !re.is_match(&value) {
            return Err(CallError::not_granted(
                "shell",
                format!("shell: the value of `{param}` does not match `{expr}`."),
            ));
        }
        variables.push((param.clone(), value));
    }
    Ok((spec, variables))
}

/// The shell with the line of the manifest, ready to start as a program of `proc` does: the same clean
/// environment, folder and group. The values are in its variables only.
fn prepare(env: &Env, spec: &Shell, variables: Variables) -> Result<Ready, CallError> {
    if cfg!(not(unix)) {
        return Err(CallError::fail(
            "shell: the lines of the shell are not on Windows yet.",
        ));
    }
    let row = Proc {
        name: spec.name.clone(),
        program: SH.into(),
        env: spec.env.clone(),
        ..Proc::default()
    };
    let mut command = powers::proc_command(env, &row, &["-c".into(), spec.command.clone()]);
    command.envs(variables);
    Ok(Ready {
        name: row.name,
        program: row.program,
        command,
    })
}

pub(crate) fn run(env: &Env, op: &str, args: &Value) -> Result<Value, CallError> {
    match op {
        "shell.run" => {
            let (spec, variables) = row(env, args, false)?;
            let ready = prepare(env, spec, variables)?;
            powers::run_to_end(ready, spec.timeout_ms, args).map_err(|mut e| {
                // The runner is the one of `proc`, and the author looks for `shell`.
                if let Some(rest) = e.message.strip_prefix("proc:") {
                    e.message = format!("shell:{rest}");
                }
                e
            })
        }
        _ => Err(CallError::fail(format!("unknown call `{op}`"))),
    }
}

/// The program of `shell.spawn`. `programs.rs` runs it as it runs one of `proc.spawn`.
pub(crate) fn ready(env: &Env, args: &Value) -> Result<Ready, CallError> {
    let (spec, variables) = row(env, args, true)?;
    prepare(env, spec, variables)
}
