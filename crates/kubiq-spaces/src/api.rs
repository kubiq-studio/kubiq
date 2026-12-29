//! The versions of the space API, and which one a space gets. See `docs/api-versioning.md`.
//!
//! A **line** is a set of versions that are compatible. Each one is a folder `sdk/v<major>/` with all
//! of its API: the script modules, the files of a page and the declarations. The host holds a table
//! of them, and a space loads one, its pages included.

use std::collections::BTreeMap;
#[cfg(feature = "engine")]
use std::collections::HashMap;
use std::fmt;
use std::sync::OnceLock;

#[cfg(feature = "engine")]
use crate::runtime::loader::{self, Compiled};

/// A file by its name.
pub type File = (&'static str, &'static str);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// One number of a version: digits, with no sign and no leading zero.
fn number(text: &str) -> Option<u32> {
    let plain = text.bytes().all(|b| b.is_ascii_digit()) && (text == "0" || !text.starts_with('0'));
    plain.then(|| text.parse().ok()).flatten()
}

/// `space.api`: `MAJOR.MINOR` and nothing else. No range, no `*`, no patch number.
pub fn wanted(text: &str) -> Option<(u32, u32)> {
    let (major, minor) = text.split_once('.')?;
    Some((number(major)?, number(minor)?))
}

/// The exported values of one module, each with the text after its `@deprecated`. Types are not
/// here, because an import of a type does not run.
pub type Exports = BTreeMap<String, Option<String>>;

pub struct Line {
    pub version: Version,
    pub scripts: Vec<File>,
    /// What a space may import, and the script that answers.
    pub modules: Vec<File>,
    pub page_js: &'static str,
    pub page_css: &'static str,
    /// The contract: `kubiq.d.ts`, `a2ui.d.ts`, `page.d.ts` and `view.d.ts`.
    pub types: Vec<File>,
    #[cfg(feature = "engine")]
    compiled: OnceLock<HashMap<&'static str, Compiled>>,
    exports: OnceLock<BTreeMap<String, Exports>>,
}

impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Line({})", self.version)
    }
}

impl Line {
    /// `api_json` is the text of the line's `api.json`. Panics when it holds no version, because the
    /// files of a line are part of the program.
    pub fn new(
        api_json: &str,
        scripts: Vec<File>,
        modules: Vec<File>,
        page: (&'static str, &'static str),
        types: Vec<File>,
    ) -> Line {
        let json: serde_json::Value = serde_json::from_str(api_json).expect("api.json is JSON");
        let text = json["version"].as_str().unwrap_or_default();
        let mut parts = text.split('.').map(number);
        let (Some(Some(major)), Some(Some(minor)), Some(Some(patch)), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            panic!("api.json: `{text}` is not MAJOR.MINOR.PATCH");
        };
        Line {
            version: Version {
                major,
                minor,
                patch,
            },
            scripts,
            modules,
            page_js: page.0,
            page_css: page.1,
            types,
            #[cfg(feature = "engine")]
            compiled: OnceLock::new(),
            exports: OnceLock::new(),
        }
    }

    /// `MAJOR.MINOR`, the form of `space.api`.
    pub fn short(&self) -> String {
        format!("{}.{}", self.version.major, self.version.minor)
    }

    /// Does this line keep the promise of `wanted`? It has the meaning of `^` in npm and Cargo.
    fn serves(&self, (major, minor): (u32, u32)) -> bool {
        let v = self.version;
        v.major == major
            && if major == 0 {
                v.minor == minor
            } else {
                v.minor >= minor
            }
    }

