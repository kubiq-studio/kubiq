//! An NSH surface (`ui.nsh`): a view in TSX that the interface draws with NSH, on GPUI Fast.
//!
//! The view has no power of its own. It speaks to the program of the space and to nothing else. The
//! process of the space compiles its files, and the interface runs the result and reads no file. A
//! build without the feature `nsh` has these types and no compiler. It does not load a space with
//! `[ui] nsh = true` (`Manifest::unmet`), and in a test of such a space `ui.nsh` throws [`NEEDS`].

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The module of a view that speaks to the program.
pub const BRIDGE: &str = "kubiq/nsh";
/// The JavaScript of [`BRIDGE`]. The interface gives it to NSH beside the modules of the view.
pub const BRIDGE_CODE: &str = include_str!("../sdk/v0/view.js");
/// The module with the controls of Kubiq, since API 0.8. [`build`] compiles it with a view that imports it.
pub const KIT: &str = "kubiq/nsh/kit";

/// Why a build without NSH draws no view.
pub const NEEDS: &str =
    "An NSH surface requires Kubiq on GPUI Fast. This build uses the stock GPUI.";

/// The modules of one view, and the bytes of their code after the compile.
pub const MODULES_CAP: usize = 256;
pub const CODE_CAP: usize = 4 << 20;

/// Whether the host may give these modules to the interface. They come from the process of the space.
#[cfg(feature = "engine")]
pub fn within(modules: &[Module]) -> bool {
    !modules.is_empty()
        && modules.len() <= MODULES_CAP
        && modules.iter().map(|m| m.code.len()).sum::<usize>() <= CODE_CAP
        && modules
            .iter()
            .all(|m| m.name.len() <= crate::runtime::EVENT_NAME_CAP)
}

/// The shape that the classes of a view have. The colours are the ones of the theme in both.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Look {
    /// Square corners, the type sizes and the mono font of Kubiq.
    #[default]
    Kubiq,
    /// The steps of Tailwind.
    Standard,
}

impl Look {
    pub fn parse(text: &str) -> Result<Look, String> {
        match text {
            "kubiq" => Ok(Look::Kubiq),
            "standard" => Ok(Look::Standard),
            _ => Err("The `look` of a view is `kubiq` or `standard`.".into()),
        }
    }
}

/// One compiled module of a view. Its imports name other modules by `name`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Module {
    /// The path in the space, for example `ui/App.tsx`.
    pub name: String,
    pub code: String,
}

/// From the view to the program.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Said {
    Emit {
        name: String,
        data: Value,
    },
    /// [`Told::Answer`] with the same number is the answer.
    Call {
        call: u64,
        name: String,
        args: Vec<Value>,
    },
}

/// From the program to the view.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Told {
    Emit { name: String, data: Value },
    Answer { call: u64, ok: bool, data: Value },
}

#[cfg(all(feature = "engine", not(feature = "nsh")))]
pub fn build(
    _: &str,
    _: impl Fn(&str, &str) -> Result<String, String>,
    _: impl Fn(&str) -> Result<String, String>,
) -> Result<Vec<Module>, String> {
    Err(NEEDS.into())
}

#[cfg(all(feature = "engine", feature = "nsh"))]
pub use compile::build;

#[cfg(all(feature = "engine", feature = "nsh"))]
mod compile {
    use std::collections::BTreeSet;
    use std::sync::OnceLock;

    use nsh_core::element::description::SetDescription;

    use super::{BRIDGE, CODE_CAP, KIT, MODULES_CAP, Module};
    use crate::runtime::{loader, transpile};

    const KIT_SOURCE: &str = include_str!("../sdk/v0/view-kit.tsx");

    /// The components of `nsh/base`, which the compiler checks the names against.
    fn sets() -> &'static [SetDescription] {
        static SETS: OnceLock<Vec<SetDescription>> = OnceLock::new();
        SETS.get_or_init(|| vec![nsh_base::registry().into()])
    }

    /// Where an import of a view leads. `None` is a module that NSH or the interface has.
    fn resolve(
        lead: &impl Fn(&str, &str) -> Result<String, String>,
        from: &str,
        spec: &str,
    ) -> Result<Option<String>, String> {
        if spec == BRIDGE || spec == "nsh" || spec.starts_with("nsh/") || spec.starts_with("nsh:") {
            return Ok(None);
        }
        // The host says whether the API of the space has the kit.
        if spec != KIT && (spec == "kubiq" || spec.starts_with("kubiq/")) {
            return Err(format!(
                "Cannot import `{spec}` in a view. A view speaks to the program of the space with `{BRIDGE}`, and `{KIT}` has the controls."
            ));
        }
        lead(from, spec).map(Some)
    }

    /// Compile the view at `file` and each file of the space that it imports. The first module is
    /// the view. `lead` says where an import leads from a file, and `read` gives a source: the host
    /// has the files. The compiler runs in the process of the space, because a source that nests
    /// deeply overflows its stack, and that ends a process.
    pub fn build(
        file: &str,
        lead: impl Fn(&str, &str) -> Result<String, String>,
        read: impl Fn(&str) -> Result<String, String>,
    ) -> Result<Vec<Module>, String> {
        let entry = lead("", file)?;
        let mut seen = BTreeSet::from([entry.clone()]);
        let mut todo = vec![entry];
        let (mut out, mut size) = (Vec::new(), 0);
        while let Some(name) = todo.pop() {
            let source = match name == KIT {
                true => KIT_SOURCE.to_string(),
                false => read(&name)?,
            };
            let code = match name.rsplit('.').next() {
                _ if name == KIT => nsh_bundler::compile_module("kit.tsx", &source, sets())
                    .map_err(|e| format!("{name}: {e}"))?,
                Some("tsx" | "jsx" | "ts") => nsh_bundler::compile_module(&name, &source, sets())
                    .map_err(|e| format!("{name}: {e}"))?,
                // A library as it is, and JSON as a module.
                _ => loader::build(&name, source)?.code,
            };
            let (code, imports) =
                transpile::relink(&name, &code, |spec| resolve(&lead, &name, spec))?;
            for import in imports {
                if seen.insert(import.clone()) {
                    todo.push(import);
                }
            }
            size += code.len();
            if size > CODE_CAP || seen.len() > MODULES_CAP {
                return Err(format!(
                    "The view `{file}` is too large. A view holds {MODULES_CAP} modules and {} MiB of code.",
                    CODE_CAP >> 20
                ));
            }
            out.push(Module { name, code });
        }
        Ok(out)
    }
}
