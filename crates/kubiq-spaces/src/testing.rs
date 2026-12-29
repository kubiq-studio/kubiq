//! The tests of a space: `tests/*.json` beside its manifest, run headless.
//!
//! A test starts the space with no window, drives it with steps, and says what the interface must
//! hold. It has a data folder of its own that goes away, so it never meets the state or the
//! permissions of a space that runs in Kubiq at the same time.
//!
//! ```json
//! { "name": "Counts", "allow": true,
//!   "steps": [ {"click": "Add one"}, {"expect": {"text": "Count: 1"}} ] }
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::bundle::Bundle;
use crate::grants::{Asker, Grants};
use crate::host::{self, Client, HostOptions, House, HtmlMode, Policy};
use crate::mirror::{Mirror, Surface};
use crate::process::WorkerMode;
use crate::proto::{Chosen, Event, FileSelect, InstanceId, Level, PickAsk, PickWhat, Request};
use crate::scopes::Effective;
use crate::services::Services;
use crate::work::{TestCase, TestReport};
use crate::workbench::{self, Fake, Workbench};

/// The folder of the tests in a space.
pub const FOLDER: &str = "tests";
/// The longest that one test may run.
pub const TEST_LIMIT: Duration = Duration::from_secs(60);
/// No event for this long means that the space has answered a step.
const QUIET: Duration = Duration::from_millis(40);
/// An expectation is tried again for this long, because a timer or a call may still run.
const PATIENCE: Duration = Duration::from_secs(3);
/// How many texts a failed step gives, and the size of one.
const SHOWN: usize = 40;
const SHOWN_BYTES: usize = 200;

/// Which rows of the consent card a test allows.
#[derive(Deserialize, Clone, Debug)]
#[serde(untagged)]
pub enum Allow {
    All(bool),
    Keys(Vec<String>),
}

impl Default for Allow {
    fn default() -> Self {
        Allow::All(false)
    }
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Test {
    pub name: String,
    pub allow: Allow,
    /// Stands for Kubiq, as the file of `spaces-cli run --kubiq` does.
    pub kubiq: Option<Value>,
    /// An error line of the console is no failure.
    pub errors: bool,
    pub steps: Vec<Value>,
}

/// Around a test: where it runs, and what it may do.
#[derive(Clone, Default)]
pub struct Setup {
    /// Stands for `$project`.
    pub project: Option<PathBuf>,
    pub worker: WorkerMode,
    /// The data of the spaces of this user. With it, a test gets a power only when the user allowed
    /// the same ask for this space before. `allow` in a file is the word of the author, and the
    /// author can be anybody. Without it the file decides, as on a command line.
    pub saved: Option<PathBuf>,
    /// The settings, and the project that they are for.
    pub house: Option<(Arc<dyn House>, Option<String>)>,
}

/// The rows that open something of Kubiq. A test stands for Kubiq itself, so nothing real is behind
/// them. A file that a test selects comes out of the space. The step `signIn` stands for the service.
/// The step `call` stands for an agent, and no agent gets an event of a test.
const FAKED: [&str; 8] = [
    "kubiq",
    "connections",
    "secrets",
    "agents",
    "tools",
    "pick",
    "oidc",
    "channel",
];

/// The step `call`: what an agent does with a function of the space. It is not one of [`STEPS`],
/// because an agent has a tool of its own for a space that runs.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Calling {
    function: String,
    #[serde(default)]
    args: Value,
    #[serde(default = "tester")]
    agent: String,
}

fn tester() -> String {
    "test".into()
}

/// The rules of the real house, for a run that names no project.
struct Fixed(Effective);

impl House for Fixed {
    fn rules(&self, _: &str, _: Option<&str>) -> Effective {
        self.0.clone()
    }
    fn folder(&self, _: &str) -> Option<PathBuf> {
        None
    }
}

/// The requests that a step can be. A step is what the user does inside the space, so the answer to
/// a card, the files of spaces and the rules of the settings are not among them.
const STEPS: &[&str] = &[
    "action",
    "canvas",
    "command",
    "eval",
    "htmlInput",
    "input",
    "inspect",
    "layout",
    "reload",
    "wait",
];

