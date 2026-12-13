//! The MCP servers an edition contributes (`D268`): a server whose slug, tools and handler the base
//! does not name.
//!
//! An edition registers an [`ExtServer`] in the [`Registry`] the binary hands to the coordinator,
//! empty in the base. The coordinator puts each spec into the catalogue ([`catalogue::install`]),
//! so the settings panel lists it, a definition can name it and `tools/list` answers it. It
//! serves each call as a [`ServiceReach`] does: on a thread of its own, with the caller's
//! [`AgentFacts`]. The handler gets what a built-in server would hold, in a [`Ctx`]:
//!
//! - the agent's identity and project ([`AgentFacts`]);
//! - every window, to tell one about a draft (`Message::Ext`, `D265`);
//! - the SQL servers' reach ([`SqlReach`]): the connections this agent may see, by its access
//!   (`DbAgentAccess`), and the armed confirm a write goes through (`D262`,
//!   [`super::sql::file_write`]);
//! - the saved connections as an edition's host code dials them (`DbReach`).
//!
//! **The handler gates by the agent's access.** `DbReach` dials any saved connection, because an
//! extension handler acts for the user. A tool resolves its connection through
//! [`super::sql::resolve_conn`] first, which sees only the connections the user let agents use.
//!
//! A structured answer is sent as TOON, like the SQL servers' answers. A string is sent as it is.

use std::sync::Arc;

use kubiq_proto::bus::Mailbox;
use serde_json::Value;

use super::ServiceReach;
use super::catalogue::{self, ServerSpec};
use super::registry::AgentFacts;
#[cfg(feature = "db")]
use super::sql::SqlReach;

/// What a call is handed besides its tool name and arguments.
pub struct Ctx<'a> {
    /// Who is calling, and from which project.
    pub facts: &'a AgentFacts,
    /// Every window.
    pub everyone: &'a Mailbox,
    /// The connections this agent may use, and the confirm path of a write.
    #[cfg(feature = "db")]
    pub sql: &'a SqlReach,
    /// The saved connections, dialled with the sealed password and the tunnel. Gate by the agent's
    /// access first (module docs).
    #[cfg(feature = "db")]
    pub db: &'a crate::db::DbReach,
}

