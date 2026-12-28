//! An NSH surface (`ui.nsh`): a view in TSX that the interface draws with NSH, on GPUI Fast.
//!
//! The view has no power of its own. It speaks to the program of the space and to nothing else. The
//! host compiles its files, so the interface reads no file, and the interface runs the result. A
//! build without the feature `nsh` has these types and no compiler, and `ui.nsh` throws [`NEEDS`].

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The module of a view that speaks to the program.
pub const BRIDGE: &str = "kubiq/nsh";
/// The JavaScript of [`BRIDGE`]. The interface gives it to NSH beside the modules of the view.
pub const BRIDGE_CODE: &str = include_str!("../sdk/v0/view.js");

/// Why a build without NSH draws no view.
pub const NEEDS: &str =
    "An NSH surface requires Kubiq on GPUI Fast. This build uses the stock GPUI.";

/// The modules of one view, and the bytes of their code after the compile.
pub const MODULES_CAP: usize = 256;
pub const CODE_CAP: usize = 4 << 20;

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
    _: &crate::bundle::Bundle,
    _: &crate::manifest::Manifest,
    _: &crate::api::Line,
    _: &str,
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

    use super::{BRIDGE, CODE_CAP, MODULES_CAP, Module};
    use crate::api::Line;
    use crate::bundle::Bundle;
    use crate::manifest::Manifest;
    use crate::runtime::{loader, transpile};

    /// The components of `nsh/base`, which the compiler checks the names against.
    fn sets() -> &'static [SetDescription] {
        static SETS: OnceLock<Vec<SetDescription>> = OnceLock::new();
        SETS.get_or_init(|| vec![nsh_base::registry().into()])
    }

    /// Where an import of a view leads. `None` is a module that NSH or the interface has.
    fn resolve(
        bundle: &Bundle,
        manifest: &Manifest,
        line: &Line,
        from: &str,
        spec: &str,
    ) -> Result<Option<String>, String> {
        if spec == BRIDGE || spec == "nsh" || spec.starts_with("nsh/") || spec.starts_with("nsh:") {
            return Ok(None);
        }
        if spec == "kubiq" || spec.starts_with("kubiq/") {
            return Err(format!(
                "Cannot import `{spec}` in a view. A view speaks to the program of the space with `{BRIDGE}`."
            ));
        }
        loader::resolve(bundle, manifest, line, from, spec).map(Some)
    }

    /// Compile the view at `file` and each file of the space that it imports. The first module is
    /// the view.
    pub fn build(
        bundle: &Bundle,
        manifest: &Manifest,
        line: &Line,
        file: &str,
    ) -> Result<Vec<Module>, String> {
        let entry = loader::resolve(bundle, manifest, line, "", file)?;
        let mut seen = BTreeSet::from([entry.clone()]);
        let mut todo = vec![entry];
        let (mut out, mut size) = (Vec::new(), 0);
        while let Some(name) = todo.pop() {
            let source = loader::read(bundle, manifest, &name)?;
            let code = match name.rsplit('.').next() {
                Some("tsx" | "jsx" | "ts") => nsh_bundler::compile_module(&name, &source, sets())
                    .map_err(|e| format!("{name}: {e}"))?,
                // A library as it is, and JSON as a module.
                _ => loader::build(&name, source)?.code,
            };
            let (code, imports) = transpile::relink(&name, &code, |spec| {
                resolve(bundle, manifest, line, &name, spec)
            })?;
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