/// Turn a step into a request for a space that holds `mirror`: a click and a fill by what a person
/// reads, an answer to the dialog in front, and one of [`STEPS`] as [`step_request`] does it.
pub fn act(mirror: &Mirror, instance: InstanceId, step: &Value) -> Result<Option<Request>, String> {
    let (kind, body) = parts(step)?;
    let mut request = match kind {
        "click" => Some(click(mirror, body)?),
        "fill" => Some(fill(mirror, body)?),
        "answer" => {
            let front = mirror.dialogs.first().ok_or("no dialog is open")?;
            Some(Request::Answer {
                instance,
                dialog: front.id,
                value: Some(body.clone()).filter(|v| !v.is_null()),
            })
        }
        _ if STEPS.contains(&kind) => step_request(step)?,
        _ => return Err(format!("there is no step `{kind}`")),
    };
    if let Some(request) = &mut request {
        request.set_instance(instance);
    }
    Ok(request)
}

/// The one key of a step, and what it holds.
pub fn parts(step: &Value) -> Result<(&str, &Value), String> {
    let map = step.as_object().filter(|m| m.len() == 1);
    let one = map.and_then(|m| m.iter().next());
    let (kind, body) = one.ok_or_else(|| format!("a step has one key: {step}"))?;
    Ok((kind, body))
}

/// Turn a step into a request of instance 1. The step is the request's fields without `t` and
/// `instance`.
pub fn step_request(step: &Value) -> Result<Option<Request>, String> {
    let (kind, body) = parts(step)?;
    let mut request = match (kind, body) {
        ("wait", _) => return Ok(None),
        ("eval", Value::String(source)) => json!({ "source": source }),
        ("command", Value::String(id)) => json!({ "id": id }),
        ("reload" | "inspect", _) => json!({}),
        (_, Value::Object(_)) => body.clone(),
        _ => return Err(format!("the step `{kind}` needs an object: {step}")),
    };
    request["t"] = json!(kind);
    request["instance"] = json!(1);
    serde_json::from_value(request)
        .map(Some)
        .map_err(|e| format!("bad step {step}: {e}"))
}

/// Run the tests of the space at `path`, one after the other. `only` is the name of one file.
pub fn run(path: &Path, only: Option<&str>, setup: &Setup) -> Result<TestReport, String> {
    let (bundle, names) = cases(path, only)?;
    let never = Arc::default();
    Ok(run_cases(path, &bundle, names, setup, &never, |_| {}))
}

/// The space and the names of its test files. No name stands for the one test that it starts.
pub(crate) fn cases(path: &Path, only: Option<&str>) -> Result<(Bundle, Vec<String>), String> {
    let bundle = Bundle::open(path).map_err(|e| format!("{e:#}"))?;
    let mut names: Vec<String> = bundle
        .list(FOLDER)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| !e.dir && e.name.ends_with(".json"))
        .map(|e| format!("{FOLDER}/{}", e.name))
        .collect();
    names.sort();
    if let Some(only) = only {
        names.retain(|n| n == only || n.strip_prefix("tests/") == Some(only));
        if names.is_empty() {
            return Err(format!("The space has no test `{only}`."));
        }
    }
    Ok((bundle, names))
}

/// Run what [`cases`] found. `before` hears the number of each test before it starts. Once
/// `cancel` is set, the test that runs ends and no other starts.
pub(crate) fn run_cases(
    path: &Path,
    bundle: &Bundle,
    names: Vec<String>,
    setup: &Setup,
    cancel: &Arc<AtomicBool>,
    mut before: impl FnMut(usize),
) -> TestReport {
    let mut report = TestReport::default();
    if names.is_empty() {
        // Without a test there is still one thing to know: that it starts.
        let test = Test {
            name: "Starts".into(),
            allow: Allow::All(true),
            ..Test::default()
        };
        before(0);
        report.cases.push(one(path, "", test, setup, cancel));
        return report;
    }
    for (i, file) in names.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        before(i);
        let test = bundle
            .read_text(&file)
            .map_err(|e| e.to_string())
            .and_then(|text| serde_json::from_str::<Test>(&text).map_err(|e| e.to_string()));
        report.cases.push(match test {
            Ok(test) => one(path, &file, test, setup, cancel),
            Err(why) => TestCase {
                name: file.clone(),
                file,
                failures: vec![format!("The test is not readable: {why}")],
                ..TestCase::default()
            },
        });
    }
    report
}

