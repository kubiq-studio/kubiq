//! The Python environment resolver's rules: *which interpreter or kernel runs code for this file?*
//!
//! The order and the shapes live here, pure; every question about the machine goes through
//! [`Probe`], which the host answers with real I/O (`kubiq-host/src/env_resolver.rs`) and a test
//! answers from a table. Candidates come in the order the first match wins:
//!
//! 1. **Project environment** — walking up from the notebook's folder to the project root, a
//!    `.venv/` then a `venv/` (`bin/python`, or `Scripts\python.exe` on Windows); then, for a uv
//!    project (`pyproject.toml` + `uv.lock`), the interpreter `uv python find` names.
//!    With consent, the other kernelspecs those environments hold (`share/jupyter/kernels`).
//! 2. **Machine kernelspecs** — the standard Jupyter search path, listed and never written.
//!
//! A kernelspec is **synthesised** for an interpreter (`<python> -m ipykernel_launcher -f
//! {connection_file}`) rather than installed anywhere. Where the interpreter lacks `ipykernel`,
//! a uv project also gets the "run without installing" candidate: uv layers an ephemeral
//! `ipykernel` over the project's environment and nothing in the project changes.

use serde::{Deserialize, Serialize};

use crate::json::{self, Json};

/// How a kernel wants to be interrupted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InterruptMode {
    /// SIGINT to the process group (Unix); the `JPY_INTERRUPT_EVENT` handle on Windows.
    Signal,
    /// `interrupt_request` on the control channel.
    Message,
}

/// A kernelspec: how to launch one kernel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KernelSpec {
    pub display_name: String,
    pub language: String,
    /// With `{connection_file}` (and maybe `{resource_dir}`) still in it.
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    pub interrupt_mode: InterruptMode,
    /// The folder `kernel.json` is in; empty for a synthesised kernelspec.
    #[serde(default)]
    pub resource_dir: String,
}

/// Placeholder Jupyter substitutes with the connection file's path.
pub const CONNECTION_FILE: &str = "{connection_file}";
/// Placeholder Jupyter substitutes with the kernelspec's directory.
pub const RESOURCE_DIR: &str = "{resource_dir}";

impl KernelSpec {
    /// The argv with its placeholders filled.
    pub fn launch_argv(&self, connection_file: &str) -> Vec<String> {
        self.argv
            .iter()
            .map(|a| {
                a.replace(CONNECTION_FILE, connection_file)
                    .replace(RESOURCE_DIR, &self.resource_dir)
            })
            .collect()
    }

    /// Read the `kernel.json` of the folder `dir`.
    pub fn parse(text: &str, dir: &str) -> Option<KernelSpec> {
        let v = json::parse(text).ok()?;
        let argv: Vec<String> = v
            .get("argv")?
            .as_array()?
            .iter()
            .filter_map(|a| a.as_str().map(str::to_string))
            .collect();
        if argv.is_empty() {
            return None;
        }
        let env = match v.get("env") {
            Some(Json::Obj(pairs)) => pairs
                .iter()
                .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                .collect(),
            _ => Vec::new(),
        };
        Some(KernelSpec {
            display_name: v
                .get("display_name")
                .and_then(Json::as_str)
                .unwrap_or("kernel")
                .into(),
            language: v
                .get("language")
                .and_then(Json::as_str)
                .unwrap_or("")
                .into(),
            argv,
            env,
            interrupt_mode: match v.get("interrupt_mode").and_then(Json::as_str) {
                Some("message") => InterruptMode::Message,
                _ => InterruptMode::Signal,
            },
            resource_dir: dir.to_string(),
        })
    }

    /// An environment's own kernelspec says `python` and means that environment's: name it, as
    /// Jupyter does, so that the `python` of `PATH` does not run instead.
    fn run_in(&mut self, python: &str) {
        let bare = self.argv[0].strip_prefix("python");
        if bare.is_some_and(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.')) {
            self.argv[0] = python.to_string();
        }
    }
}

/// The in-memory kernelspec for an interpreter: nothing is installed anywhere.
pub fn synthesize(python: &str, label: &str) -> KernelSpec {
    KernelSpec {
        display_name: label.to_string(),
        language: "python".into(),
        argv: vec![
            python.to_string(),
            "-m".into(),
            "ipykernel_launcher".into(),
            "-f".into(),
            CONNECTION_FILE.into(),
        ],
        env: Vec::new(),
        interrupt_mode: InterruptMode::Signal,
        resource_dir: String::new(),
    }
}

