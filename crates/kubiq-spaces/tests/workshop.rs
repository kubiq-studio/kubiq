//! The workshop: copies, writes that lose nothing, paths that stay inside, checks with places, and
//! a package that comes back as a space.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::{manifest, space, write};
use kubiq_spaces::host::{self, Client, House};
use kubiq_spaces::package;
use kubiq_spaces::proto::{Event, Request};
use kubiq_spaces::scopes::Effective;
use kubiq_spaces::testing::Setup;
use kubiq_spaces::workshop::{
    self, Config, FileInfo, Kind, Listed, Place, Problem, Progress, Report, Severity, Step, Taken,
    WorkOp, WorkReply,
};

struct Shop {
    _dir: tempfile::TempDir,
    config: Config,
    open: Vec<PathBuf>,
    setup: Setup,
}

fn setup() -> Setup {
    Setup {
        worker: common::worker(),
        ..Setup::default()
    }
}

fn shop() -> Shop {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        library: dir.path().join("library"),
        examples: dir.path().join("examples"),
        key: dir.path().join("author.key"),
    };
    write(
        &config.examples,
        &[
            ("demo/space.toml", COMMENTED),
            ("demo/src/main.ts", "export {};\n"),
            ("demo/.env", "SECRET=1"),
            ("demo/node_modules/x/index.js", "1"),
            ("not-a-space/readme.md", "hello"),
            ("notes.json", "{}"),
        ],
    );
    Shop {
        _dir: dir,
        config,
        open: Vec::new(),
        setup: setup(),
    }
}

const COMMENTED: &str = "# The demo.\nmanifest = 1\n\n[space] # who it is\nname = 'Demo'   # shown\nversion = \"1.2.0\"\nid = \"studio.demo\" # the data\napi = \"0.1\"\n\n[limits]\nstep_ms = 500\n";