/// A folder that goes away with the test.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("kubiq-space-test-{}-{n}", std::process::id());
        Scratch(std::env::temp_dir().join(name))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn one(path: &Path, file: &str, test: Test, setup: &Setup, cancel: &Arc<AtomicBool>) -> TestCase {
    let began = Instant::now();
    let scratch = Scratch::new();
    let mut out = TestCase {
        file: file.into(),
        name: match test.name.is_empty() {
            true => file.into(),
            false => test.name.clone(),
        },
        ..TestCase::default()
    };
    let fake = match &test.kubiq {
        Some(value) => match Fake::parse(&value.to_string()) {
            Ok(fake) => Some(Arc::new(fake)),
            Err(why) => {
                out.failures.push(format!("`kubiq` is not readable: {why}"));
                return out;
            }
        },
        None => None,
    };
    let mut options = HostOptions::new(&scratch.0);
    options.watch = false;
    options.html = HtmlMode::Stub;
    options.project = setup.project.clone();
    options.worker = setup.worker.clone();
    options.needs = false;
    let manifest = Bundle::open(path).and_then(|b| Ok((b.manifest()?, b.identity())));
    let mut saved = None;
    // Without the manifest nobody knows what the user allowed, so nothing starts.
    let (manifest, identity) = match manifest {
        Ok(read) => read,
        Err(why) => {
            out.failures
                .push(format!("The space did not load: {why:#}"));
            return out;
        }
    };
    {
        let id = &manifest.space.id;
        // A space of the application has the rules and the answers of no project.
        let app = manifest.space.scope.is_app();
        if let Some((house, project)) = &setup.house {
            let project = project.as_deref().filter(|_| !app);
            options.house = Some(Arc::new(Fixed(house.rules(id, project))));
        }
        if let Some(root) = &setup.saved {
            let dir = host::data_dir(root, id, &identity);
            let project = setup.project.as_deref().filter(|_| !app);
            let asker = Asker::new(identity, project);
            saved = Some(Grants::load(&manifest, &dir, Policy::Ask, &asker));
        }
    }
    options.services = fake.as_ref().map(Services::fake).unwrap_or_default();
    options.workbench = fake.clone().map(|f| f as Arc<dyn Workbench>);
    let mut run = Run {
        client: host::spawn(options),
        bundle: Bundle::open(path).ok(),
        files: scratch.0.join("selected"),
        picks: 0,
        asks: 0,
        mirror: Mirror::default(),
        allow: test.allow,
        saved,
        refused: Vec::new(),
        closed: false,
        end: began + TEST_LIMIT,
        cancel: cancel.clone(),
    };
    run.send(Request::Open {
        instance: 1,
        path: path.to_string_lossy().into_owned(),
        project: None,
    });
    run.until(host::LOAD_TIMEOUT, |r| {
        r.mirror.ready || r.mirror.crashed.is_some()
    });
    match (&run.mirror.crashed, run.mirror.ready) {
        (None, false) => out.failures.push("The space did not load.".into()),
        (Some(_), _) => {}
        _ => {
            run.settle();
            for (i, step) in test.steps.iter().enumerate() {
                if let Err(why) = run.step(step, fake.as_deref()) {
                    out.failures.push(format!("Step {}: {why}", i + 1));
                    out.step = Some(i + 1);
                    let texts = texts(&run.mirror, None).into_iter();
                    let texts = texts.filter(|t| !t.trim().is_empty()).take(SHOWN);
                    out.shown = texts
                        .map(|t| crate::runtime::cut(&t, SHOWN_BYTES))
                        .collect();
                    break;
                }
                if run.mirror.crashed.is_some() || run.cancelled() {
                    break;
                }
                if Instant::now() >= run.end {
                    let limit = TEST_LIMIT.as_secs();
                    out.failures
                        .push(format!("The test ran longer than {limit} s."));
                    break;
                }
            }
        }
    }
    for text in &run.refused {
        out.console.push(format!(
            "Not allowed in this test: {text} Run the space and allow this there first."
        ));
    }
    if let Some(reason) = &run.mirror.crashed {
        out.failures.push(format!("Stopped: {reason}"));
    }
    for line in &run.mirror.console {
        let at = line.origin.as_deref();
        let at = at.map(|o| format!(" ({o})")).unwrap_or_default();
        out.console.push(format!("{}{at}", line.text));
        if line.level == Level::Error {
            out.errors.push(format!("{}{at}", line.text));
        }
        // The reason of a crash is there already.
        if line.level == Level::Error && !test.errors && run.mirror.crashed.is_none() {
            out.failures.push(format!("Error line: {}{at}", line.text));
        }
    }
    run.send(Request::Close { instance: 1 });
    run.end = Instant::now() + Duration::from_secs(5);
    // The space still gets its time to close.
    run.cancel = Arc::default();
    run.until(Duration::from_secs(5), |r| r.closed);
    out.passed = out.failures.is_empty();
    out.ms = began.elapsed().as_millis() as u64;
    out
}

