//! The environment a planned launch starts from: the layers of the proposal's merge order that
//! the `user` kind can honour today.
//!
//! 1. Kubiq's own environment
//! 2. The captured login-shell environment, when the instance's source is Login shell
//! 5. The instance's variables
//! 6. The item's variables
//! 7. The variables the kind sets (in [`super::ExecKind::plan`])
//! 8. The variables the channel sets
//!
//! Layer 3 (redaction) belongs to `isol8`. Layer 4 (`environment.toml`) applies to confined agents
//! today and is not added to a `user` launch, which would change what a tool pane sees.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use kubiq_proto::exec::{EnvSource, ExecInstance};

/// Variables that belong to the probe's shell and not to the user.
const PROBE_ONLY: &[&str] = &[
    "SHLVL",
    "PWD",
    "OLDPWD",
    "_",
    "PS1",
    "PS2",
    "PS3",
    "PS4",
    "PROMPT",
    "RPROMPT",
    "TERM_SESSION_ID",
];

/// The inherited layers: Kubiq's own environment, and the login shell's over it when `source`
/// asks for it. A login shell that could not be asked adds nothing.
pub fn inherited(source: EnvSource) -> BTreeMap<String, String> {
    let mut env: BTreeMap<String, String> = std::env::vars().collect();
    if source == EnvSource::LoginShell
        && let Some(login) = login_shell()
    {
        env.extend(login.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    env
}

/// The instance's layers under the item's: inherited, then the instance's variables, then
/// `item`. The kind's and the channel's layers are added by the caller after the kind's plan.
pub fn compose(
    instance: &ExecInstance,
    item: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut env = inherited(instance.source);
    env.extend(instance.vars.iter().map(|(k, v)| (k.clone(), v.clone())));
    env.extend(item.iter().map(|(k, v)| (k.clone(), v.clone())));
    env
}

/// The environment a login shell of the user has, asked once per process: `$SHELL -l -c 'env -0'`,
/// with the runner budget. `None` off unix, with no `SHELL`, or when the probe fails.
pub fn login_shell() -> Option<&'static BTreeMap<String, String>> {
    static CAPTURED: OnceLock<Option<BTreeMap<String, String>>> = OnceLock::new();
    CAPTURED.get_or_init(capture).as_ref()
}

#[cfg(unix)]
fn capture() -> Option<BTreeMap<String, String>> {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|shell| !shell.is_empty())?;
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("/"));
    let out = crate::runners::capture(&shell, &["-l", "-c", "env -0"], &home)?;
    Some(parse(&out))
}

#[cfg(not(unix))]
fn capture() -> Option<BTreeMap<String, String>> {
    None
}

/// `NAME=value` records separated by NUL, less the probe's own variables.
pub(crate) fn parse(out: &str) -> BTreeMap<String, String> {
    out.split('\0')
        .filter_map(|record| record.split_once('='))
        .filter(|(name, _)| !name.is_empty() && !PROBE_ONLY.contains(name))
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_probe_output_drops_the_shell_own_variables_and_keeps_multiline_values() {
        let env = parse("A=1\0SHLVL=2\0B=two\nlines\0PWD=/x\0noequals\0");
        assert_eq!(env.get("A").map(String::as_str), Some("1"));
        assert_eq!(env.get("B").map(String::as_str), Some("two\nlines"));
        assert!(!env.contains_key("SHLVL") && !env.contains_key("PWD"));
        assert_eq!(env.len(), 2);
    }

    #[test]
    fn the_item_wins_over_the_instance_which_wins_over_kubiq() {
        let mut instance = ExecInstance::default_user();
        instance.vars.insert("PATH".into(), "/instance".into());
        instance.vars.insert("ONLY_INSTANCE".into(), "i".into());
        let item = BTreeMap::from([("ONLY_INSTANCE".to_string(), "item".to_string())]);
        let env = compose(&instance, &item);
        assert_eq!(env["PATH"], "/instance");
        assert_eq!(env["ONLY_INSTANCE"], "item");
    }
}