/// "Run without installing": uv layers an ephemeral `ipykernel` over the project's environment.
pub fn uv_ephemeral(uv: &str, project: &str) -> KernelSpec {
    KernelSpec {
        display_name: "uv run --with ipykernel (nothing installed)".into(),
        language: "python".into(),
        argv: vec![
            uv.to_string(),
            "run".into(),
            "--project".into(),
            project.to_string(),
            "--no-sync".into(),
            "--with".into(),
            "ipykernel".into(),
            "python".into(),
            "-m".into(),
            "ipykernel_launcher".into(),
            "-f".into(),
            CONNECTION_FILE.into(),
        ],
        env: Vec::new(),
        interrupt_mode: InterruptMode::Signal,
        resource_dir: String::new(),
    }
}

/// Where a candidate came from — the picker's groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Group {
    /// The project's own environment (`.venv`, `venv`, uv).
    Environment,
    /// A kernelspec on the machine's Jupyter path.
    Machine,
    /// An interpreter the user picked by path.
    Manual,
}

/// One kernel the notebook could run on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    /// Stable for one resolve: what a start names.
    pub id: String,
    pub label: String,
    pub group: Group,
    /// The interpreter, when the candidate is one (a machine kernelspec may not be Python).
    pub python: Option<String>,
    /// Whether `python -c "import ipykernel"` succeeded; `None` when not asked (not Python).
    pub ipykernel: Option<bool>,
    pub spec: KernelSpec,
}

/// What the resolver asks of the machine.
pub trait Probe {
    fn is_file(&self, path: &str) -> bool;
    /// The entries of a directory, as full paths; empty when it is not one.
    fn list_dir(&self, path: &str) -> Vec<String>;
    fn read(&self, path: &str) -> Option<String>;
    /// `uv python find` run in `project`, bounded by a timeout; `None` without uv or an answer.
    fn uv_python(&self, project: &str) -> Option<String>;
    /// The `uv` executable, when there is one.
    fn uv(&self) -> Option<String>;
    /// Whether `python` imports `ipykernel`; cached by the implementation.
    fn has_ipykernel(&self, python: &str) -> bool;
}

/// The machine's facts the rules need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Platform {
    pub windows: bool,
    pub macos: bool,
    pub home: Option<String>,
    /// `JUPYTER_PATH`, split.
    pub jupyter_path: Vec<String>,
    /// The environments the host itself runs in: `VIRTUAL_ENV`, `CONDA_PREFIX`.
    pub env_prefixes: Vec<String>,
    /// `%APPDATA%` and `%PROGRAMDATA%` on Windows.
    pub appdata: Option<String>,
    pub programdata: Option<String>,
}

fn join(dir: &str, leaf: &str, windows: bool) -> String {
    let sep = if windows { '\\' } else { '/' };
    if dir.ends_with(sep) || dir.ends_with('/') {
        format!("{dir}{leaf}")
    } else {
        format!("{dir}{sep}{leaf}")
    }
}

/// A virtual environment's interpreter.
pub fn venv_python(venv: &str, windows: bool) -> String {
    if windows {
        join(&join(venv, "Scripts", true), "python.exe", true)
    } else {
        join(&join(venv, "bin", false), "python", false)
    }
}

/// The folders from `start` up to and including `root`; just `root` when `start` is not inside it.
pub fn walk_up(start: &str, root: &str) -> Vec<String> {
    let norm = |s: &str| s.trim_end_matches(['/', '\\']).to_string();
    let (start, root) = (norm(start), norm(root));
    if !start.starts_with(&root) {
        return vec![root];
    }
    let mut out = Vec::new();
    let mut at = start;
    loop {
        out.push(at.clone());
        if at.len() <= root.len() {
            break;
        }
        match at.rfind(['/', '\\']) {
            Some(cut) if cut >= root.len() => at.truncate(cut),
            _ => {
                if out.last() != Some(&root) {
                    out.push(root.clone());
                }
                break;
            }
        }
    }
    out
}

/// The `kernels/` folder of an environment (a venv, a conda prefix).
fn env_kernels(prefix: &str, windows: bool) -> String {
    ["share", "jupyter", "kernels"]
        .iter()
        .fold(prefix.to_string(), |dir, leaf| join(&dir, leaf, windows))
}

