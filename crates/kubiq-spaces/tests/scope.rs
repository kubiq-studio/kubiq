//! `space.scope`: a space of the project that it opens in, and a space of the application.

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use common::{Harness, manifest, space, write};
use kubiq_spaces::host::{House, Policy};
use kubiq_spaces::manifest::{Bound, Manifest};
use kubiq_spaces::proto::{Event, Level, Request};
use kubiq_spaces::scopes::{Effective, SpaceRules, SpaceScope, effective};

/// The settings. The project `p1` has a folder and rules of its own.
#[derive(Default)]
struct Settings {
    app: Mutex<SpaceRules>,
    project: Mutex<SpaceRules>,
    folder: PathBuf,
}

impl House for Settings {
    fn rules(&self, id: &str, project: Option<&str>) -> Effective {
        let of = self.project.lock().unwrap();
        effective(&self.app.lock().unwrap(), project.map(|_| &*of), id)
    }
    fn folder(&self, project: &str) -> Option<PathBuf> {
        (project == "p1").then(|| self.folder.clone())
    }
}

/// It says where its programs run and what the settings leave.
const SCRIPT: &str = r#"
import { fs, proc, scopes } from "kubiq";
const code = (p: Promise<unknown>) => p.then(() => "ok", (e) => `${e.code}: ${e.message}`);
const run = async () => {
  const at = await proc.exec("where").then((r) => r.stdout.trim(), (e) => e.code);
  console.log(`where [${at}]`);
  console.log(`read [${await code(fs.read("$project/a.txt"))}]`);
  console.log(`proc [${await scopes.has("proc")}]`);
  console.log("end");
};
run();
"#;

const WHERE: &str = "[[permissions.proc]]\nname = \"where\"\nprogram = \"pwd\"\nargs = []\n";

fn toml(scope: &str, more: &str) -> String {
    let head = format!("api = \"0.6\"\n{scope}");
    manifest(more).replace("api = \"0.1\"\n", &head)
}

const APP: &str = "scope = \"app\"\n";

struct Fixture {
    h: Harness,
    settings: Arc<Settings>,
    project: tempfile::TempDir,
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new(scope: &str) -> Fixture {
        let project = space(&[("a.txt", "a")]);
        let settings = Arc::new(Settings {
            folder: project.path().canonicalize().unwrap(),
            ..Settings::default()
        });
        let house = settings.clone();
        // `$project` of a host with no window is no way in either.
        let other = project.path().to_path_buf();
        let h = Harness::with(Policy::AllowAll, |o| {
            o.house = Some(house);
            o.project = Some(other);
        });
        let dir = space(&[("space.toml", &toml(scope, WHERE)), ("src/main.ts", SCRIPT)]);
        Fixture {
            h,
            settings,
            project,
            dir,
        }
    }

    fn open(&mut self) {
        self.h.send(Request::Open {
            instance: 1,
            path: self.dir.path().to_string_lossy().into_owned(),
            project: Some("p1".into()),
        });
    }

    /// The text between the brackets of the next line that starts with `what`.
    fn says(&mut self, what: &str) -> String {
        let line = self.h.line(&format!("{what} ["));
        let (_, rest) = line.text.split_once('[').unwrap();
        rest.trim_end_matches(']').to_string()
    }

    fn reload(&mut self, scope: &str) {
        write(self.dir.path(), &[("space.toml", &toml(scope, WHERE))]);
        self.h.send(Request::Reload { instance: 1 });
    }

    fn is_project(&self, at: &str) -> bool {
        Path::new(at) == self.project.path().canonicalize().unwrap()
    }
}

#[test]
fn a_space_of_the_application_has_no_project() {
    let mut f = Fixture::new("");
    f.open();
    let at = f.says("where");
    assert!(f.is_project(&at), "{at}");

    let mut f = Fixture::new(APP);
    f.open();
    let at = f.says("where");
    assert!(!f.is_project(&at) && Path::new(&at).is_absolute(), "{at}");
    let read = f.says("read");
    assert!(read.contains("has no project"), "{read}");
}