struct Run {
    client: Client,
    /// The files that a step selects are copies out of the space, in this folder.
    bundle: Option<Bundle>,
    files: PathBuf,
    picks: usize,
    /// The calls of the step `call`.
    asks: u64,
    mirror: Mirror,
    allow: Allow,
    saved: Option<Grants>,
    /// The rows that the test allows and the user has not.
    refused: Vec<String>,
    closed: bool,
    end: Instant,
    cancel: Arc<AtomicBool>,
}

impl Run {
    fn send(&self, request: Request) {
        let _ = self.client.tx.send(request);
    }

    fn take(&mut self, event: Event) {
        self.mirror.apply(&event);
        match event {
            Event::Closed { .. } => self.closed = true,
            Event::Consent { rows, .. } => {
                let yes = |key: &String| match &self.allow {
                    Allow::All(all) => *all,
                    Allow::Keys(keys) => keys.contains(key),
                };
                let mut grants = Vec::new();
                for row in &rows {
                    let known = FAKED.contains(&row.namespace.as_str())
                        || self.saved.as_ref().is_none_or(|s| s.covers(row));
                    if yes(&row.key) && !known {
                        self.refused.push(row.text.clone());
                    }
                    grants.push(row.answer(yes(&row.key) && known));
                }
                self.send(Request::Consent {
                    instance: 1,
                    grants,
                    remember: false,
                });
            }
            _ => {}
        }
    }