/// The Jupyter data directories' `kernels/` folders, in Jupyter's order: `JUPYTER_PATH`, the
/// environment the process runs in (Jupyter's place for it inside a virtual environment), user,
/// system.
/// The second value is that environment.
pub fn kernel_dirs(p: &Platform) -> Vec<(String, Option<&str>)> {
    let w = p.windows;
    let mut dirs = Vec::new();
    for entry in &p.jupyter_path {
        dirs.push((join(entry, "kernels", w), None));
    }
    for prefix in &p.env_prefixes {
        dirs.push((env_kernels(prefix, w), Some(prefix.as_str())));
    }
    if w {
        if let Some(app) = &p.appdata {
            dirs.push((join(&join(app, "jupyter", w), "kernels", w), None));
        }
        if let Some(data) = &p.programdata {
            dirs.push((join(&join(data, "jupyter", w), "kernels", w), None));
        }
    } else {
        if let Some(home) = &p.home {
            let user = if p.macos {
                join(&join(&join(home, "Library", w), "Jupyter", w), "kernels", w)
            } else {
                join(&join(home, ".local/share/jupyter", w), "kernels", w)
            };
            dirs.push((user, None));
        }
        dirs.push(("/usr/local/share/jupyter/kernels".into(), None));
        dirs.push(("/usr/share/jupyter/kernels".into(), None));
    }
    dirs
}