#[test]
fn the_rules_of_the_application_count_for_its_space() {
    let off = |rules: &Mutex<SpaceRules>| {
        let mut rules = rules.lock().unwrap();
        rules.set_scope(None, SpaceScope::Proc, Some(false));
    };
    // The project turned it off for its own spaces.
    for (scope, has) in [("", "false"), (APP, "true")] {
        let mut f = Fixture::new(scope);
        off(&f.settings.project);
        f.open();
        assert_eq!(f.says("proc"), has, "{scope}");
    }

    // A change of the rules of the project is no change for a space of the application.
    let mut f = Fixture::new(APP);
    f.open();
    f.h.line("end");
    off(&f.settings.project);
    f.h.send(Request::Rules);
    f.h.eval(1, "1");
    let again = |e: &Event| {
        matches!(e, Event::Console { line, .. }
            if line.level == Level::System && line.text.contains("settings for this space changed"))
    };
    assert!(!f.h.seen.iter().any(again));
    off(&f.settings.app);
    f.h.send(Request::Rules);
    f.h.wait(again);
    assert_eq!(f.says("proc"), "false");
}

#[test]
fn a_reload_changes_what_the_space_belongs_to() {
    let mut f = Fixture::new("");
    f.open();
    let at = f.says("where");
    assert!(f.is_project(&at), "{at}");
    f.h.line("end");

    f.reload(APP);
    let at = f.says("where");
    assert!(!f.is_project(&at), "{at}");
    f.h.line("end");

    // The instance still knows the project that it opened in.
    f.reload("");
    let at = f.says("where");
    assert!(f.is_project(&at), "{at}");
}

/// The old runtime has the folder and the rules of its old scope, so it does not go on when the new
/// version fails.
#[test]
fn a_new_scope_ends_the_old_runtime_also_when_the_load_fails() {
    let mut f = Fixture::new("");
    f.open();
    f.h.line("end");
    write(f.dir.path(), &[("src/main.ts", "throw new Error('no');")]);
    f.reload(APP);
    f.h.wait(|e| matches!(e, Event::Crashed { .. }));
    let goes_on =
        |e: &Event| matches!(e, Event::Console { line, .. } if line.text.contains("still running"));
    assert!(!f.h.seen.iter().any(goes_on));
}

#[test]
fn another_scope_asks_again_which_agents_reach_the_space() {
    let rows = |scope: &str| {
        let text = toml(scope, "[permissions.channel]\nfunctions = true\n");
        kubiq_spaces::grants::asks(&Manifest::parse(&text).unwrap(), &Default::default())
    };
    let (project, app) = (rows(""), rows(APP));
    assert_ne!(project[0].hash, app[0].hash);
    assert!(project[0].text.contains("its project") && app[0].text.contains("every project"));
}

#[test]
fn the_manifest_says_what_is_wrong() {
    let head = |api: &str, more: &str| {
        let text = manifest(more).replace("api = \"0.1\"\n", &format!("api = \"{api}\"\n{APP}"));
        Manifest::parse(&text)
    };
    assert_eq!(head("0.6", "").unwrap().space.scope, Bound::App);
    let old = head("0.5", "").unwrap_err();
    assert!(old.contains("space.scope `app` needs API 0.6"), "{old}");
    for root in ["$project", "$project/docs"] {
        let fs = format!("[[permissions.fs]]\nroot = \"{root}\"\n");
        let why = head("0.6", &fs).unwrap_err();
        assert!(why.contains(root) && why.contains("no project"), "{why}");
        // The same root is good in a space of a project.
        Manifest::parse(&manifest(&fs)).unwrap();
    }
    head("0.6", "[[permissions.fs]]\nroot = \"$home/notes\"\n").unwrap();
    let other = manifest("").replace("api = \"0.1\"\n", "scope = \"window\"\n");
    assert!(Manifest::parse(&other).is_err());
}
