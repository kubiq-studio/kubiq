//! The section seam: one kind of configuration project discovery proposes, validates, tries and
//! saves. The base registers the test suites section. An edition or a spike adds one through
//! `kubiq_app::Contributions::discovery_sections` (precedent `runner_sources`).

use std::path::Path;
use std::sync::Arc;

use kubiq_proto::ids::ProjectId;
use kubiq_proto::tests::{TestConfig, TestSuite};
use serde_json::{Value, json};

/// What a section reads the host through.
pub struct Ctx<'a> {
    /// The config root.
    pub config_root: &'a Path,
    pub project: ProjectId,
    /// The project's folder on this machine.
    pub folder: &'a Path,
    /// The test worker: detection, the saved configuration, Try and Save.
    pub tests: &'a crate::tests::Tests,
}

/// An item a section's detection proposes before any agent runs.
pub struct Detected {
    pub name: String,
    pub payload: Value,
    pub reason: String,
}

/// One kind of configuration project discovery handles.
pub trait DiscoverySection: Send + Sync {
    /// The stable id a request and an MCP call name: `tests`.
    fn id(&self) -> &'static str;
    /// What a person reads: "Test suites".
    fn label(&self) -> &'static str;
    /// The JSON Schema of an item's payload, given to the agent in `discovery_context`.
    fn schema(&self) -> Value;
    /// The section's part of the discovery prompt.
    fn prompt(&self) -> &'static str;
    /// The payload as the section stores it, or the errors that make it invalid. `name` is the
    /// item's name; the section may write it into the payload.
    fn validate(&self, ctx: &Ctx, name: &str, payload: &Value) -> Result<Value, String>;
    /// The saved items, by name.
    fn saved(&self, ctx: &Ctx) -> Result<Vec<(String, Value)>, String>;
    /// What the section finds by itself, before any agent runs.
    fn detect(&self, ctx: &Ctx) -> Vec<Detected>;
    /// More facts for `discovery_context`: what the agent may choose from.
    fn context(&self, _ctx: &Ctx) -> Value {
        Value::Null
    }
    /// Whether an item has a Try.
    fn can_try(&self) -> bool {
        false
    }
    /// Try one item, blocking: what it found, for a person, or why it failed.
    fn try_item(&self, _ctx: &Ctx, _payload: &Value) -> Result<String, String> {
        Err("This section has no Try.".to_string())
    }
    /// Write `items`, the accepted ones, as the section's whole configuration, in one write.
    fn save(&self, ctx: &Ctx, items: &[(String, Value)]) -> Result<(), String>;
}

/// The sections this build offers, in order.
#[derive(Clone, Default)]
pub struct Registry {
    sections: Vec<Arc<dyn DiscoverySection>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// What this build ships: the test suites section.
    pub fn with_defaults() -> Self {
        let mut registry = Self::new();
        registry.register(Arc::new(TestsSection));
        registry
    }

    /// Add one. A second registration under an id already held replaces it.
    pub fn register(&mut self, section: Arc<dyn DiscoverySection>) {
        self.sections.retain(|held| held.id() != section.id());
        self.sections.push(section);
    }

    /// Drop one by id, and say whether there was one.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.sections.len();
        self.sections.retain(|held| held.id() != id);
        before != self.sections.len()
    }

    pub fn get(&self, id: &str) -> Option<&Arc<dyn DiscoverySection>> {
        self.sections.iter().find(|held| held.id() == id)
    }

    pub fn all(&self) -> &[Arc<dyn DiscoverySection>] {
        &self.sections
    }
}

/// The test suites section: a `TestSuite` per item, saved to the project's `tests.toml` with its
/// per-machine trust record (`D230`).
pub struct TestsSection;

pub const TESTS: &str = "tests";

const TESTS_PROMPT: &str = "Section `tests`: the project's test suites. A suite is one set of tests \
that one test tool runs from one folder. Propose one item per suite: `adapter` is one of the adapter \
ids in discovery_context, `root` is the folder the tool starts in, relative to the project root \
(\"\" is the root), `params` holds adapter parameters (`args` for extra arguments, `module`, \
`profile`, `package_manager`) and `vars` holds environment variables, never secrets. Check each \
guess in your own shell: run the tool's listing command from `root`. Leave out samples, vendored \
code and fixtures that are not the project's own tests, and say why in a note.";