impl Shop {
    fn run(&self, op: WorkOp) -> Result<WorkReply, String> {
        workshop::run(&self.config, &self.setup, &self.open, op)
    }
    fn demo(&self) -> String {
        text(&self.config.examples.join("demo"))
    }
    fn list(&self) -> Vec<Listed> {
        match self.run(WorkOp::List).unwrap() {
            WorkReply::List { spaces } => spaces,
            other => panic!("{other:?}"),
        }
    }
    fn space(&self, op: WorkOp) -> (Listed, Vec<String>) {
        match self.run(op).unwrap() {
            WorkReply::Space { space, left_out } => (space, left_out),
            other => panic!("{other:?}"),
        }
    }
    fn copy(&self, path: &str, name: &str) -> (Listed, Vec<String>) {
        self.space(WorkOp::Clone {
            path: path.into(),
            name: name.into(),
            place: Place::Library,
        })
    }
    /// A space that the user may write into.
    fn own(&self) -> std::path::PathBuf {
        self.copy(&self.demo(), "Own").0.path.into()
    }
    fn read(&self, path: &str, file: &str) -> Result<(String, String), String> {
        let (path, file) = (path.into(), file.into());
        match self.run(WorkOp::Read { path, file })? {
            WorkReply::Text(t) => Ok((t.text, t.hash)),
            other => panic!("{other:?}"),
        }
    }
    fn write(
        &self,
        path: &str,
        file: &str,
        text: &str,
        hash: Option<&str>,
    ) -> Result<String, String> {
        let op = WorkOp::Write {
            path: path.into(),
            file: file.into(),
            text: text.into(),
            hash: hash.map(String::from),
        };
        match self.run(op)? {
            WorkReply::Written { hash } => Ok(hash),
            other => panic!("{other:?}"),
        }
    }
    fn check(&self, path: &str) -> Report {
        match self.run(WorkOp::Check { path: path.into() }).unwrap() {
            WorkReply::Checked(report) => report,
            other => panic!("{other:?}"),
        }
    }
    fn files(&self, path: &str) -> Vec<FileInfo> {
        match self.run(WorkOp::Files { path: path.into() }).unwrap() {
            WorkReply::Files(files) => files.files,
            other => panic!("{other:?}"),
        }
    }
    fn pack(&self, path: &str) -> workshop::Packed {
        match self.run(WorkOp::Pack { path: path.into() }).unwrap() {
            WorkReply::Packed(packed) => packed,
            other => panic!("{other:?}"),
        }
    }
    fn add(&self, path: &Path) -> Result<WorkReply, String> {
        self.run(WorkOp::Add { path: text(path) })
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[test]
fn a_copy_has_an_id_of_its_own_and_keeps_the_rest_of_the_manifest() {
    let shop = shop();
    let (copy, left_out) = shop.copy(&shop.demo(), "My \"demo\"");
    assert_eq!((copy.kind, copy.editable), (Kind::Mine, true));
    assert_eq!(copy.name, "My \"demo\"");
    assert!(left_out.is_empty(), "{left_out:?}");
    let root = Path::new(&copy.path);
    assert_eq!(root.file_name().unwrap(), "my-demo");
    let toml = std::fs::read_to_string(root.join("space.toml")).unwrap();
    let id = copy.id.as_str();
    let tail = id.strip_prefix("local.my-demo-").expect(id);
    assert!(tail.len() == 8 && tail.chars().all(|c| c.is_ascii_hexdigit()));
    let wanted = COMMENTED
        .replace("\"studio.demo\"", &format!("\"{id}\""))
        .replace("'Demo'", "'My \"demo\"'");
    assert_eq!(toml, wanted);
    assert!(!root.join(".env").exists() && !root.join("node_modules").exists());
    assert!(root.join("src/main.ts").is_file());

    // The same name again.
    let (second, _) = shop.copy(&shop.demo(), "My \"demo\"");
    assert!(second.path.ends_with("my-demo-2"), "{}", second.path);
    assert_eq!(second.name, "My \"demo\" 2");
    // The name of the folder of the packages is not free either.
    let (packages, _) = shop.copy(&shop.demo(), "Packages");
    assert!(packages.path.ends_with("packages-2"));
    assert!(
        shop.run(WorkOp::Clone {
            path: shop.demo(),
            name: "  ".into(),
            place: Place::Library,
        })
        .is_err()
    );

    let kinds: Vec<Kind> = shop.list().iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [Kind::Example, Kind::Mine, Kind::Mine, Kind::Mine]);
    let left: Vec<_> = std::fs::read_dir(&shop.config.library).unwrap().collect();
    assert_eq!(left.len(), 3, "a half-made folder is left");
}

#[test]
fn a_new_space_passes_the_check() {
    let shop = shop();
    for template in kubiq_spaces::template::TEMPLATES {
        let (made, _) = shop.space(WorkOp::New {
            name: format!("Try {template}"),
            template: template.into(),
            place: Place::Library,
        });
        let report = shop.check(&made.path);
        assert_eq!(report.problems, [], "{template}");
        assert_eq!(report.modules, 1);
    }
    let bad = shop.run(WorkOp::New {
        name: "x".into(),
        template: "../y".into(),
        place: Place::Library,
    });
    assert!(bad.is_err());
    assert_eq!(
        shop.list().len(),
        kubiq_spaces::template::TEMPLATES.len() + 1
    );
}

#[cfg(unix)]
#[test]
fn a_copy_and_a_read_do_not_follow_a_link_out_of_the_space() {
    use std::os::unix::fs::symlink;
    let shop = shop();
    let out = space(&[("secret.txt", "secret")]);
    let demo = shop.own();
    symlink(out.path().join("secret.txt"), demo.join("link.txt")).unwrap();
    symlink(out.path(), demo.join("away")).unwrap();
    symlink(&demo, demo.join("loop")).unwrap();
    symlink(demo.join("src/main.ts"), demo.join("inside.ts")).unwrap();

    let demo = text(&demo);
    let (copy, left_out) = shop.copy(&demo, "Copy");
    assert_eq!(left_out, ["away", "link.txt", "loop"]);
    let copied = Path::new(&copy.path).join("inside.ts");
    assert!(copied.symlink_metadata().unwrap().is_file());

    let names: Vec<String> = shop.files(&demo).into_iter().map(|f| f.path).collect();
    assert_eq!(names, ["src", "src/main.ts", "inside.ts", "space.toml"]);
    shop.write(&demo, "src/new.txt", "x", None).unwrap();
    assert!(shop.read(&demo, "link.txt").is_err());
    assert!(shop.read(&demo, "away/secret.txt").is_err());
    for file in ["away/new.txt", "away/deep/new.txt", "link.txt"] {
        assert!(shop.write(&demo, file, "x", None).is_err(), "{file}");
    }
    let hash = kubiq_spaces::grants::sha256_hex(b"secret");
    assert!(shop.write(&demo, "link.txt", "x", Some(&hash)).is_err());
    assert!(!out.path().join("new.txt").exists() && !out.path().join("deep").exists());
    let secret = std::fs::read_to_string(out.path().join("secret.txt")).unwrap();
    assert_eq!(secret, "secret");
}

#[test]
fn a_write_never_replaces_what_the_editor_did_not_read() {
    let shop = shop();
    let example = shop.write(&shop.demo(), "src/new.ts", "x", None);
    assert!(example.unwrap_err().contains("read-only"));
    let demo = text(&shop.own());
    let file = Path::new(&demo).join("src/main.ts");
    let (_, first) = shop.read(&demo, "src/main.ts").unwrap();
    let second = shop
        .write(&demo, "src/main.ts", "one", Some(&first))
        .unwrap();
    assert_ne!(first, second);
    // The hash that a write gives is the one for the next write.
    std::fs::write(&file, "somebody else").unwrap();
    let why = shop
        .write(&demo, "src/main.ts", "two", Some(&second))
        .unwrap_err();
    assert!(workshop::is_conflict(&why), "{why}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "somebody else");
    std::fs::remove_file(&file).unwrap();
    let why = shop
        .write(&demo, "src/main.ts", "two", Some(&second))
        .unwrap_err();
    assert!(workshop::is_conflict(&why), "{why}");

    shop.write(&demo, "src/view/deep/a.ts", "new", None)
        .unwrap();
    let why = shop
        .write(&demo, "src/view/deep/a.ts", "newer", None)
        .unwrap_err();
    assert!(why.contains("exists"), "{why}");
    assert!(!workshop::is_conflict(&why));
}

#[test]
fn a_file_name_does_not_leave_the_space() {
    let shop = shop();
    let demo = text(&shop.own());
    write(&shop.config.library, &[("notes.json", "{}")]);
    let absolute = text(&shop.config.library.join("notes.json"));
    for file in [
        "../notes.json",
        "src/../../notes.json",
        absolute.as_str(),
        "..\\notes.json",
        ".env",
        ".git/config",
        "node_modules/x/index.js",
        "",
        ".",
    ] {
        assert!(shop.read(&demo, file).is_err(), "read {file}");
        assert!(shop.write(&demo, file, "x", None).is_err(), "write {file}");
    }
    let notes = std::fs::read_to_string(absolute).unwrap();
    assert_eq!(notes, "{}");
}

#[test]
fn only_a_space_that_is_listed_or_open_can_be_named() {
    let mut shop = shop();
    let other = space(&[("src/main.ts", "export {};")]);
    let path = text(other.path());
    let all = |path: &str| {
        let (path, file) = (path.to_string(), "src/main.ts".to_string());
        [
            WorkOp::Files { path: path.clone() },
            WorkOp::Check { path: path.clone() },
            WorkOp::Pack { path: path.clone() },
            WorkOp::Clone {
                path: path.clone(),
                name: "x".into(),
                place: Place::Library,
            },
            WorkOp::Read {
                path: path.clone(),
                file: file.clone(),
            },
            WorkOp::Write {
                path,
                file,
                text: String::new(),
                hash: None,
            },
        ]
    };
    for op in all(&path) {
        let why = shop.run(op).unwrap_err();
        assert!(why.contains("not on the list"), "{why}");
    }
    // A folder above a space is not the space.
    for op in all(&text(&shop.config.examples)) {
        assert!(shop.run(op).is_err());
    }

    shop.open = vec![other.path().to_path_buf()];
    assert!(shop.read(&path, "src/main.ts").is_ok());
    shop.open.clear();

    shop.add(other.path()).unwrap();
    shop.add(other.path()).unwrap();
    let added: Vec<Listed> = shop.list().into_iter().filter(|s| s.forgettable).collect();
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].kind, Kind::Added);
    shop.write(&path, "src/new.ts", "1", None).unwrap();

