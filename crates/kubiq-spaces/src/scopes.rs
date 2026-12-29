//! Scopes: the parts of the space API that a person can turn on and off in the settings.
//!
//! A manifest asks, a person answers the card, and the scopes stand above both. A scope that is off
//! takes its rows off the card, and each call of it is refused. So a person can say "no space runs a
//! program" once, and not on every card.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::manifest::{Access, AgentAccess, Manifest, Scope as Projects};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum SpaceScope {
    Http,
    Web,
    WebLive,
    WebGl,
    UiNsh,
    FsRead,
    FsWrite,
    Proc,
    ProcStream,
    Projects,
    ProjectsAll,
    TasksRead,
    TasksWrite,
    AgentsRead,
    Clipboard,
    FsPick,
    Connections,
    ConnectionsWrite,
    Secrets,
    AgentsMessage,
    AgentsStart,
    AgentsHeadless,
    Shell,
    ToolsRead,
    ToolsWrite,
    Oidc,
    Channel,
}

/// What the settings, the documentation and an agent say about a scope.
pub struct ScopeInfo {
    pub scope: SpaceScope,
    pub id: &'static str,
    pub label: &'static str,
    pub note: &'static str,
    /// The names of the API that need it.
    pub api: &'static str,
}

pub const ALL: [ScopeInfo; 27] = [
    ScopeInfo {
        scope: SpaceScope::Http,
        id: "http",
        label: "HTTP requests",
        note: "Send requests to the hosts that the manifest names.",
        api: "http.fetch",
    },
    ScopeInfo {
        scope: SpaceScope::Web,
        id: "web",
        label: "Network for pages",
        note: "Let HTML pages reach the origins that the manifest names.",
        api: "[web] connect, resource",
    },
    ScopeInfo {
        scope: SpaceScope::WebLive,
        id: "web-live",
        label: "Live pages",
        note: "Run pages in the browser of the system, inside the window.",
        api: "ui.html with render: \"live\"",
    },
    ScopeInfo {
        scope: SpaceScope::WebGl,
        id: "web-gl",
        label: "Graphics card for pages",
        note: "Let the browser that draws the pages use the graphics card, for WebGL.",
        api: "[web] webgl",
    },
    ScopeInfo {
        scope: SpaceScope::UiNsh,
        id: "ui-nsh",
        label: "NSH views",
        note: "Run views of a space inside Kubiq. They need Kubiq on GPUI Fast.",
        api: "ui.nsh",
    },
    ScopeInfo {
        scope: SpaceScope::FsRead,
        id: "fs-read",
        label: "Read files",
        note: "Read the folders that the manifest names.",
        api: "fs.read, fs.list, fs.exists",
    },
    ScopeInfo {
        scope: SpaceScope::FsWrite,
        id: "fs-write",
        label: "Write files",
        note: "Write in the folders that the manifest names.",
        api: "fs.write",
    },
    ScopeInfo {
        scope: SpaceScope::Proc,
        id: "proc",
        label: "Run programs",
        note: "Run the command lines that the manifest names.",
        api: "proc.exec",
    },
    ScopeInfo {
        scope: SpaceScope::ProcStream,
        id: "proc-stream",
        label: "Long-running programs",
        note: "Run a program that stays until the space closes.",
        api: "proc.spawn",
    },
    ScopeInfo {
        scope: SpaceScope::Projects,
        id: "projects",
        label: "See the current project",
        note: "The name and the state of the project in the window.",
        api: "projects",
    },
    ScopeInfo {
        scope: SpaceScope::ProjectsAll,
        id: "projects-all",
        label: "See every project",
        note: "The names of all projects, and the tasks and agents in them.",
        api: "projects with projects = \"all\"",
    },
    ScopeInfo {
        scope: SpaceScope::TasksRead,
        id: "tasks-read",
        label: "See tasks",
        note: "The titles, labels and states of tasks.",
        api: "tasks.list, tasks.on",
    },
    ScopeInfo {
        scope: SpaceScope::TasksWrite,
        id: "tasks-write",
        label: "Change tasks",
        note: "Add, move, rename and comment. An agent that reads the task may follow the text.",
        api: "tasks.create, move, setTitle, comment",
    },
    ScopeInfo {
        scope: SpaceScope::AgentsRead,
        id: "agents-read",
        label: "See agents",
        note: "The names, activity and models of agents. Not their conversations.",
        api: "agents",
    },
    ScopeInfo {
        scope: SpaceScope::Clipboard,
        id: "clipboard",
        label: "Write the clipboard",
        note: "Put a text on the clipboard after a click or a key.",
        api: "ui.clipboard.write",
    },
    ScopeInfo {
        scope: SpaceScope::FsPick,
        id: "fs-pick",
        label: "Files that you select",
        note: "Open the files that you select in a dialog.",
        api: "fs.pick",
    },
    ScopeInfo {
        scope: SpaceScope::Connections,
        id: "connections",
        label: "Use your connections",
        note: "Send requests with a connection that you select. The credential stays in Kubiq.",
        api: "connections",
    },
    ScopeInfo {
        scope: SpaceScope::ConnectionsWrite,
        id: "connections-write",
        label: "Change things with your connections",
        note: "Send requests that change something at the service of the connection.",
        api: "connections.fetch with access = \"write\"",
    },
    ScopeInfo {
        scope: SpaceScope::Secrets,
        id: "secrets",
        label: "Keep secrets",
        note: "Keep a key or a password, and send it to the hosts that the manifest names.",
        api: "secrets",
    },
    ScopeInfo {
        scope: SpaceScope::AgentsMessage,
        id: "agents-message",
        label: "Send messages to agents",
        note: "Send a text to an agent that you select. The agent can act on it.",
        api: "agents.pick, send, cancel",
    },
    ScopeInfo {
        scope: SpaceScope::AgentsStart,
        id: "agents-start",
        label: "Start agents",
        note: "Start an agent with your accounts and give it instructions.",
        api: "agents.start",
    },
    ScopeInfo {
        scope: SpaceScope::AgentsHeadless,
        id: "agents-headless",
        label: "Start agents with no tab",
        note: "Start an agent that has no tab. The agent ends when the space closes.",
        api: "agents.start with kind: \"headless\"",
    },
    ScopeInfo {
        scope: SpaceScope::Shell,
        id: "shell",
        label: "Run shell commands",
        note: "Run the lines of the shell that the manifest names.",
        api: "shell",
    },
    ScopeInfo {
        scope: SpaceScope::ToolsRead,
        id: "tools-read",
        label: "Read with the tools of Kubiq",
        note: "Call the tools that the manifest names and that only read.",
        api: "tools",
    },
    ScopeInfo {
        scope: SpaceScope::ToolsWrite,
        id: "tools-write",
        label: "Change things with the tools of Kubiq",
        note: "Call the tools that the manifest names and that can change something.",
        api: "tools.call",
    },
    ScopeInfo {
        scope: SpaceScope::Oidc,
        id: "oidc",
        label: "Sign in at a service",
        note: "Open the sign-in page of a service that the manifest names, and give the answer to the space.",
        api: "oidc",
    },
    ScopeInfo {
        scope: SpaceScope::Channel,
        id: "channel",
        label: "Work with agents",
        note: "Let agents call the functions of the space, and send events to the agents that subscribed.",
        api: "channel",
    },
];