    /// The script modules, compiled once for the process.
    #[cfg(feature = "engine")]
    pub(crate) fn compiled(&self) -> &HashMap<&'static str, Compiled> {
        self.compiled.get_or_init(|| loader::compile(&self.scripts))
    }

    /// The exported values of each module, read from the declarations.
    pub fn exports(&self) -> &BTreeMap<String, Exports> {
        self.exports.get_or_init(|| {
            let item = regex::Regex::new(concat!(
                r#"(?m)^declare module "([^"]+)""#,
                r"|^\s*(?:/\*\*((?:[^*]|\*[^/])*)\*/\s*)?export (?:const|function|class|namespace) (\w+)",
            ))
            .unwrap();
            let mut out: BTreeMap<String, Exports> = BTreeMap::new();
            // `kubiq/nsh` is a module of a view, and a program cannot import it.
            for (_, text) in self.types.iter().filter(|(n, _)| *n != "view.d.ts") {
                let mut module = String::new();
                for m in item.captures_iter(text) {
                    if let Some(name) = m.get(1) {
                        module = name.as_str().into();
                        continue;
                    }
                    // Two versions of 0.x can have one file. A later name is not in the older one.
                    let since = m.get(2).and_then(|doc| {
                        let (_, since) = doc.as_str().split_once("@since ")?;
                        wanted(since.split_whitespace().next()?)
                    });
                    if since.is_some_and(|s| s > (self.version.major, self.version.minor)) {
                        continue;
                    }
                    let deprecated = m.get(2).and_then(|doc| {
                        let (_, why) = doc.as_str().split_once("@deprecated")?;
                        Some(why.lines().next().unwrap_or_default().trim().to_string())
                    });
                    out.entry(module.clone())
                        .or_default()
                        .insert(m[3].into(), deprecated);
                }
            }
            out
        })
    }
}

/// A file of a line, from the folder of its major version.
macro_rules! file {
    ($line:literal, $name:literal) => {
        ($name, include_str!(concat!("../sdk/", $line, "/", $name)))
    };
}

/// The lines of this build. A new one is one more entry here.
pub fn lines() -> &'static [Line] {
    static LINES: OnceLock<Vec<Line>> = OnceLock::new();
    LINES.get_or_init(|| {
        vec![
            // Each later 0.x only added names, so an older one is the same code without them.
            v0("{\"version\":\"0.1.0\"}", ["index.ts", "a2ui.ts"], &[]),
            v0(
                "{\"version\":\"0.2.0\"}",
                ["kubiq.ts", "a2ui.ts"],
                &[file!("v0", "work.ts"), file!("v0", "kubiq.ts")],
            ),
            v0(
                "{\"version\":\"0.3.0\"}",
                ["kubiq.ts", "kit.ts"],
                &[
                    file!("v0", "work.ts"),
                    file!("v0", "kubiq.ts"),
                    file!("v0", "kit.ts"),
                ],
            ),
            v0(
                "{\"version\":\"0.4.0\"}",
                ["main.ts", "kit.ts"],
                &[
                    file!("v0", "work.ts"),
                    file!("v0", "kubiq.ts"),
                    file!("v0", "kit.ts"),
                    file!("v0", "scopes.ts"),
                    file!("v0", "main.ts"),
                ],
            ),
            v0(
                "{\"version\":\"0.5.0\"}",
                ["all.ts", "kit.ts"],
                &[
                    file!("v0", "work.ts"),
                    file!("v0", "kubiq.ts"),
                    file!("v0", "kit.ts"),
                    file!("v0", "scopes.ts"),
                    file!("v0", "main.ts"),
                    file!("v0", "files.ts"),
                    file!("v0", "projects.ts"),
                    file!("v0", "runs.ts"),
                    file!("v0", "connections.ts"),
                    file!("v0", "secrets.ts"),
                    file!("v0", "shell.ts"),
                    file!("v0", "tools.ts"),
                    file!("v0", "all.ts"),
                ],
            ),
            v0(
                "{\"version\":\"0.6.0\"}",
                ["space.ts", "kit.ts"],
                &[
                    file!("v0", "work.ts"),
                    file!("v0", "kubiq.ts"),
                    file!("v0", "kit.ts"),
                    file!("v0", "scopes.ts"),
                    file!("v0", "main.ts"),
                    file!("v0", "files.ts"),
                    file!("v0", "projects.ts"),
                    file!("v0", "runs.ts"),
                    file!("v0", "connections.ts"),
                    file!("v0", "secrets.ts"),
                    file!("v0", "shell.ts"),
                    file!("v0", "tools.ts"),
                    file!("v0", "all.ts"),
                    file!("v0", "oidc.ts"),
                    file!("v0", "editor.ts"),
                    file!("v0", "channel.ts"),
                    file!("v0", "space.ts"),
                ],
            ),
            v0(
                "{\"version\":\"0.7.0\"}",
                ["space.ts", "kit.ts"],
                &[
                    file!("v0", "work.ts"),
                    file!("v0", "kubiq.ts"),
                    file!("v0", "kit.ts"),
                    file!("v0", "scopes.ts"),
                    file!("v0", "main.ts"),
                    file!("v0", "files.ts"),
                    file!("v0", "projects.ts"),
                    file!("v0", "runs.ts"),
                    file!("v0", "connections.ts"),
                    file!("v0", "secrets.ts"),
                    file!("v0", "shell.ts"),
                    file!("v0", "tools.ts"),
                    file!("v0", "all.ts"),
                    file!("v0", "oidc.ts"),
                    file!("v0", "editor.ts"),
                    file!("v0", "channel.ts"),
                    file!("v0", "space.ts"),
                ],
            ),
            v0(
                "{\"version\":\"0.8.0\"}",
                ["space.ts", "kit.ts"],
                &[
                    file!("v0", "work.ts"),
                    file!("v0", "kubiq.ts"),
                    file!("v0", "kit.ts"),
                    file!("v0", "scopes.ts"),
                    file!("v0", "main.ts"),
                    file!("v0", "files.ts"),
                    file!("v0", "projects.ts"),
                    file!("v0", "runs.ts"),
                    file!("v0", "connections.ts"),
                    file!("v0", "secrets.ts"),
                    file!("v0", "shell.ts"),
                    file!("v0", "tools.ts"),
                    file!("v0", "all.ts"),
                    file!("v0", "oidc.ts"),
                    file!("v0", "editor.ts"),
                    file!("v0", "channel.ts"),
                    file!("v0", "space.ts"),
                ],
            ),
            v0(
                file!("v0", "api.json").1,
                ["latest.ts", "kit.ts"],
                &[
                    file!("v0", "work.ts"),
                    file!("v0", "kubiq.ts"),
                    file!("v0", "kit.ts"),
                    file!("v0", "scopes.ts"),
                    file!("v0", "main.ts"),
                    file!("v0", "files.ts"),
                    file!("v0", "projects.ts"),
                    file!("v0", "runs.ts"),
                    file!("v0", "connections.ts"),
                    file!("v0", "secrets.ts"),
                    file!("v0", "shell.ts"),
                    file!("v0", "tools.ts"),
                    file!("v0", "all.ts"),
                    file!("v0", "oidc.ts"),
                    file!("v0", "editor.ts"),
                    file!("v0", "channel.ts"),
                    file!("v0", "space.ts"),
                    file!("v0", "links.ts"),
                    file!("v0", "latest.ts"),
                ],
            ),
        ]
    })
}