    shop.run(WorkOp::Forget { path: path.clone() }).unwrap();
    assert!(other.path().join("src/new.ts").is_file());
    assert!(shop.read(&path, "src/main.ts").is_err());
    // An example stays.
    assert!(shop.run(WorkOp::Forget { path: shop.demo() }).is_err());

    let empty = tempfile::tempdir().unwrap();
    assert!(shop.add(empty.path()).is_err());
    write(empty.path(), &[("bad.kubiqspace", "not a zip")]);
    assert!(shop.add(&empty.path().join("bad.kubiqspace")).is_err());
}

#[test]
fn a_space_that_is_gone_stays_on_the_list_until_it_is_forgotten() {
    let shop = shop();
    let other = space(&[("src/main.ts", "export {};")]);
    shop.add(other.path()).unwrap();
    let path = shop.list().pop().unwrap().path;
    drop(other);
    assert!(shop.list().pop().unwrap().error.is_some());
    shop.run(WorkOp::Forget { path }).unwrap();
    assert_eq!(shop.list().len(), 1);
    // A damaged list is not written over.
    let file = shop.config.library.join("added.json");
    std::fs::write(&file, "[\"/a\"").unwrap();
    let again = space(&[("src/main.ts", "export {};")]);
    assert!(shop.add(again.path()).is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "[\"/a\"");
    assert_eq!(shop.list().len(), 1);
}

#[test]
fn a_package_goes_into_the_library_opens_and_can_be_copied() {
    let shop = shop();
    let packed = shop.pack(&shop.demo());
    let path = Path::new(&packed.path);
    assert_eq!(path.file_name().unwrap(), "studio.demo-1.2.0.kubiqspace");
    assert_eq!(packed.files, 2);
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(bytes.len() as u64, packed.bytes);
    assert_eq!(kubiq_spaces::grants::sha256_hex(&bytes), packed.sha256);
    assert!(package::verify(&bytes).is_ok());
    // Again, over the first one. It is on the list once.
    shop.pack(&shop.demo());
    let listed: Vec<Listed> = shop.list();
    let one: Vec<_> = listed.iter().filter(|s| s.kind == Kind::Package).collect();
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].path, packed.path);
    assert!(!one[0].editable && one[0].forgettable);

    let names: Vec<String> = shop
        .files(&packed.path)
        .into_iter()
        .map(|f| f.path)
        .collect();
    assert_eq!(names, ["src", "src/main.ts", "space.toml"]);
    let (_, hash) = shop.read(&packed.path, "src/main.ts").unwrap();
    for hash in [None, Some(hash.as_str())] {
        let why = shop
            .write(&packed.path, "src/main.ts", "x", hash)
            .unwrap_err();
        assert!(why.contains("read-only"), "{why}");
    }
    assert!(
        shop.run(WorkOp::Pack {
            path: packed.path.clone()
        })
        .is_err()
    );
    assert_eq!(std::fs::read(path).unwrap(), bytes);

    let (copy, _) = shop.copy(&packed.path, "From a package");
    let toml = std::fs::read_to_string(Path::new(&copy.path).join("space.toml")).unwrap();
    assert!(
        toml.contains(&format!("id = \"{}\" # the data", copy.id))
            && copy.id.starts_with("local.from-a-package-"),
        "{toml}"
    );
    assert_eq!(shop.check(&copy.path).errors(), 0);

    // From another machine: the file alone.
    let other = self::shop();
    let place = other.config.examples.join("../given.kubiqspace");
    std::fs::copy(path, &place).unwrap();
    other.add(&place).unwrap();
    let given = other.list().pop().unwrap();
    assert_eq!((given.kind, given.name.as_str()), (Kind::Package, "Demo"));
}

fn at(p: &Problem) -> (&str, u32, u32) {
    (p.file.as_str(), p.line, p.col)
}

#[test]
fn a_check_says_every_problem_and_where_it_is() {
    let shop = shop();
    let demo = shop.demo();
    let root = shop.config.examples.join("demo");
    write(
        &root,
        &[
            (
                "src/main.ts",
                "import { ui, nothing } from \"kubiq\";\nimport \"./bad\";\nimport \"./worse\";\nimport x from './none';\nimport d from \"./d.json\";\nui; nothing; x; d;\n",
            ),
            ("src/bad.ts", "const a = 1;\nconst é = ;\n"),
            ("src/worse.tsx", "export const w = <Row>;\n"),
            ("src/d.json", "{\n  \"a\": 1,\n}"),
        ],
    );
    let report = shop.check(&demo);
    let places: Vec<_> = report.problems.iter().map(at).collect();
    assert!(places.contains(&("src/main.ts", 1, 14)), "{places:?}");
    assert!(places.contains(&("src/main.ts", 4, 15)), "{places:?}");
    assert!(places.contains(&("src/bad.ts", 2, 11)), "{places:?}");
    assert!(places.contains(&("src/d.json", 3, 1)), "{places:?}");
    assert!(places.iter().any(|p| p.0 == "src/worse.tsx"), "{places:?}");
    assert_eq!(report.errors(), 5);
    // `package::check` refuses it too.
    let bundle = kubiq_spaces::bundle::Bundle::folder(&root).unwrap();
    assert!(package::check(&bundle).is_err());
}

/// A new space, with these files over the ones of the template.
fn with(shop: &Shop, files: &[(&str, &str)]) -> String {
    let (space, _) = shop.space(WorkOp::New {
        name: "Checked".into(),
        template: "a2ui".into(),
        place: Place::Library,
    });
    common::write(Path::new(&space.path), files);
    space.path
}