impl SpaceScope {
    pub fn info(self) -> &'static ScopeInfo {
        ALL.iter()
            .find(|i| i.scope == self)
            .expect("each scope has a row")
    }
    pub fn id(self) -> &'static str {
        self.info().id
    }
    pub fn from_id(id: &str) -> Option<SpaceScope> {
        ALL.iter().find(|i| i.id == id).map(|i| i.scope)
    }
}

/// The scopes that a manifest asks for.
pub fn wanted(manifest: &Manifest) -> BTreeSet<SpaceScope> {
    use SpaceScope::*;
    let mut out = BTreeSet::new();
    let p = &manifest.permissions;
    if p.http.as_ref().is_some_and(|h| !h.hosts.is_empty()) {
        out.insert(Http);
    }
    if !manifest.web.connect.is_empty() || !manifest.web.resource.is_empty() {
        out.insert(Web);
    }
    if manifest.web.live {
        out.insert(WebLive);
    }
    if manifest.web.webgl {
        out.insert(WebGl);
    }
    if manifest.ui.nsh {
        out.insert(UiNsh);
    }
    for fs in &p.fs {
        out.insert(FsRead);
        if fs.write {
            out.insert(FsWrite);
        }
    }
    for proc in &p.proc {
        out.insert(Proc);
        if proc.stream {
            out.insert(ProcStream);
        }
    }
    if let Some(kubiq) = &p.kubiq {
        out.insert(Projects);
        if kubiq.projects == Some(self::Projects::All) {
            out.insert(ProjectsAll);
        }
        if let Some(access) = kubiq.tasks {
            out.insert(TasksRead);
            if access == Access::Write {
                out.insert(TasksWrite);
            }
        }
        if let Some(access) = kubiq.agents {
            out.insert(AgentsRead);
            if access == AgentAccess::Message {
                out.insert(AgentsMessage);
            }
        }
    }
    if p.pick.is_some() {
        out.insert(FsPick);
    }
    for c in &p.connections {
        out.insert(Connections);
        if c.access == Access::Write {
            out.insert(ConnectionsWrite);
        }
    }
    if !p.secrets.is_empty() {
        out.insert(Secrets);
    }
    if !p.oidc.is_empty() {
        out.insert(Oidc);
    }
    if p.channel.is_some() {
        out.insert(Channel);
    }
    if let Some(agents) = &p.agents {
        out.insert(AgentsStart);
        if agents.headless {
            out.insert(AgentsHeadless);
        }
    }
    if !p.shell.is_empty() {
        out.insert(Shell);
    }
    for row in &p.tools {
        for tool in &row.tools {
            out.insert(match crate::tools::reads(&row.server, tool) {
                true => ToolsRead,
                false => ToolsWrite,
            });
        }
    }
    out
}