/// A line out of `sdk/v0`, with the scripts that answer for `kubiq` and for `kubiq/a2ui`.
fn v0(api_json: &str, [main, a2ui]: [&'static str; 2], more: &[File]) -> Line {
    let mut scripts = vec![
        file!("v0", "host.ts"),
        file!("v0", "globals.ts"),
        file!("v0", "surface.ts"),
        file!("v0", "a2ui.ts"),
        file!("v0", "canvas.ts"),
        file!("v0", "jsx-runtime.ts"),
        file!("v0", "calls.ts"),
        file!("v0", "programs.ts"),
        file!("v0", "index.ts"),
    ];
    scripts.extend(more);
    Line::new(
        api_json,
        scripts,
        vec![
            ("kubiq", main),
            ("kubiq/a2ui", a2ui),
            ("kubiq/jsx-runtime", "jsx-runtime.ts"),
            ("kubiq/jsx-dev-runtime", "jsx-runtime.ts"),
        ],
        (file!("v0", "page.js").1, file!("v0", "page.css").1),
        vec![
            file!("v0", "kubiq.d.ts"),
            file!("v0", "a2ui.d.ts"),
            file!("v0", "page.d.ts"),
            file!("v0", "view.d.ts"),
        ],
    )
}

pub fn newest(lines: &'static [Line]) -> &'static Line {
    lines
        .iter()
        .max_by_key(|l| l.version)
        .expect("the host has a line")
}

/// The line for a space that asks for `api`, or the reason why it cannot run. Without the key the
/// answer is the newest line. The caller decides whether the key may be missing.
pub fn pick(lines: &'static [Line], api: Option<&str>) -> Result<&'static Line, String> {
    let newest = newest(lines);
    let Some(api) = api else { return Ok(newest) };
    let want = wanted(api).ok_or_else(|| malformed(api))?;
    let serving = lines.iter().filter(|l| l.serves(want));
    if let Some(line) = serving.max_by_key(|l| l.version) {
        return Ok(line);
    }
    let mut has: Vec<&Line> = lines.iter().collect();
    has.sort_by_key(|l| l.version);
    let has: Vec<String> = has.iter().map(|l| l.short()).collect();
    let todo = if want > (newest.version.major, newest.version.minor) {
        "Update Kubiq."
    } else {
        "Update the space."
    };
    Err(format!(
        "API {api} required. This Kubiq has {}. {todo}",
        has.join(" and ")
    ))
}

pub fn malformed(api: &str) -> String {
    format!(
        "space.api `{api}` must be MAJOR.MINOR, for example `{}`. A range, `*` and a patch number are refused.",
        newest(lines()).short()
    )
}

/// What to write in a manifest that has no `space.api`.
pub fn missing(line: &Line) -> String {
    format!(
        "space.toml has no `space.api`. Add `api = \"{}\"` under `[space]`.",
        line.short()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(versions: &[&str]) -> &'static [Line] {
        let lines: Vec<Line> = versions
            .iter()
            .map(|v| {
                let json = format!("{{\"version\":\"{v}\"}}");
                Line::new(&json, vec![], vec![], ("", ""), vec![])
            })
            .collect();
        Vec::leak(lines)
    }

    fn got(versions: &[&str], api: &str) -> String {
        match pick(table(versions), Some(api)) {
            Ok(line) => line.version.to_string(),
            Err(e) => e,
        }
    }

    #[test]
    fn the_host_picks_a_compatible_line() {
        assert_eq!(got(&["0.1.4"], "0.1"), "0.1.4");
        assert_eq!(got(&["1.5.0"], "1.2"), "1.5.0");
        assert_eq!(got(&["0.3.1", "1.5.0"], "0.3"), "0.3.1");
        assert_eq!(got(&["0.3.1", "1.5.0"], "1.0"), "1.5.0");
        assert_eq!(
            got(&["1.2.0"], "1.5"),
            "API 1.5 required. This Kubiq has 1.2. Update Kubiq."
        );
        assert_eq!(
            got(&["0.2.0"], "0.1"),
            "API 0.1 required. This Kubiq has 0.2. Update the space."
        );
        assert_eq!(
            got(&["1.2.0", "2.0.1"], "3.0"),
            "API 3.0 required. This Kubiq has 1.2 and 2.0. Update Kubiq."
        );
        assert!(got(&["2.0.0"], "1.9").ends_with("Update the space."));
        let newest = pick(table(&["1.10.0", "1.9.0"]), None).unwrap();
        assert_eq!(newest.version.to_string(), "1.10.0");
    }

    #[test]
    fn only_major_and_minor_are_a_version() {
        assert_eq!(wanted("0.1"), Some((0, 1)));
        assert_eq!(wanted("12.30"), Some((12, 30)));
        for no in [
            "",
            "1",
            "1.",
            ".1",
            "0.1.0",
            "^0.1",
            "*",
            "1.*",
            "1.x",
            ">=1.0",
            "+1.0",
            "01.2",
            "1.02",
            " 1.0",
            "1.0 ",
            "99999999999.0",
        ] {
            assert_eq!(wanted(no), None, "{no}");
        }
    }

    #[cfg(feature = "engine")]
    #[test]
    fn the_declarations_and_the_scripts_of_a_line_agree() {
        for line in lines() {
            for (module, names) in line.exports().iter().filter(|(m, _)| !m.is_empty()) {
                let (_, script) = line.modules.iter().find(|(m, _)| m == module).unwrap();
                let exports = |script: &str| {
                    let code = &line.compiled()[script].code;
                    crate::runtime::transpile::exports_of(script, code)
                };
                let mut real = exports(script);
                if line.compiled()[script]
                    .code
                    .contains("export * from \"./a2ui\"")
                {
                    real.extend(exports("a2ui.ts"));
                }
                for name in names.keys().filter(|n| *n != "JSX") {
                    assert!(real.contains(name), "{module} does not export {name}");
                }
            }
        }
    }

    #[test]
    fn a_deprecated_export_is_read_from_its_comment() {
        let types = "declare module \"kubiq\" {\n  /** Old. */\n  type T = 1;\n  /**\n   * Join.\n   * @deprecated since 1.3, use `join`\n   */\n  export function batch(): void;\n  /** New. */\n  export const join: 1;\n}\n";
        let line = Line::new(
            "{\"version\":\"1.3.0\"}",
            vec![],
            vec![],
            ("", ""),
            vec![("kubiq.d.ts", types)],
        );
        let names = &line.exports()["kubiq"];
        assert_eq!(names["batch"].as_deref(), Some("since 1.3, use `join`"));
        assert_eq!(names["join"], None);
    }
}