#[test]
fn a_check_finds_each_error_and_a_part_of_the_logic() {
    let shop = shop();
    let main = "import { gone } from \"./b\";\nconst a = 1;\nconst a = 2;\nbreak;\n";
    let path = with(
        &shop,
        &[
            ("src/main.tsx", main),
            ("src/b.ts", "export const gone = 1;\nconsle.log(gone);\n"),
            // No module imports it.
            ("src/later.ts", "export const x = ;\n"),
            (
                "tests/one.json",
                "{\n  \"steps\": [\n    {\"wait\": 1},\n    {\"clik\": \"Add\"}\n  ]\n}\n",
            ),
            ("tests/two.json", "{\n  \"steps\": [,]\n}\n"),
        ],
    );
    let report = shop.check(&path);
    let found: Vec<_> = report.problems.iter().map(|p| (p.level, at(p))).collect();
    use Severity::{Error, Warning};
    for want in [
        (Error, ("src/main.tsx", 3, 7)),
        (Error, ("src/main.tsx", 4, 1)),
        (Warning, ("src/main.tsx", 1, 10)),
        (Warning, ("src/b.ts", 2, 1)),
        (Warning, ("src/later.ts", 1, 18)),
        (Error, ("tests/one.json", 4, 5)),
    ] {
        assert!(
            found.contains(&want),
            "{want:?} is not in {:#?}",
            report.problems
        );
    }
    let mut tests = report
        .problems
        .iter()
        .filter(|p| p.file == "tests/two.json");
    assert_eq!(tests.next().map(|p| p.line), Some(2));
}

/// What only the script engine refuses. It compiles in the worker and runs nothing.
#[test]
fn the_script_engine_compiles_each_module() {
    let shop = shop();
    let path = with(
        &shop,
        &[
            (
                "src/main.tsx",
                "import \"./b\";\nthrow new Error(\"it ran\");\n",
            ),
            (
                "src/b.ts",
                "export const ok = 1;\n\nexport const r = /(?<a>x)(?<a>y)/;\n",
            ),
        ],
    );
    let report = shop.check(&path);
    let [one] = &report.problems[..] else {
        panic!("{report:#?}")
    };
    // The engine gives a pattern no place.
    assert_eq!(
        (one.level, one.file.as_str()),
        (Severity::Error, "src/b.ts"),
        "{one:?}"
    );

    let mark = "const mark = (c: unknown, _: unknown) => c;\ntype T = number;\n@mark class A {}\nconsole.log(A);\n";
    write(
        Path::new(&path),
        &[("src/main.tsx", mark), ("src/b.ts", "")],
    );
    let report = shop.check(&path);
    let one = report.problems.iter().find(|p| p.level == Severity::Error);
    assert_eq!(one.map(at), Some(("src/main.tsx", 3, 1)), "{report:#?}");
}

#[test]
fn a_text_is_checked_as_if_it_were_a_file() {
    let shop = shop();
    let path = with(&shop, &[]);
    let check = |file: &str, text: &str| -> Result<Report, String> {
        let op = WorkOp::CheckText {
            path: path.clone(),
            file: file.into(),
            text: text.into(),
        };
        match shop.run(op)? {
            WorkReply::Checked(report) => Ok(report),
            other => panic!("{other:?}"),
        }
    };
    let ok = check(
        "src/new.ts",
        "import { state } from \"kubiq\";\nexport const n = state.get(\"n\");\n",
    );
    assert_eq!(ok.unwrap().problems, []);
    let bad = check(
        "src/new.ts",
        "import { x } from \"./none\";\nx();\nnone();\n",
    )
    .unwrap();
    let found: Vec<_> = bad.problems.iter().map(|p| (p.level, p.line)).collect();
    assert_eq!(
        found,
        [(Severity::Error, 1), (Severity::Warning, 3)],
        "{bad:#?}"
    );
    assert_eq!(
        check("space.toml", "manifest = 1\n[space\n")
            .unwrap()
            .errors(),
        1
    );
    assert_eq!(
        check("tests/a.json", "{\"steps\": [{\"no\": 1}]}")
            .unwrap()
            .errors(),
        1
    );
    assert!(check("../out.ts", "1").is_err());
    assert!(check("src/a.css", "a {}").is_err());
    assert!(!Path::new(&path).join("src/new.ts").exists());
}

/// A deep source fills the stack of a normal thread.
#[test]
fn a_deep_source_does_not_end_the_host() {
    let shop = shop();
    let deep = format!(
        "export const a = {}1{};\n",
        "(".repeat(20_000),
        ")".repeat(20_000)
    );
    let path = with(&shop, &[("src/main.tsx", &deep)]);
    shop.check(&path);
    // Each of these fills the stack of the check too.
    for open in ["(", "[", "!", "a?(", "`${"] {
        let deep = format!("export const a = {}", open.repeat(2_000_000));
        let path = with(&shop, &[("src/main.tsx", &deep), ("src/other.ts", &deep)]);
        let found = shop.check(&path).problems;
        let says = |p: &Problem| p.text.contains("levels of brackets");
        assert!(found.iter().any(says), "{open}: {found:?}");
    }
}

#[test]
fn a_check_of_the_manifest_has_places() {
    let shop = shop();
    let demo = shop.demo();
    let root = shop.config.examples.join("demo");
    let check = |toml: &str| {
        std::fs::write(root.join("space.toml"), toml).unwrap();
        shop.check(&demo).problems
    };
    let of = |toml: &str, line: u32| {
        let found = check(toml);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            (found[0].file.as_str(), found[0].line),
            ("space.toml", line)
        );
        found[0].clone()
    };
    // Not TOML, a key that is unknown, a value that is wrong, an entry that is not there.
    of("manifest = 1\n[space\n", 2);
    let unknown = of(&manifest("nmae = \"x\"\n"), 7);
    assert!(unknown.text.contains("nmae"), "{unknown:?}");
    of(&manifest("").replace("test.space", "Test Space"), 3);
    of(&manifest("entry = \"src/no.ts\"\n"), 7);
    of(&manifest("").replace("\"0.1\"", "\"99.0\""), 6);
    let missing = of(&manifest("").replace("api = \"0.1\"\n", ""), 2);
    assert_eq!(missing.level, Severity::Warning);
    let lib = "[libs]\nd = { path = \"src/main.ts\" }\n";
    assert_eq!(of(&manifest(lib), 8).level, Severity::Warning);

    let asks = manifest("[permissions.http]\nhosts = [\"api.example.com\"]\n");
    std::fs::write(root.join("space.toml"), asks).unwrap();
    let report = shop.check(&demo);
    assert_eq!(report.problems, []);
    assert_eq!((report.modules, report.permissions.len()), (1, 1));
    assert!(report.api.is_some());
}