impl DiscoverySection for TestsSection {
    fn id(&self) -> &'static str {
        TESTS
    }

    fn label(&self) -> &'static str {
        "Test suites"
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "adapter": {"type": "string", "description": "The test adapter's id."},
                "root": {"type": "string", "description": "The folder the tool starts in, relative to the project root. \"\" is the root."},
                "params": {"type": "object", "additionalProperties": {"type": "string"}},
                "vars": {"type": "object", "additionalProperties": {"type": "string"}}
            },
            "required": ["adapter"]
        })
    }

    fn prompt(&self) -> &'static str {
        TESTS_PROMPT
    }

    fn validate(&self, ctx: &Ctx, name: &str, payload: &Value) -> Result<Value, String> {
        let mut payload = payload.clone();
        let Some(object) = payload.as_object_mut() else {
            return Err("The payload must be a JSON object.".to_string());
        };
        object.insert("name".to_string(), Value::String(name.to_string()));
        let suite: TestSuite = serde_json::from_value(payload)
            .map_err(|error| format!("The payload is not a test suite: {error}"))?;
        let mut errors = Vec::new();
        if suite.name.trim().is_empty() {
            errors.push("`name` is empty.".to_string());
        }
        if !ctx
            .tests
            .adapters()
            .iter()
            .any(|(id, _)| *id == suite.adapter)
        {
            let known: Vec<&str> = ctx.tests.adapters().iter().map(|(id, _)| *id).collect();
            errors.push(format!(
                "`adapter` `{}` is unknown. Use one of: {}.",
                suite.adapter,
                known.join(", ")
            ));
        }
        let root = Path::new(&suite.root);
        if root.is_absolute()
            || root
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            errors.push(format!(
                "`root` `{}` must be relative to the project root and stay inside it.",
                suite.root
            ));
        } else if !ctx.folder.join(root).is_dir() {
            errors.push(format!(
                "`root` `{}` is not a folder in the project.",
                suite.root
            ));
        }
        if !errors.is_empty() {
            return Err(errors.join(" "));
        }
        serde_json::to_value(&suite).map_err(|error| error.to_string())
    }

    fn saved(&self, ctx: &Ctx) -> Result<Vec<(String, Value)>, String> {
        let config = crate::tests::store::load(ctx.config_root, ctx.project)?.unwrap_or_default();
        config
            .suites
            .into_iter()
            .map(|suite| {
                serde_json::to_value(&suite)
                    .map(|value| (suite.name.clone(), value))
                    .map_err(|error| error.to_string())
            })
            .collect()
    }

    fn detect(&self, ctx: &Ctx) -> Vec<Detected> {
        ctx.tests
            .detect(ctx.folder)
            .into_iter()
            .filter_map(|detection| {
                let payload = serde_json::to_value(&detection.suite).ok()?;
                Some(Detected {
                    name: detection.suite.name,
                    payload,
                    reason: detection.reason,
                })
            })
            .collect()
    }

    fn context(&self, ctx: &Ctx) -> Value {
        let adapters: Vec<Value> = ctx
            .tests
            .adapters()
            .iter()
            .map(|(id, label)| json!({"id": id, "label": label}))
            .collect();
        let detections: Vec<Value> = self
            .detect(ctx)
            .into_iter()
            .map(|it| json!({"name": it.name, "suite": it.payload, "reason": it.reason}))
            .collect();
        json!({"adapters": adapters, "detections": detections})
    }

    fn can_try(&self) -> bool {
        true
    }

    fn try_item(&self, ctx: &Ctx, payload: &Value) -> Result<String, String> {
        let suite: TestSuite =
            serde_json::from_value(payload.clone()).map_err(|error| error.to_string())?;
        match ctx.tests.try_discovery(ctx.folder, &suite)? {
            None => Ok(
                "The adapter lists no tests before a run: the tree comes from results.".to_string(),
            ),
            Some(items) => {
                use kubiq_proto::tests::ItemKind;
                // A leaf test or case: a parametrized test counts its cases, not itself.
                let parents: std::collections::HashSet<&str> = items
                    .iter()
                    .filter_map(|item| item.parent.as_deref())
                    .collect();
                let tests = items
                    .iter()
                    .filter(|item| matches!(item.kind, ItemKind::Test | ItemKind::Case))
                    .filter(|item| !parents.contains(item.id.as_str()))
                    .count();
                if tests == 0 {
                    Err("The listing found 0 tests.".to_string())
                } else {
                    Ok(format!("{tests} tests"))
                }
            }
        }
    }

    fn save(&self, ctx: &Ctx, items: &[(String, Value)]) -> Result<(), String> {
        let suites = items
            .iter()
            .map(|(_, payload)| {
                serde_json::from_value::<TestSuite>(payload.clone())
                    .map_err(|error| error.to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut config = crate::tests::store::load(ctx.config_root, ctx.project)
            .ok()
            .flatten()
            .unwrap_or_else(|| TestConfig {
                version: kubiq_test::CONFIG_VERSION,
                suites: Vec::new(),
            });
        config.suites = suites;
        ctx.tests.save_config(ctx.project, &config)
    }
}
