//! Unified, harness-agnostic configuration model.
//!
//! A user writes a single config describing rules, policies, skills, MCP servers
//! and sub-agents. The [`sync`](crate::sync) module then projects this model
//! onto each concrete harness.

use serde::{Deserialize, Serialize};

/// Top-level unified configuration. Serialized as TOML by default.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UnifiedConfig {
    /// Project-level metadata.
    #[serde(default)]
    pub project: ProjectMeta,

    /// Rules / policies that should apply across harnesses.
    #[serde(default)]
    pub rules: Vec<Rule>,

    /// Reusable skills.
    #[serde(default)]
    pub skills: Vec<Skill>,

    /// MCP server definitions to expose to every harness.
    #[serde(default)]
    pub mcp: Vec<McpServer>,

    /// Sub-agent definitions.
    #[serde(default)]
    pub agents: Vec<Agent>,

    /// Which harnesses are enabled. If empty, all supported harnesses are used.
    #[serde(default)]
    pub harnesses: Vec<String>,
}

/// Free-form project metadata.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectMeta {
    /// Human-readable project name.
    pub name: Option<String>,

    /// Free-form description.
    pub description: Option<String>,
}

/// A rule or policy entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rule {
    /// Stable identifier for this rule.
    pub id: String,

    /// Human-readable title.
    pub title: String,

    /// Path to the rule body (relative to the config file) or inline text.
    pub body: String,
}

/// A reusable skill definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Skill {
    /// Stable identifier.
    pub id: String,

    /// Path to the skill's main file (typically a `SKILL.md`).
    pub path: String,
}

/// An MCP server configuration.
///
/// `Debug` is written by hand: `headers` can carry `Authorization: Bearer <token>`, so a header's
/// value never reaches a log line. Its name does.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServer {
    /// Stable identifier (e.g. `browser`, `github`).
    #[serde(default)]
    pub id: String,

    /// Transport (`stdio`, `sse`, `http`).
    #[serde(default, alias = "type")]
    pub transport: McpTransport,

    /// Command and arguments for `stdio` transports.
    #[serde(default)]
    pub command: Option<String>,

    /// Command-line arguments passed to the `stdio` command.
    #[serde(default)]
    pub args: Vec<String>,

    /// Environment variables to set when launching the server.
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,

    /// Remote server URL (for `sse` / `http` transports).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,

    /// HTTP headers for remote transports.
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,

    /// How a remote server that needs an OAuth sign-in is signed in to. `None` when the server
    /// declares nothing: a stored grant still applies to it. The client secret is never here: it
    /// lives in the grant store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth: Option<McpOAuth>,
}

/// The OAuth settings of one remote MCP server (`D247`). Every field is optional: discovery and
/// dynamic client registration fill what is not given.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpOAuth {
    /// A client id registered in advance with the authorization server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,

    /// The scopes to ask for. Empty means the scopes the server advertises.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,

    /// A fixed loopback port for the redirect. `None` means a random port.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_port: Option<u16>,

    /// The exact redirect URI registered in advance with the authorization server, for example
    /// `http://localhost:8123/oauth/callback`. Its host must be `localhost` or `127.0.0.1`. The
    /// sign-in sends it as it is, and listens on `127.0.0.1` on its port for its path. It
    /// outranks `callback_port`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect_uri: Option<String>,
}

impl std::fmt::Debug for McpServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let headers: std::collections::BTreeMap<&str, &str> = self
            .headers
            .keys()
            .map(|name| (name.as_str(), "<redacted>"))
            .collect();
        f.debug_struct("McpServer")
            .field("id", &self.id)
            .field("transport", &self.transport)
            .field("command", &self.command)
            .field("args", &self.args)
            .field("env", &self.env)
            .field("url", &self.url)
            .field("headers", &headers)
            .field("oauth", &self.oauth)
            .finish()
    }
}

/// Supported MCP transports.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum McpTransport {
    /// Local process speaking JSON-RPC over stdio.
    #[default]
    Stdio,
    /// Remote server speaking MCP over Server-Sent Events.
    Sse,
    /// Remote server speaking MCP over plain HTTP.
    Http,
}

/// A sub-agent definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Agent {
    /// Stable identifier.
    pub id: String,

    /// Path to the agent definition file.
    pub path: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_keeps_header_names_and_hides_their_values() {
        let server = McpServer {
            id: "kubiq".to_string(),
            transport: McpTransport::Http,
            command: None,
            args: Vec::new(),
            env: Default::default(),
            url: Some("http://127.0.0.1:1/mcp".to_string()),
            headers: [("Authorization".to_string(), "Bearer s3cret".to_string())].into(),
            oauth: None,
        };
        let shown = format!("{server:?}");
        assert!(shown.contains("Authorization"), "{shown}");
        assert!(shown.contains("http://127.0.0.1:1/mcp"), "{shown}");
        assert!(!shown.contains("s3cret"), "{shown}");
    }
}