/// The check of the editor and the one of `pack` agree on the showcases.
#[test]
fn the_showcases_pass() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("showcases");
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        library: dir.path().join("library"),
        examples,
        key: dir.path().join("author.key"),
    };
    let shop = Shop {
        _dir: dir,
        config,
        open: Vec::new(),
        setup: setup(),
    };
    let listed = shop.list();
    assert!(listed.len() >= 8);
    for one in listed {
        let bundle = kubiq_spaces::bundle::Bundle::open(Path::new(&one.path)).unwrap();
        let agreed = package::check(&bundle).is_ok();
        let report = shop.check(&one.path);
        assert_eq!(report.errors() == 0, agreed, "{}", one.path);
        // Authors copy from them, so the check finds nothing at all.
        assert_eq!(report.problems, [], "{}", one.path);
    }
}

#[test]
fn the_host_answers_with_the_ticket_and_keeps_the_order() {
    let shop = shop();
    let answers = |config: Option<Config>, ops: Vec<WorkOp>| {
        let mut options = kubiq_spaces::host::HostOptions::new(shop.config.library.join("data"));
        options.workshop = config;
        let client = kubiq_spaces::host::spawn(options);
        for (ticket, op) in ops.iter().enumerate() {
            let (ticket, op) = (ticket as u64, op.clone());
            client
                .tx
                .send(Request::Work {
                    ticket,
                    op,
                    project: None,
                })
                .unwrap();
        }
        let mut out = Vec::new();
        while out.len() < ops.len() {
            if let Event::Work { ticket, result } = client.rx.recv_timeout(common::WAIT).unwrap() {
                assert_eq!(ticket, out.len() as u64);
                out.push(result);
            }
        }
        out
    };
    let path = text(&shop.own());
    let write = |n: u32| WorkOp::Write {
        path: path.clone(),
        file: format!("src/{n}.ts"),
        text: n.to_string(),
        hash: None,
    };
    let given = answers(
        Some(shop.config.clone()),
        vec![write(1), write(1), WorkOp::List],
    );
    assert!(given[0].is_ok() && given[1].is_err() && given[2].is_ok());
    assert!(answers(None, vec![WorkOp::List])[0].is_err());
}

#[test]
fn a_project_has_its_own_spaces() {
    let mut shop = shop();
    let project = tempfile::tempdir().unwrap();
    let make = |name: &str| WorkOp::New {
        name: name.into(),
        template: "a2ui".into(),
        place: Place::Project,
    };
    assert!(shop.run(make("Board")).unwrap_err().contains("project"));
    shop.setup.project = Some(project.path().into());
    let (made, _) = shop.space(make("Board"));
    assert_eq!(made.kind, Kind::Project);
    let real = project.path().canonicalize().unwrap();
    assert_eq!(made.path, text(&real.join("spaces/board")));
    assert!(!made.id.is_empty());
    assert_eq!(made.manifest.as_ref().unwrap().space.id, made.id);
    assert!(shop.list().iter().any(|s| s.path == made.path));
    // The project itself can be a space.
    write(
        project.path(),
        &[("space.toml", &manifest("")), ("src/main.ts", "")],
    );
    assert!(shop.list().iter().any(|s| s.path == text(&real)));
    shop.setup.project = None;
    assert!(!shop.list().iter().any(|s| s.kind == Kind::Project));
}