/// What the settings say about one space, by its id. An absent value follows the general one.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct SpaceRule {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// By [`ScopeInfo::id`]. A text, so that a file of a later Kubiq still reads.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub scopes: BTreeMap<String, bool>,
}

/// The rules of the application or of one project. An absent value follows the application, and
/// there it means on.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct SpaceRules {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub scopes: BTreeMap<String, bool>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub spaces: BTreeMap<String, SpaceRule>,
}

impl SpaceRules {
    pub fn is_empty(&self) -> bool {
        *self == SpaceRules::default()
    }
    /// Write one switch. `None` follows the next layer again.
    pub fn set_enabled(&mut self, space: Option<&str>, on: Option<bool>) {
        match space {
            None => self.enabled = on,
            Some(id) => self.rule(id, |r| r.enabled = on),
        }
    }
    pub fn set_scope(&mut self, space: Option<&str>, scope: SpaceScope, on: Option<bool>) {
        let put = |map: &mut BTreeMap<String, bool>| match on {
            Some(on) => {
                map.insert(scope.id().into(), on);
            }
            None => {
                map.remove(scope.id());
            }
        };
        match space {
            None => put(&mut self.scopes),
            Some(id) => self.rule(id, |r| put(&mut r.scopes)),
        }
    }
    fn rule(&mut self, id: &str, change: impl FnOnce(&mut SpaceRule)) {
        let rule = self.spaces.entry(id.into()).or_default();
        change(rule);
        if *rule == SpaceRule::default() {
            self.spaces.remove(id);
        }
    }
}

/// What holds for one space in one place.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Effective {
    pub enabled: bool,
    pub off: BTreeSet<SpaceScope>,
}

impl Default for Effective {
    fn default() -> Self {
        Effective {
            enabled: true,
            off: BTreeSet::new(),
        }
    }
}

/// Join the rules of the application and of a project for the space `id`.
///
/// There are two switches, the general one and the one of the space, and both must be on. In each of
/// them the project wins over the application. So a project can turn on what the application turned
/// off, and a general "on" never turns on a space that a person turned off by name.
pub fn effective(app: &SpaceRules, project: Option<&SpaceRules>, id: &str) -> Effective {
    let on = |general: &dyn Fn(&SpaceRules) -> Option<bool>,
              own: &dyn Fn(&SpaceRule) -> Option<bool>| {
        let general = project
            .and_then(general)
            .or_else(|| general(app))
            .unwrap_or(true);
        let rule = |rules: &SpaceRules| rules.spaces.get(id).and_then(own);
        let own = project.and_then(rule).or_else(|| rule(app)).unwrap_or(true);
        general && own
    };
    Effective {
        enabled: on(&|r| r.enabled, &|r| r.enabled),
        off: ALL
            .iter()
            .filter(|i| {
                !on(&|r| r.scopes.get(i.id).copied(), &|r| {
                    r.scopes.get(i.id).copied()
                })
            })
            .map(|i| i.scope)
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_scope_has_one_row_and_the_name_that_is_stored() {
        for info in &ALL {
            let json = serde_json::to_value(info.scope).unwrap();
            assert_eq!(json, info.id);
            assert_eq!(SpaceScope::from_id(info.id), Some(info.scope));
        }
    }

    #[test]
    fn a_project_wins_over_the_application_and_a_name_over_nothing() {
        let (mut app, mut project) = (SpaceRules::default(), SpaceRules::default());
        assert_eq!(effective(&app, None, "a"), Effective::default());
        app.set_scope(None, SpaceScope::Proc, Some(false));
        assert!(
            effective(&app, Some(&project), "a")
                .off
                .contains(&SpaceScope::Proc)
        );
        project.set_scope(None, SpaceScope::Proc, Some(true));
        assert!(effective(&app, Some(&project), "a").off.is_empty());
        // The general "on" of the project does not lift what the person said about this space.
        app.set_scope(Some("a"), SpaceScope::Proc, Some(false));
        assert!(
            effective(&app, Some(&project), "a")
                .off
                .contains(&SpaceScope::Proc)
        );
        assert!(effective(&app, Some(&project), "b").off.is_empty());
        app.set_enabled(Some("a"), Some(false));
        project.set_enabled(None, Some(true));
        assert!(!effective(&app, Some(&project), "a").enabled);
        project.set_enabled(Some("a"), Some(true));
        assert!(effective(&app, Some(&project), "a").enabled);
    }

    #[test]
    fn a_rule_that_says_nothing_leaves_the_file() {
        let mut rules = SpaceRules::default();
        rules.set_scope(Some("a"), SpaceScope::Http, Some(false));
        rules.set_scope(Some("a"), SpaceScope::Http, None);
        assert!(rules.is_empty());
        let later: SpaceRules = serde_json::from_str(r#"{"scopes":{"teleport":false}}"#).unwrap();
        assert!(effective(&later, None, "a").off.is_empty());
    }
}
