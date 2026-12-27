//! `tools`: the tools of the MCP servers of Kubiq and of an edition, without MCP between.
//!
//! The table [`READS`] is plain data, because the card and the settings need it too. The rest is
//! for the host.

/// The tools that only read. One that is not here can change something.
pub const READS: &[(&str, &[&str])] = &[];

pub fn reads(server: &str, tool: &str) -> bool {
    READS
        .iter()
        .any(|(s, tools)| *s == server && tools.contains(&tool))
}

#[cfg(feature = "engine")]
pub use engine::*;

#[cfg(feature = "engine")]
mod engine {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde::{Deserialize, Serialize};
    use serde_json::Value;

    use super::reads;
    use crate::grants::tools_key;
    use crate::powers::{CallError, Code, Env, text};
    use crate::services::{self, Caller};
    use crate::workbench::{self, Fake};

    /// The arguments of one call, and its answer, as JSON.
    pub const ARGS_CAP: usize = 256 << 10;
    pub const ANSWER_CAP: usize = 1 << 20;
    /// Calls of one space at the same time.
    pub const AT_ONCE: usize = 4;

    /// The calls of one space that run now.
    #[derive(Debug, Default)]
    pub struct Gate(AtomicUsize);

    /// One call that runs. Its place is free again when this goes.
    pub(crate) struct Place<'a>(&'a Gate);

    impl Gate {
        pub(crate) fn enter(&self) -> Result<Place<'_>, CallError> {
            let place = Place(self);
            match self.0.fetch_add(1, Ordering::SeqCst) < AT_ONCE {
                true => Ok(place),
                false => Err(CallError::fail(format!(
                    "tools: {AT_ONCE} calls run at the same time. Wait for one."
                ))),
            }
        }
    }

    impl Drop for Place<'_> {
        fn drop(&mut self) {
            self.0.0.fetch_sub(1, Ordering::SeqCst);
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
        /// answer is JSON, or a text where the tool gives a text.
        fn call(
            &self,
            caller: &Caller,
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
        if !named || crate::manifest::NO_TOOLS.contains(&server) {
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
                let _host = services::of(&env.services.tools, "tools")?;
                Err(services::not_built(op))
            }
            "tools.call" => {
                let (server, tool) = (text(args, "server")?, text(args, "tool")?);
                may_call(env, &server, &tool)?;
                match args.get("args") {
                    None | Some(Value::Null | Value::Object(_)) => {}
                    Some(_) => return Err(CallError::fail("tools: `args` must be an object.")),
                }
                if args["args"].to_string().len() > ARGS_CAP {
                    return Err(CallError::new(
                        Code::TooLarge,
                        format!("tools: `args` is larger than {} KiB.", ARGS_CAP >> 10),
                    ));
                }
                let _project = workbench::project_for(env, args)?;
                let _host = services::of(&env.services.tools, "tools")?;
                let _place = env.live.gate.enter()?;
                Err(services::not_built(op))
            }
            _ => Err(CallError::fail(format!("unknown call `{op}`"))),
        }
    }

    /// `tools` of the scene of a test.
    #[derive(Serialize, Deserialize, Clone, Debug, Default)]
    #[serde(default, deny_unknown_fields)]
    pub struct Scene {
        pub list: Vec<Tool>,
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
            _: Option<&str>,
            _: &str,
            _: &str,
            _: &Value,
        ) -> Result<Value, CallError> {
            Err(services::not_built("tools.call"))
        }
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
}