    fn until(&mut self, limit: Duration, done: impl Fn(&Run) -> bool) -> bool {
        let end = (Instant::now() + limit).min(self.end);
        while !done(self) {
            if self.cancelled() || Instant::now() >= end {
                return done(self);
            }
            // In short turns, so that a cancel is seen while nothing comes.
            match self
                .client
                .rx
                .recv_deadline(end.min(Instant::now() + QUIET))
            {
                Ok(event) => self.take(event),
                Err(flume::RecvTimeoutError::Timeout) => {}
                Err(flume::RecvTimeoutError::Disconnected) => return done(self),
            }
        }
        true
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Take events until none comes for a short time.
    fn settle(&mut self) {
        let end = (Instant::now() + Duration::from_secs(10)).min(self.end);
        while Instant::now() < end && !self.closed && !self.cancelled() {
            match self.client.rx.recv_timeout(QUIET) {
                Ok(event) => self.take(event),
                Err(_) => return,
            }
        }
    }

    fn step(&mut self, step: &Value, fake: Option<&Fake>) -> Result<(), String> {
        let (kind, body) = parts(step)?;
        match kind {
            "wait" => {
                let ms = body.as_u64().ok_or("`wait` takes milliseconds")?;
                self.until(Duration::from_millis(ms), |r| r.closed);
                return Ok(());
            }
            "kubiq" => {
                let fake = fake.ok_or("the step `kubiq` needs `kubiq` in the test")?;
                fake.set(body)?;
                self.until(workbench::EVENT_GAP * 2, |r| r.closed);
            }
            "pick" => {
                let (pick, ask) = self.patient(|mirror| {
                    let open = mirror.pick.as_ref();
                    let other = |what: &PickWhat| {
                        yes_or_no(what)
                            || matches!(what, PickWhat::Setup { .. } | PickWhat::SignIn { .. })
                    };
                    let open = open.filter(|p| !other(&p.ask.what));
                    let open = open.ok_or("no dialog for a selection is open")?;
                    Ok((open.id, open.ask.clone()))
                })?;
                let chosen = self.chosen(&ask, body)?;
                let request = Request::Picked {
                    instance: 1,
                    pick,
                    chosen: Chosen(chosen),
                    remember: false,
                    setup: None,
                };
                self.mirror.typed(&request);
                self.send(request);
            }
            "start" => {
                let yes = body.as_bool().ok_or("`start` takes `true` or `false`")?;
                let (pick, first) = self.patient(|mirror| {
                    let open = mirror.pick.as_ref();
                    let found = open.and_then(|p| match &p.ask.what {
                        PickWhat::Setup { start } => Some((p.id, start.first.clone())),
                        _ => None,
                    });
                    found.ok_or("no dialog for the start of an agent is open".into())
                })?;
                let request = Request::Picked {
                    instance: 1,
                    pick,
                    chosen: Chosen::default(),
                    remember: false,
                    setup: yes.then(|| Box::new(first)),
                };
                self.mirror.typed(&request);
                self.send(request);
            }
            "signIn" => {
                let (pick, url) = self.patient(|mirror| {
                    let open = mirror.pick.as_ref();
                    let found = open.and_then(|p| match &p.ask.what {
                        PickWhat::SignIn { url, .. } => Some((p.id, url.0.clone())),
                        _ => None,
                    });
                    found.ok_or("no dialog for a sign-in is open".into())
                })?;
                let answer: Option<BTreeMap<String, String>> = match body {
                    Value::Bool(false) => None,
                    _ => Some(serde_json::from_value(body.clone()).map_err(|_| {
                        "`signIn` takes the parameters of the answer, such as {\"code\": \"c1\"}, or `false`"
                    })?),
                };
                let request = Request::Picked {
                    instance: 1,
                    pick,
                    chosen: Chosen(answer.iter().map(|_| "yes".to_string()).collect()),
                    remember: false,
                    setup: None,
                };
                self.mirror.typed(&request);
                self.send(request);
                if let Some(answer) = answer {
                    crate::oidc::redirect(&url, &answer)?;
                }
            }
            "confirm" => {
                let yes = body.as_bool().ok_or("`confirm` takes `true` or `false`")?;
                let pick = self.patient(|mirror| {
                    let open = mirror.pick.as_ref().filter(|p| yes_or_no(&p.ask.what));
                    let open = open.ok_or("no dialog for a confirmation is open")?;
                    Ok(open.id)
                })?;
                let request = Request::Picked {
                    instance: 1,
                    pick,
                    chosen: Chosen(yes.then(|| "yes".to_string()).into_iter().collect()),
                    remember: false,
                    setup: None,
                };
                self.mirror.typed(&request);
                self.send(request);
            }
            "call" => {
                let call: Calling = serde_json::from_value(body.clone())
                    .map_err(|e| format!("`call` takes `function`, `args` and `agent`: {e}"))?;
                self.asks += 1;
                self.send(Request::Call {
                    instance: 1,
                    ask: self.asks,
                    function: call.function,
                    args: call.args,
                    agent: call.agent,
                });
            }
            "expect" => return self.patient(|mirror| met(mirror, body)),
            _ => {
                // What it needs can still be on its way, as for an expectation.
                let request = self.patient(|mirror| act(mirror, 1, step))?;
                if let Some(request) = request {
                    self.mirror.typed(&request);
                    self.send(request);
                }
            }
        }
        self.settle();
        Ok(())
    }

    /// The answer of a step `pick`: ids of the list, the value of a secret, or paths in the space. An
    /// empty list cancels.
    fn chosen(&mut self, ask: &PickAsk, body: &Value) -> Result<Vec<String>, String> {
        let names: Vec<String> = match body {
            Value::String(one) => vec![one.clone()],
            _ => serde_json::from_value(body.clone())
                .map_err(|_| "`pick` takes a list of names. An empty list cancels")?,
        };
        let PickWhat::File { select, .. } = &ask.what else {
            return Ok(names);
        };
        let bundle = self
            .bundle
            .as_ref()
            .ok_or("the files of the space are not readable")?;
        let mut out = Vec::new();
        for name in names {
            self.picks += 1;
            let folder = self.files.join(self.picks.to_string());
            let last = name.trim_end_matches('/').rsplit('/').next();
            let last = last.filter(|n| !["", ".", ".."].contains(n) && !n.contains('\\'));
            let to = folder.join(last.ok_or_else(|| format!("`{name}` is not a file name"))?);
            match select {
                FileSelect::Save => std::fs::create_dir_all(&folder),
                FileSelect::Folder => copy(bundle, name.trim_end_matches('/'), &to),
                _ => std::fs::create_dir_all(&folder)
                    .and_then(|_| std::fs::write(&to, bundle.read(&name)?)),
            }
            .map_err(|e| format!("`{name}` cannot be selected: {e}"))?;
            out.push(to.to_string_lossy().into_owned());
        }
        Ok(out)
    }

    /// Try until it works, for a short time.
    fn patient<T>(
        &mut self,
        mut want: impl FnMut(&Mirror) -> Result<T, String>,
    ) -> Result<T, String> {
        let end = (Instant::now() + PATIENCE).min(self.end);
        loop {
            let why = match want(&self.mirror) {
                Ok(found) => return Ok(found),
                Err(why) => why,
            };
            if Instant::now() >= end || self.mirror.crashed.is_some() || self.cancelled() {
                return Err(why);
            }
            if let Ok(event) = self.client.rx.recv_timeout(QUIET) {
                self.take(event);
            }
        }
    }
}

/// Does the dialog ask for a yes, and for no entry of a list?
fn yes_or_no(what: &PickWhat) -> bool {
    matches!(what, PickWhat::Confirm { .. } | PickWhat::Site { .. })
}

/// Copy a folder out of a space. The bundle says no to a path that leaves it.
fn copy(bundle: &Bundle, from: &str, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in bundle.list(from)? {
        let (from, to) = (format!("{from}/{}", entry.name), to.join(&entry.name));
        match entry.dir {
            true => copy(bundle, &from, &to)?,
            false => std::fs::write(to, bundle.read(&from)?)?,
        }
    }
    Ok(())
}

/// Every text that a surface shows, with the bindings of an A2UI surface resolved.
pub fn texts(mirror: &Mirror, surface: Option<&str>) -> Vec<String> {
    fn walk(value: &Value, model: &Value, out: &mut Vec<String>) {
        match value {
            Value::String(text) => out.push(text.clone()),
            Value::Array(list) => list.iter().for_each(|v| walk(v, model, out)),
            Value::Object(map) => {
                if let (1, Some(path)) = (map.len(), map.get("path").and_then(Value::as_str)) {
                    match model.pointer(path) {
                        Some(Value::String(text)) => out.push(text.clone()),
                        Some(Value::Null) | None => {}
                        Some(other) => out.push(other.to_string()),
                    }
                    return;
                }
                for (key, value) in map {
                    // Names, and not what a person reads.
                    if !["id", "component", "child", "children", "event"].contains(&key.as_str()) {
                        walk(value, model, out);
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for (id, held) in &mirror.surfaces {
        if surface.is_some_and(|s| s != id) {
            continue;
        }
        match held {
            Surface::A2ui {
                components,
                data_model,
                ..
            } => components
                .values()
                .for_each(|c| walk(c, data_model, &mut out)),
            Surface::Canvas { document, .. } => {
                let document = serde_json::to_value(document).unwrap_or_default();
                walk(&document, &Value::Null, &mut out);
            }
            Surface::Html { .. } | Surface::Nsh { .. } => {}
        }
    }
    out
}

/// The object of an `expect` step. Its keys are known.
fn expectation(want: &Value) -> Result<&serde_json::Map<String, Value>, String> {
    let known = [
        "surface", "text", "noText", "at", "equals", "toast", "console", "dialog",
    ];
    let map = want.as_object().ok_or("`expect` needs an object")?;
    match map.keys().find(|k| !known.contains(&k.as_str())) {
        Some(key) => Err(format!("`expect` has no key `{key}`")),
        None => Ok(map),
    }
}

/// Is this path the one of a test file?
pub fn is_test(file: &str) -> bool {
    let name = file.strip_prefix(FOLDER).and_then(|n| n.strip_prefix('/'));
    name.is_some_and(|n| n.ends_with(".json") && !n.contains('/'))
}

/// What is wrong with the text of a test file, each with its line and column. It runs nothing, so it
/// finds a step that no space can do, and not one that this space does not do.
pub fn faults(text: &str) -> Vec<((u32, u32), String)> {
    let test = match serde_json::from_str::<Test>(text) {
        Ok(test) => test,
        Err(e) => return vec![((e.line() as u32, e.column() as u32), e.to_string())],
    };
    let mut out = Vec::new();
    if let Some(value) = &test.kubiq
        && let Err(why) = Fake::parse(&value.to_string())
    {
        out.push(((0, 0), format!("`kubiq` is not readable: {why}")));
    }
    let starts = steps_at(text);
    for (i, step) in test.steps.iter().enumerate() {
        if let Err(why) = readable(step) {
            let at = starts.get(i).map(|at| crate::paths::place(text, *at));
            out.push((at.unwrap_or_default(), format!("Step {}: {why}", i + 1)));
        }
    }
    out
}

fn readable(step: &Value) -> Result<(), String> {
    let (kind, body) = parts(step)?;
    match kind {
        "wait" if !body.is_u64() => Err("`wait` takes milliseconds".into()),
        "start" | "confirm" if !body.is_boolean() => {
            Err(format!("`{kind}` takes `true` or `false`"))
        }
        "expect" => expectation(body).map(drop),
        "call" => serde_json::from_value::<Calling>(body.clone())
            .map(drop)
            .map_err(|e| format!("`call` takes `function`, `args` and `agent`: {e}")),
        "wait" | "start" | "confirm" | "click" | "fill" | "answer" | "kubiq" | "pick"
        | "signIn" => Ok(()),
        _ if STEPS.contains(&kind) => step_request(step).map(drop),
        _ => Err(format!("there is no step `{kind}`")),
    }
}

/// Where each step of a test starts in its text, which is good JSON.
fn steps_at(text: &str) -> Vec<usize> {
    let (mut out, mut depth, mut inside) = (Vec::new(), 0, false);
    let (mut key, mut next) = ("", false);
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        let blank = c.is_whitespace() || c == ',';
        if inside && depth == 2 && next && !blank && c != ']' {
            out.push(at);
            next = false;
        }
        match c {
            '"' => {
                let mut end = at;
                while let Some((i, c)) = chars.next() {
                    match c {
                        '\\' => drop(chars.next()),
                        '"' => {
                            end = i;
                            break;
                        }
                        _ => {}
                    }
                }
                if depth == 1 {
                    key = text.get(at + 1..end).unwrap_or_default();
                }
            }
            '{' | '[' => {
                depth += 1;
                if depth == 2 {
                    inside = c == '[' && key == "steps";
                    next = true;
                }
            }
            '}' | ']' => {
                depth -= 1;
                inside &= depth >= 2;
            }
            ',' if depth == 2 => next = true,
            _ => {}
        }
    }
    out
}

/// Does the space hold what an `expect` step wants?
pub fn met(mirror: &Mirror, want: &Value) -> Result<(), String> {
    let surface = want["surface"].as_str();
    let map = expectation(want)?;
    if map.keys().all(|k| k == "surface") {
        return match mirror.surfaces.contains_key(surface.unwrap_or_default()) {
            true => Ok(()),
            false => Err(format!("there is no surface `{}`", surface.unwrap_or(""))),
        };
    }
    let has = |text: &str| texts(mirror, surface).iter().any(|t| t.contains(text));
    if let Some(text) = want["text"].as_str()
        && !has(text)
    {
        return Err(format!("no surface shows `{text}`"));
    }
    if let Some(text) = want["noText"].as_str()
        && has(text)
    {
        return Err(format!("a surface shows `{text}`"));
    }
    if let Some(text) = want["toast"].as_str()
        && !mirror.toasts.iter().any(|t| t.contains(text))
    {
        return Err(format!("no toast with the text `{text}`"));
    }
    if let Some(text) = want["console"].as_str()
        && !mirror.console.iter().any(|l| l.text.contains(text))
    {
        return Err(format!("no console line with the text `{text}`"));
    }
    if let Some(text) = want["dialog"].as_str() {
        let front = serde_json::to_value(mirror.dialogs.first()).unwrap_or_default();
        let says = |key: &str| front[key].as_str().is_some_and(|t| t.contains(text));
        if !says("title") && !says("text") {
            return Err(format!("no dialog with the text `{text}` is open"));
        }
    }
    if let Some(at) = want["at"].as_str() {
        let all = serde_json::to_value(mirror).unwrap_or_default();
        let found = all.pointer(at).cloned().unwrap_or_default();
        if found != want["equals"] {
            return Err(format!("`{at}` is {found}, not {}", want["equals"]));
        }
    }
    Ok(())
}

/// The component that `want` names, by its id or by a text that it shows. A text alone stands for
/// `{"text": …}`.
fn find<'a>(
    mirror: &'a Mirror,
    want: &Value,
    fits: impl Fn(&Value) -> bool,
) -> Result<(&'a str, &'a str, &'a Value), String> {
    let text = want.as_str().or(want["text"].as_str());
    let (surface, id) = (want["surface"].as_str(), want["component"].as_str());
    if text.is_none() && id.is_none() {
        return Err("name a `text` or a `component`".into());
    }
    let mut found = Vec::new();
    for (name, held) in &mirror.surfaces {
        let Surface::A2ui { components, .. } = held else {
            continue;
        };
        if surface.is_some_and(|s| s != name) {
            continue;
        }
        for (key, component) in components {
            let named = id.is_none_or(|id| id == key);
            let says = text.is_none_or(|text| {
                ["label", "text", "title", "placeholder"]
                    .iter()
                    .any(|p| component[*p] == text)
            });
            if named && says && fits(component) {
                found.push((name.as_str(), key.as_str(), component));
            }
        }
    }
    let shown = text.or(id).unwrap_or_default();
    match found.as_slice() {
        [one] => Ok(*one),
        [] => Err(format!("there is no such component: `{shown}`")),
        more => Err(format!(
            "{} components fit `{shown}`. Name one with `component`: {}",
            more.len(),
            more.iter().map(|m| m.1).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// A click on a component with a handler. `context` adds what the component would add.
fn click(mirror: &Mirror, want: &Value) -> Result<Request, String> {
    let event = |c: &Value| {
        ["onClick", "action", "onPress"]
            .iter()
            .map(|p| c[*p]["event"].clone())
            .find(|e| e["name"].is_string())
    };
    let (surface, component, held) = find(mirror, want, |c| event(c).is_some())?;
    let event = event(held).unwrap_or_default();
    let mut context = match &event["context"] {
        Value::Object(map) => map.clone(),
        _ => Default::default(),
    };
    if let Some(more) = want["context"].as_object() {
        context.extend(more.clone());
    }
    Ok(Request::Action {
        instance: 1,
        surface: surface.into(),
        component: component.into(),
        name: event["name"].as_str().unwrap_or_default().into(),
        context: Value::Object(context),
    })
}

/// Write `value` into a control that is bound to the data model.
fn fill(mirror: &Mirror, want: &Value) -> Result<Request, String> {
    let bound = |c: &Value| {
        ["value", "checked", "selected"]
            .iter()
            .find_map(|p| c[*p]["path"].as_str().map(str::to_string))
    };
    let (surface, _, held) = find(mirror, want, |c| bound(c).is_some())?;
    Ok(Request::Input {
        instance: 1,
        surface: surface.into(),
        pointer: bound(held).unwrap_or_default(),
        value: want["value"].clone(),
    })
}