#[cfg(unix)]
#[test]
fn a_link_does_not_lead_a_new_space_out_of_the_project() {
    let mut shop = shop();
    let (project, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::os::unix::fs::symlink(other.path(), project.path().join("spaces")).unwrap();
    shop.setup.project = Some(project.path().into());
    let made = shop.run(WorkOp::New {
        name: "Board".into(),
        template: "a2ui".into(),
        place: Place::Project,
    });
    assert!(made.unwrap_err().contains("leads out"));
    assert_eq!(std::fs::read_dir(other.path()).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn a_link_does_not_make_a_space_from_elsewhere_one_of_the_project() {
    use std::os::unix::fs::symlink;
    let mut shop = shop();
    let project = tempfile::tempdir().unwrap();
    let other = space(&[("src/main.ts", "")]);
    shop.add(other.path()).unwrap();
    std::fs::create_dir_all(project.path().join("spaces")).unwrap();
    std::fs::create_dir_all(&shop.config.library).unwrap();
    symlink(other.path(), project.path().join("spaces/x")).unwrap();
    symlink(other.path(), shop.config.library.join("x")).unwrap();
    shop.setup.project = Some(project.path().into());
    let real = text(&other.path().canonicalize().unwrap());
    let list = shop.list();
    let kinds: Vec<Kind> = list
        .iter()
        .filter(|s| s.path == real)
        .map(|s| s.kind)
        .collect();
    assert_eq!(kinds, [Kind::Added]);
}

#[test]
fn a_file_gets_another_name_and_goes() {
    let shop = shop();
    let path = text(&shop.own());
    let rename = |file: &str, to: &str| {
        shop.run(WorkOp::Rename {
            path: path.clone(),
            file: file.into(),
            to: to.into(),
        })
    };
    let delete = |file: &str| {
        shop.run(WorkOp::Delete {
            path: path.clone(),
            file: file.into(),
        })
    };
    assert_eq!(rename("src/main.ts", "src/lib/a.ts"), Ok(WorkReply::Done));
    assert!(shop.read(&path, "src/lib/a.ts").is_ok());
    for (file, to) in [
        ("space.toml", "x.toml"),
        ("src/lib/a.ts", "space.toml"),
        ("src/lib/a.ts", "../a.ts"),
        ("src/lib/a.ts", "src/lib/a.ts"),
        ("src/lib", "src/other"),
        ("../../notes.json", "a.json"),
    ] {
        assert!(rename(file, to).is_err(), "{file} to {to}");
    }
    assert!(delete("space.toml").is_err());
    assert!(delete("src").is_err());
    assert!(delete("../../notes.json").is_err());
    assert_eq!(delete("src/lib/a.ts"), Ok(WorkReply::Done));
    assert!(shop.read(&path, "src/lib/a.ts").is_err());
}

#[test]
fn a_library_gets_its_hash_and_the_manifest_keeps_its_comments() {
    let shop = shop();
    let path = text(&shop.own());
    let toml = format!("{COMMENTED}\n[libs.\"a\"] # why\npath = \"vendor/a.js\"\n");
    write(
        Path::new(&path),
        &[
            ("space.toml", &toml),
            ("vendor/a.js", "export const a = 1;\n"),
        ],
    );
    shop.run(WorkOp::PinLibs { path: path.clone() }).unwrap();
    let (text, _) = shop.read(&path, "space.toml").unwrap();
    let hash = kubiq_spaces::grants::sha256_hex(b"export const a = 1;\n");
    assert!(text.contains(&hash), "{text}");
    assert!(text.contains("# why") && text.contains("# who it is"));
}

/// The way from a folder of the user into the registry.
#[test]
fn a_space_of_a_normal_folder_is_published_signed_and_a_version_never_changes() {
    let mut shop = shop();
    let work = tempfile::tempdir().unwrap();
    let make = |at: &str| WorkOp::New {
        name: "Board".into(),
        template: "a2ui".into(),
        place: Place::Folder(at.into()),
    };
    assert!(shop.run(make("work")).unwrap_err().contains("not a folder"));
    let (made, _) = shop.space(make(&text(work.path())));
    let root = work.path().canonicalize().unwrap().join("board");
    assert_eq!(
        (made.path.as_str(), made.kind),
        (text(&root).as_str(), Kind::Added)
    );
    // It is a project of its own, and it is on the list once.
    shop.setup.project = Some(root.clone());
    shop.setup.worker = common::worker();
    let here: Vec<_> = shop
        .list()
        .into_iter()
        .filter(|s| s.path == made.path)
        .collect();
    assert_eq!(here.len(), 1);
    assert_eq!(here[0].kind, Kind::Project);

    let publish = |shop: &Shop, version: &str| -> Result<workshop::Packed, String> {
        let op = WorkOp::Publish {
            path: made.path.clone(),
            version: version.into(),
            agreed: None,
        };
        match shop.run(op)? {
            WorkReply::Packed(packed) => Ok(packed),
            other => panic!("{other:?}"),
        }
    };
    assert!(publish(&shop, "soon").is_err());
    let first = publish(&shop, "0.1.0").unwrap();
    assert!(first.signer.is_some());
    let bytes = std::fs::read(&first.path).unwrap();
    assert!(
        publish(&shop, "0.1.0")
            .unwrap_err()
            .contains("never changes")
    );
    // What an agent packs has no signature, and it does not take the place of one that has.
    let pack = WorkOp::Pack {
        path: made.path.clone(),
    };
    assert!(shop.run(pack).unwrap_err().contains("published"));
    assert_eq!(std::fs::read(&first.path).unwrap(), bytes);

    // The next one has the same author, and the manifest has its version.
    let second = publish(&shop, "0.2.0").unwrap();
    assert_eq!(second.signer, first.signer);
    let toml = std::fs::read_to_string(root.join("space.toml")).unwrap();
    assert!(toml.contains("version = \"0.2.0\""), "{toml}");
    let packages = shop.list().into_iter().filter(|s| s.kind == Kind::Package);
    assert_eq!(packages.count(), 2, "the older version stays");

    // What does not pass is not published, and nothing changes.
    write(&root, &[("src/broken.ts", "const = ;")]);
    let main = std::fs::read_to_string(root.join("src/main.tsx")).unwrap();
    write(
        &root,
        &[("src/main.tsx", &format!("import \"./broken\";\n{main}"))],
    );
    assert!(publish(&shop, "0.3.0").unwrap_err().contains("errors"));
    let toml = std::fs::read_to_string(root.join("space.toml")).unwrap();
    assert!(toml.contains("version = \"0.2.0\""), "{toml}");
}

#[test]
fn a_space_of_the_library_that_is_the_project_is_on_the_list_once() {
    let mut shop = shop();
    let own = shop.own();
    shop.setup.project = Some(own.clone());
    let here: Vec<_> = shop
        .list()
        .into_iter()
        .filter(|s| s.path == text(&own))
        .collect();
    assert_eq!(here.len(), 1);
    assert_eq!(here[0].kind, Kind::Project);
}

/// A space in a folder of its own, that is the project, ready to publish.
fn own_space(shop: &mut Shop, home: &Path) -> (String, String) {
    let (made, _) = shop.space(WorkOp::New {
        name: "Board".into(),
        template: "a2ui".into(),
        place: Place::Folder(text(home)),
    });
    shop.setup.project = Some(PathBuf::from(&made.path));
    shop.setup.worker = common::worker();
    (made.path, made.id)
}

fn publish(shop: &Shop, path: &str, version: &str) -> Result<workshop::Packed, String> {
    publish_as(shop, path, version, None)
}

fn publish_as(
    shop: &Shop,
    path: &str,
    version: &str,
    agreed: Option<&str>,
) -> Result<workshop::Packed, String> {
    let op = WorkOp::Publish {
        path: path.into(),
        version: version.into(),
        agreed: agreed.map(Into::into),
    };
    match shop.run(op)? {
        WorkReply::Packed(packed) => Ok(packed),
        other => panic!("{other:?}"),
    }
}

fn next(shop: &Shop, path: &str) -> String {
    asked(shop, path).0
}

fn asked(shop: &Shop, path: &str) -> (String, Option<Taken>) {
    match shop.run(WorkOp::Next { path: path.into() }).unwrap() {
        WorkReply::Next { version, taken } => (version, taken),
        other => panic!("{other:?}"),
    }
}

/// What the registry has on the disk, also what is hidden.
fn registry(shop: &Shop) -> Vec<String> {
    let files = std::fs::read_dir(shop.config.library.join("packages"));
    let mut names: Vec<String> = files
        .into_iter()
        .flatten()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The identity of a published space is the key and the id, so a shared id shares the data.
#[test]
fn two_spaces_with_one_name_have_two_ids() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut shop = shop();
    let (_, first) = own_space(&mut shop, a.path());
    let (_, second) = own_space(&mut shop, b.path());
    assert!(first.starts_with("local.board-") && second.starts_with("local.board-"));
    assert_ne!(first, second);
}

#[test]
fn a_package_of_an_agent_does_not_take_a_version_from_the_user() {
    let home = tempfile::tempdir().unwrap();
    let mut shop = shop();
    let (path, _) = own_space(&mut shop, home.path());
    let packed = shop.pack(&path);
    assert!(packed.signer.is_none());
    assert_eq!(next(&shop, &path), "0.1.0");
    let signed = publish(&shop, &path, "0.1.0").unwrap();
    assert_eq!(signed.path, packed.path);
    assert!(signed.signer.is_some());
    assert_eq!(registry(&shop).len(), 1);

    // Off the list it is still published.
    shop.run(WorkOp::Forget { path: signed.path }).unwrap();
    assert_eq!(next(&shop, &path), "0.1.1");
}

/// Rules that allow everything. A test asks for them when it starts, so this does its act then.
struct AtTest<F>(F);

impl<F: Fn() + Send + Sync> House for AtTest<F> {
    fn rules(&self, _: &str, _: Option<&str>) -> Effective {
        self.0();
        Effective::default()
    }
    fn folder(&self, _: &str) -> Option<PathBuf> {
        None
    }
}

fn at_test(shop: &mut Shop, act: impl Fn() + Send + Sync + 'static) {
    shop.setup.house = Some((Arc::new(AtTest(act)), None));
}

fn has_first_version(path: &str) -> bool {
    let toml = std::fs::read_to_string(Path::new(path).join("space.toml")).unwrap();
    toml.contains("version = \"0.1.0\"")
}

#[test]
fn a_publish_that_fails_at_the_end_leaves_the_version_free() {
    let home = tempfile::tempdir().unwrap();
    let mut shop = shop();
    let (path, _) = own_space(&mut shop, home.path());
    let list = shop.config.library.join("added.json");
    let held = std::fs::read(&list).unwrap();
    // A damaged list does not take the package, which is signed by then.
    at_test(&mut shop, {
        let list = list.clone();
        move || std::fs::write(&list, "broken").unwrap()
    });
    let why = publish(&shop, &path, "0.2.0").unwrap_err();
    assert!(why.contains("damaged"), "{why}");
    assert!(registry(&shop).is_empty(), "{:?}", registry(&shop));
    assert!(has_first_version(&path));

    shop.setup.house = None;
    std::fs::write(&list, held).unwrap();
    publish(&shop, &path, "0.2.0").unwrap();
}

#[test]
fn a_file_that_changes_during_the_tests_is_not_signed() {
    let home = tempfile::tempdir().unwrap();
    let mut shop = shop();
    let (path, _) = own_space(&mut shop, home.path());
    let root = PathBuf::from(&path);
    at_test(&mut shop, move || {
        write(&root, &[("src/late.ts", "export {};\n")])
    });
    let why = publish(&shop, &path, "0.2.0").unwrap_err();
    assert!(why.contains("changed while the tests ran"), "{why}");
    assert!(registry(&shop).is_empty(), "{:?}", registry(&shop));
    assert!(has_first_version(&path));
    // The file is there before the tests now.
    publish(&shop, &path, "0.2.0").unwrap();
}

#[test]
fn a_damaged_package_keeps_its_version() {
    let home = tempfile::tempdir().unwrap();
    let mut shop = shop();
    let (path, _) = own_space(&mut shop, home.path());
    let first = publish(&shop, &path, "1.0.0").unwrap();
    std::fs::write(&first.path, "broken").unwrap();
    assert_eq!(next(&shop, &path), "1.0.1");
    let why = publish(&shop, &path, "1.0.0").unwrap_err();
    assert!(why.contains("does not open"), "{why}");
    let pack = WorkOp::Pack { path: path.clone() };
    assert!(shop.run(pack).unwrap_err().contains("does not open"));
    assert_eq!(std::fs::read(&first.path).unwrap(), b"broken");
    publish(&shop, &path, "1.0.1").unwrap();
}

/// An agent can write the id of another space into a manifest, and the id opens its data.
#[test]
fn the_id_of_another_folder_is_published_only_when_the_user_agrees() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut shop = shop();
    let (mail, id) = own_space(&mut shop, a.path());
    publish(&shop, &mail, "1.0.0").unwrap();
    assert_eq!(asked(&shop, &mail).1, None);

    let (other, own) = own_space(&mut shop, b.path());
    assert_eq!(asked(&shop, &other).1, None);
    let file = Path::new(&other).join("space.toml");
    let toml = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, toml.replace(&own, &id)).unwrap();
    let taken = |folder: Option<&str>| {
        Some(Taken {
            id: id.clone(),
            folder: folder.map(Into::into),
        })
    };
    assert_eq!(asked(&shop, &other).1, taken(Some(&mail)));
    // The user agreed to nothing, or to another id than the one that is there now.
    for agreed in [None, Some(own.as_str())] {
        let why = publish_as(&shop, &other, "1.0.1", agreed).unwrap_err();
        assert!(why.contains("Another folder published"), "{why}");
    }
    assert_eq!(registry(&shop).len(), 1);
    publish_as(&shop, &other, "1.0.1", Some(&id)).unwrap();
    assert_eq!(asked(&shop, &other).1, None);

    // With no note of the folder, the packages still say that somebody published the id.
    std::fs::remove_file(shop.config.library.join("publishers.json")).unwrap();
    assert_eq!(asked(&shop, &other).1, taken(None));
}

#[test]
fn two_first_publishes_at_once_make_one_key() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut shop = shop();
    let (one, _) = own_space(&mut shop, a.path());
    let (two, _) = own_space(&mut shop, b.path());
    let barrier = std::sync::Barrier::new(2);
    let packed: Vec<_> = std::thread::scope(|s| {
        let run = |path: &str| {
            let path = path.to_string();
            let (config, setup, barrier) = (&shop.config, &shop.setup, &barrier);
            s.spawn(move || {
                barrier.wait();
                let op = WorkOp::Publish {
                    path,
                    version: "0.1.0".into(),
                    agreed: None,
                };
                workshop::run(config, setup, &[], op)
            })
        };
        let threads = [run(&one), run(&two)];
        threads.map(|t| t.join().unwrap()).into()
    });
    let signers: Vec<_> = packed
        .into_iter()
        .map(|reply| match reply.unwrap() {
            WorkReply::Packed(packed) => packed.signer.expect("a signature"),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(signers[0], signers[1]);
}

/// A host with the library of the shop, as a window has it.
fn engine(shop: &Shop) -> Client {
    let mut options = host::HostOptions::new(shop.config.library.join("data"));
    options.workshop = Some(shop.config.clone());
    options.worker = common::worker();
    host::spawn(options)
}

fn send_publish(client: &Client, ticket: u64, path: &str, version: &str) {
    let op = WorkOp::Publish {
        path: path.into(),
        version: version.into(),
        agreed: None,
    };
    let request = Request::Work {
        ticket,
        op,
        project: None,
    };
    client.tx.send(request).unwrap();
}

fn cancel(client: &Client, ticket: u64) {
    client.tx.send(Request::CancelWork { ticket }).unwrap();
}

/// The progress of a ticket up to its answer. Nothing of another ticket comes between.
fn until_answer(
    client: &Client,
    ticket: u64,
    mut on: impl FnMut(&Progress),
) -> (Vec<Progress>, Result<WorkReply, String>) {
    let mut seen = Vec::new();
    loop {
        match client.rx.recv_timeout(common::WAIT).unwrap() {
            Event::WorkProgress {
                ticket: of,
                progress,
            } => {
                assert_eq!(of, ticket);
                on(&progress);
                seen.push(progress);
            }
            Event::Work { ticket: of, result } => {
                assert_eq!(of, ticket);
                return (seen, result);
            }
            _ => {}
        }
    }
}

#[test]
fn a_publish_says_how_far_it_is_and_a_cancel_after_the_end_does_nothing() {
    let home = tempfile::tempdir().unwrap();
    let mut shop = shop();
    let (path, _) = own_space(&mut shop, home.path());
    write(
        Path::new(&path),
        &[("tests/z_more.json", r#"{"name": "More", "steps": []}"#)],
    );
    let client = engine(&shop);
    send_publish(&client, 1, &path, "0.1.0");
    let (seen, result) = until_answer(&client, 1, |_| {});
    assert!(matches!(result, Ok(WorkReply::Packed(_))), "{result:?}");

    let total = seen[0].total;
    let tests = total - 3;
    assert!(tests >= 2, "{seen:?}");
    assert!(seen.iter().all(|p| p.total == total), "{seen:?}");
    let parts: Vec<_> = seen.iter().map(|p| (p.step, p.done)).collect();
    let mut want = vec![(Step::Check, 0)];
    want.extend((0..tests).map(|i| (Step::Test, 1 + i)));
    want.extend([
        (Step::Pack, total - 2),
        (Step::Sign, total - 1),
        (Step::Sign, total),
    ]);
    assert_eq!(parts, want);

    cancel(&client, 1);
    cancel(&client, 7);
    send_publish(&client, 2, &path, "0.2.0");
    let (_, result) = until_answer(&client, 2, |_| {});
    assert!(matches!(result, Ok(WorkReply::Packed(_))), "{result:?}");
    assert_eq!(registry(&shop).len(), 2);
}

#[test]
fn a_cancelled_publish_leaves_the_registry_and_the_manifest() {
    let home = tempfile::tempdir().unwrap();
    let mut shop = shop();
    let (path, _) = own_space(&mut shop, home.path());
    // It waits far longer than the answer may take, so the cancel has to end it.
    let slow = r#"{"name": "Slow", "steps": [{"wait": 50000}]}"#;
    write(Path::new(&path), &[("tests/a_slow.json", slow)]);
    let client = engine(&shop);

    // Right after the request, and then while the first test runs.
    send_publish(&client, 1, &path, "0.2.0");
    cancel(&client, 1);
    let (_, result) = until_answer(&client, 1, |_| {});
    assert_eq!(result, Ok(WorkReply::Cancelled));
    send_publish(&client, 2, &path, "0.2.0");
    let (seen, result) = until_answer(&client, 2, |p| {
        if p.step == Step::Test {
            cancel(&client, 2);
        }
    });
    assert_eq!(result, Ok(WorkReply::Cancelled));
    assert_eq!(seen.last().map(|p| (p.step, p.done)), Some((Step::Test, 1)));
    assert!(registry(&shop).is_empty(), "{:?}", registry(&shop));
    assert!(has_first_version(&path));

    // The next answer is the one of the next publish, so each had one only.
    std::fs::remove_file(Path::new(&path).join("tests/a_slow.json")).unwrap();
    send_publish(&client, 3, &path, "0.2.0");
    let (_, result) = until_answer(&client, 3, |_| {});
    assert!(matches!(result, Ok(WorkReply::Packed(_))), "{result:?}");
    assert_eq!(registry(&shop).len(), 1);
}