fn leaf(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The interpreter of an environment: a venv's, or a conda prefix's, which on Windows is at the top.
fn prefix_python(probe: &dyn Probe, prefix: &str, windows: bool) -> String {
    let conda = join(prefix, "python.exe", windows);
    if windows && probe.is_file(&conda) {
        return conda;
    }
    venv_python(prefix, windows)
}

/// The kernelspecs in `dir`, by folder name.
fn specs(probe: &dyn Probe, dir: &str, windows: bool) -> Vec<(String, KernelSpec)> {
    let mut entries = probe.list_dir(dir);
    entries.sort();
    entries
        .into_iter()
        .filter_map(|entry| {
            let text = probe.read(&join(&entry, "kernel.json", windows))?;
            let spec = KernelSpec::parse(&text, &entry)?;
            Some((leaf(&entry).to_string(), spec))
        })
        .collect()
}

/// Every candidate for a notebook in `notebook_dir` of the project at `root`, the default first.
///
/// **Nothing inside the project runs without consent.** A project's `.venv` is the project's own
/// code: probing it for `ipykernel` executes it, and `uv python find` reads the project's own
/// settings. With `run_project` false those candidates are listed by path with `ipykernel: None`
/// (unknown), uv is not asked and the kernelspecs of the project's environments are not read; an
/// interpreter outside the project is probed either way.
pub fn resolve(
    probe: &dyn Probe,
    p: &Platform,
    notebook_dir: &str,
    root: &str,
    run_project: bool,
) -> Vec<Candidate> {
    let w = p.windows;
    let mut out: Vec<Candidate> = Vec::new();
    let inside = |path: &str| path.starts_with(root.trim_end_matches(['/', '\\']));
    let python_candidate = |python: String, id: String, label: String, group: Group| {
        let ipykernel = (run_project || !inside(&python)).then(|| probe.has_ipykernel(&python));
        Candidate {
            id,
            spec: synthesize(&python, &label),
            label,
            group,
            python: Some(python),
            ipykernel,
        }
    };
    for dir in walk_up(notebook_dir, root) {
        for name in [".venv", "venv"] {
            let python = venv_python(&join(&dir, name, w), w);
            if probe.is_file(&python) && !out.iter().any(|c| c.python.as_deref() == Some(&python)) {
                let rel = dir
                    .strip_prefix(root)
                    .unwrap_or("")
                    .trim_start_matches(['/', '\\']);
                let at = if rel.is_empty() {
                    name.to_string()
                } else {
                    format!("{rel}/{name}")
                };
                out.push(python_candidate(
                    python,
                    format!("env:{at}"),
                    format!("{at} (project environment)"),
                    Group::Environment,
                ));
            }
        }
    }
    let uv_project =
        probe.is_file(&join(root, "pyproject.toml", w)) && probe.is_file(&join(root, "uv.lock", w));
    if uv_project {
        if run_project
            && let Some(python) = probe.uv_python(root)
            && !out.iter().any(|c| c.python.as_deref() == Some(&python))
        {
            out.push(python_candidate(
                python,
                "uv:python".into(),
                "uv project interpreter".into(),
                Group::Environment,
            ));
        }
        let lacks = out.iter().all(|c| c.ipykernel != Some(true));
        if lacks && let Some(uv) = probe.uv() {
            out.push(Candidate {
                id: "uv:ephemeral".into(),
                label: "uv run --with ipykernel (nothing installed)".into(),
                group: Group::Environment,
                python: None,
                ipykernel: Some(true),
                spec: uv_ephemeral(&uv, root),
            });
        }
    }
    if run_project {
        let environments: Vec<(String, String)> = out
            .iter()
            .filter_map(|c| Some((c.id.strip_prefix("env:")?.to_string(), c.python.clone()?)))
            .collect();
        for (at, python) in environments {
            let dir = env_kernels(&join(root, &at, w), w);
            for (name, mut spec) in specs(probe, &dir, w) {
                spec.run_in(&python);
                // `ipykernel` installs one for the interpreter itself, which is listed already.
                if spec.argv[0] == python && spec.argv.iter().any(|a| a == "ipykernel_launcher") {
                    continue;
                }
                out.push(Candidate {
                    id: format!("envspec:{at}/{name}"),
                    label: format!("{} ({at})", spec.display_name),
                    group: Group::Environment,
                    python: None,
                    ipykernel: None,
                    spec,
                });
            }
        }
    }
    for (dir, prefix) in kernel_dirs(p) {
        if prefix.is_some_and(|prefix| inside(prefix) && !run_project) {
            continue;
        }
        for (name, mut spec) in specs(probe, &dir, w) {
            if let Some(prefix) = prefix {
                spec.run_in(&prefix_python(probe, prefix, w));
            }
            let id = format!("spec:{name}");
            if out.iter().any(|c| c.id == id) {
                continue; // an earlier folder shadows a later one, as in Jupyter
            }
            out.push(Candidate {
                id,
                label: format!("{} (Jupyter kernel)", spec.display_name),
                group: Group::Machine,
                python: None,
                ipykernel: None,
                spec,
            });
        }
    }
    out
}

/// A manually picked interpreter, as a candidate.
pub fn manual(probe: &dyn Probe, python: &str) -> Candidate {
    Candidate {
        id: format!("manual:{python}"),
        label: format!("{python} (picked)"),
        group: Group::Manual,
        python: Some(python.to_string()),
        ipykernel: Some(probe.has_ipykernel(python)),
        spec: synthesize(python, python),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[derive(Default)]
    struct Fake {
        files: HashSet<String>,
        dirs: HashMap<String, Vec<String>>,
        texts: HashMap<String, String>,
        uv: Option<String>,
        uv_python: Option<String>,
        with_ipykernel: HashSet<String>,
    }

    impl Probe for Fake {
        fn is_file(&self, path: &str) -> bool {
            self.files.contains(path)
        }
        fn list_dir(&self, path: &str) -> Vec<String> {
            self.dirs.get(path).cloned().unwrap_or_default()
        }
        fn read(&self, path: &str) -> Option<String> {
            self.texts.get(path).cloned()
        }
        fn uv_python(&self, _: &str) -> Option<String> {
            self.uv_python.clone()
        }
        fn uv(&self) -> Option<String> {
            self.uv.clone()
        }
        fn has_ipykernel(&self, python: &str) -> bool {
            self.with_ipykernel.contains(python)
        }
    }

    fn linux() -> Platform {
        Platform {
            windows: false,
            macos: false,
            home: Some("/home/u".into()),
            jupyter_path: vec![],
            env_prefixes: vec![],
            appdata: None,
            programdata: None,
        }
    }

    #[test]
    fn a_project_interpreter_is_not_run_without_consent() {
        let mut f = Fake::default();
        f.files.insert("/p/.venv/bin/python".into());
        f.files.insert("/p/pyproject.toml".into());
        f.files.insert("/p/uv.lock".into());
        f.with_ipykernel.insert("/p/.venv/bin/python".into());
        f.uv_python = Some("/opt/py/bin/python3".into());
        let c = resolve(&f, &linux(), "/p", "/p", false);
        assert_eq!(c[0].id, "env:.venv");
        assert_eq!(c[0].ipykernel, None, "listed by path, not probed");
        assert!(c.iter().all(|c| c.id != "uv:python"), "uv is not asked");
        let c = resolve(&f, &linux(), "/p", "/p", true);
        assert_eq!(c[0].ipykernel, Some(true));
        assert!(c.iter().any(|c| c.id == "uv:python"));
    }

    #[test]
    fn walk_up_stops_at_the_root() {
        assert_eq!(walk_up("/p/a/b", "/p"), vec!["/p/a/b", "/p/a", "/p"]);
        assert_eq!(walk_up("/p", "/p/"), vec!["/p"]);
        assert_eq!(walk_up("/elsewhere", "/p"), vec!["/p"]);
    }

    #[test]
    fn nearest_venv_first_then_uv_then_machine() {
        let mut f = Fake::default();
        f.files.insert("/p/nb/.venv/bin/python".into());
        f.files.insert("/p/venv/bin/python".into());
        f.files.insert("/p/pyproject.toml".into());
        f.files.insert("/p/uv.lock".into());
        f.uv = Some("/usr/bin/uv".into());
        f.uv_python = Some("/p/nb/.venv/bin/python".into());
        f.dirs.insert(
            "/home/u/.local/share/jupyter/kernels".into(),
            vec!["/home/u/.local/share/jupyter/kernels/ir".into()],
        );
        f.texts.insert(
            "/home/u/.local/share/jupyter/kernels/ir/kernel.json".into(),
            r#"{"argv":["R","--slave","-f","{connection_file}"],"display_name":"R","language":"R","interrupt_mode":"message"}"#.into(),
        );
        let c = resolve(&f, &linux(), "/p/nb", "/p", true);
        let ids: Vec<&str> = c.iter().map(|c| c.id.as_str()).collect();
        // Neither has ipykernel, so the uv ephemeral candidate is offered.
        assert_eq!(
            ids,
            vec!["env:nb/.venv", "env:venv", "uv:ephemeral", "spec:ir"]
        );
        assert_eq!(c[0].ipykernel, Some(false));
        assert_eq!(c[3].spec.interrupt_mode, InterruptMode::Message);
        assert_eq!(
            c[0].spec.launch_argv("/r/k.json"),
            vec![
                "/p/nb/.venv/bin/python",
                "-m",
                "ipykernel_launcher",
                "-f",
                "/r/k.json"
            ]
        );
    }

    fn put_spec(f: &mut Fake, dir: &str, name: &str, argv: &str) {
        let entry = format!("{dir}/{name}");
        f.texts.insert(
            format!("{entry}/kernel.json"),
            format!(r#"{{"argv":[{argv}],"display_name":"{dir}","language":"x"}}"#),
        );
        f.dirs.entry(dir.into()).or_default().push(entry);
    }

    #[test]
    fn jupyter_path_comes_first_and_the_resource_folder_is_filled() {
        let mut f = Fake::default();
        let user = "/home/u/.local/share/jupyter/kernels";
        put_spec(&mut f, user, "k", r#""user""#);
        put_spec(
            &mut f,
            "/j/kernels",
            "k",
            r#""{resource_dir}/run","{connection_file}""#,
        );
        put_spec(
            &mut f,
            "/venv/share/jupyter/kernels",
            "e",
            r#""python3.12","-m","k""#,
        );
        put_spec(&mut f, user, "e", r#""user""#);
        let p = Platform {
            jupyter_path: vec!["/j".into()],
            env_prefixes: vec!["/venv".into()],
            ..linux()
        };
        let c = resolve(&f, &p, "/p", "/p", false);
        let argv = |id: &str| {
            let found: Vec<_> = c.iter().filter(|c| c.id == id).collect();
            assert_eq!(found.len(), 1);
            found[0].spec.launch_argv("/c.json")
        };
        assert_eq!(argv("spec:k"), ["/j/kernels/k/run", "/c.json"]);
        assert_eq!(argv("spec:e"), ["/venv/bin/python", "-m", "k"]);
    }

    #[test]
    fn the_kernelspecs_of_a_project_environment_need_consent() {
        let mut f = Fake::default();
        f.files.insert("/p/.venv/bin/python".into());
        let dir = "/p/.venv/share/jupyter/kernels";
        put_spec(&mut f, dir, "bash", r#""python","-m","bash_kernel""#);
        put_spec(
            &mut f,
            dir,
            "python3",
            r#""python","-m","ipykernel_launcher""#,
        );
        let p = Platform {
            env_prefixes: vec!["/p/.venv".into()],
            ..linux()
        };
        let c = resolve(&f, &p, "/p", "/p", false);
        assert_eq!(c.len(), 1, "only the interpreter, by path: {c:?}");
        let c = resolve(&f, &p, "/p", "/p", true);
        let bash = c.iter().find(|c| c.id == "envspec:.venv/bash").unwrap();
        assert_eq!(bash.spec.argv[0], "/p/.venv/bin/python");
        assert!(c.iter().all(|c| c.id != "envspec:.venv/python3"));
    }

    #[test]
    fn windows_layout() {
        let mut f = Fake::default();
        f.files.insert(r"C:\p\.venv\Scripts\python.exe".into());
        f.with_ipykernel
            .insert(r"C:\p\.venv\Scripts\python.exe".into());
        let p = Platform {
            windows: true,
            ..linux()
        };
        let c = resolve(&f, &p, r"C:\p", r"C:\p", true);
        assert_eq!(
            c[0].python.as_deref(),
            Some(r"C:\p\.venv\Scripts\python.exe")
        );
        assert_eq!(c[0].ipykernel, Some(true));
    }
}