/// One tool call: `(ctx, tool, arguments)`. A `String` answer is sent as it is; any other value as
/// TOON. An `Err` is an in-band tool error.
pub type Call = Arc<dyn Fn(&Ctx<'_>, &str, &Value) -> Result<Value, String> + Send + Sync>;

/// One server an edition contributes.
#[derive(Clone)]
pub struct ExtServer {
    /// The slug, the tools and their schemas. `'static`, as a built-in spec is.
    pub spec: &'static ServerSpec,
    pub call: Call,
}

/// The servers this build registered. Empty in the base.
#[derive(Clone, Default)]
pub struct Registry {
    servers: Vec<ExtServer>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register `server`. A second server under the same slug substitutes the first. A slug of a
    /// built-in server is refused: the base's own server wins.
    pub fn register(&mut self, server: ExtServer) {
        if catalogue::SERVERS
            .iter()
            .any(|spec| spec.name == server.spec.name)
        {
            tracing::warn!(
                mcp = server.spec.name,
                "an edition's MCP server names a built-in slug and is ignored"
            );
            return;
        }
        self.servers
            .retain(|held| held.spec.name != server.spec.name);
        self.servers.push(server);
    }

    pub fn servers(&self) -> &[ExtServer] {
        &self.servers
    }

    pub fn is_empty(&self) -> bool {
        self.servers.is_empty()
    }

    /// Put every spec into the catalogue, and turn every server into the service the listener
    /// serves, closed over `reach`.
    pub fn services(&self, reach: Reach) -> Vec<ServiceReach> {
        let reach = Arc::new(reach);
        self.servers
            .iter()
            .map(|server| {
                catalogue::install(server.spec);
                let call = server.call.clone();
                let reach = reach.clone();
                ServiceReach {
                    slug: server.spec.name,
                    call: Arc::new(move |tool, arguments, facts| {
                        let ctx = reach.ctx(facts);
                        call(&ctx, tool, arguments).map(as_text)
                    }),
                }
            })
            .collect()
    }
}

/// What the coordinator hands every edition's server.
pub struct Reach {
    pub everyone: Mailbox,
    #[cfg(feature = "db")]
    pub sql: SqlReach,
    #[cfg(feature = "db")]
    pub db: crate::db::DbReach,
}

impl Reach {
    fn ctx<'a>(&'a self, facts: &'a AgentFacts) -> Ctx<'a> {
        Ctx {
            facts,
            everyone: &self.everyone,
            #[cfg(feature = "db")]
            sql: &self.sql,
            #[cfg(feature = "db")]
            db: &self.db,
        }
    }
}

/// A structured answer as TOON; a string as it is.
fn as_text(value: Value) -> Value {
    match value {
        Value::String(_) => value,
        other => Value::String(
            toon_format::encode(&other, &toon_format::EncodeOptions::default())
                .unwrap_or_else(|_| other.to_string()),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::catalogue::ToolSpec;
    use serde_json::json;

    static ECHO: ServerSpec = ServerSpec {
        name: "test-ext-echo",
        title: "Echo",
        description: "A test server an edition would register.",
        tools: &[ToolSpec {
            name: "echo",
            description: "Say who is calling.",
            schema: r#"{"type": "object", "properties": {"text": {"type": "string"}}}"#,
        }],
    };

    fn echo() -> ExtServer {
        ExtServer {
            spec: &ECHO,
            call: Arc::new(|ctx, tool, arguments| match tool {
                "echo" => Ok(json!({
                    "agent": ctx.facts.key,
                    "project": ctx.facts.project.id,
                    "text": arguments["text"],
                })),
                other => Err(format!("unknown tool: {other}")),
            }),
        }
    }

    /// The base-side user of the seam: a registered server is in the catalogue, answers in TOON
    /// with the caller's identity, and refuses an unknown tool in band.
    #[cfg(feature = "db")]
    #[test]
    fn a_registered_server_is_listed_and_answers_with_the_callers_identity() {
        let mut reg = Registry::new();
        reg.register(echo());
        reg.register(echo());
        assert_eq!(reg.servers().len(), 1, "a second registration substitutes");

        let root = tempfile::TempDir::new().unwrap();
        let db = crate::db::Db::new(root.path().to_path_buf(), Arc::new(|_| None));
        let armed = Arc::new(crate::armed::Armed::default());
        let services = reg.services(Reach {
            everyone: Mailbox::nowhere(),
            sql: SqlReach::new(db.agent_handle(Mailbox::nowhere()), armed),
            db: db.reach(),
        });
        assert!(catalogue::knows("test-ext-echo"));
        assert!(
            catalogue::catalogue()
                .iter()
                .any(|info| info.name == "test-ext-echo" && info.tools[0].name == "echo")
        );
        assert_eq!(
            catalogue::server("test-ext-echo")
                .unwrap()
                .tool_list()
                .len(),
            1
        );

        let facts = AgentFacts {
            key: "agent-1".into(),
            project: crate::mcp::ProjectFacts {
                id: "project-1".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let answer = (services[0].call)("echo", &json!({"text": "hi"}), &facts).unwrap();
        let text = answer.as_str().unwrap();
        assert!(text.contains("agent: agent-1"), "{text}");
        assert!(text.contains("project: project-1"), "{text}");
        assert!((services[0].call)("nope", &json!({}), &facts).is_err());
    }

    #[test]
    fn a_built_in_slug_is_refused() {
        static CLASH: ServerSpec = ServerSpec {
            name: catalogue::KUBIQ_KB,
            title: "",
            description: "",
            tools: &[],
        };
        let mut reg = Registry::new();
        reg.register(ExtServer {
            spec: &CLASH,
            call: echo().call,
        });
        assert!(reg.is_empty());
    }
}
