//! What the interface asks about the files of spaces, and the answers. `workshop` does the work.

use serde::{Deserialize, Serialize};

use crate::manifest::Manifest;
use crate::permissions::PermissionRow;
use crate::scopes::SpaceScope;

/// How the refusal of a write starts, when the file is not the one that was read.
pub(crate) const CONFLICT: &str = "The file changed on disk";

/// Is this error a write that would lose what somebody else wrote?
pub fn is_conflict(error: &str) -> bool {
    error.starts_with(CONFLICT)
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum WorkOp {
    /// Every space that can be opened.
    List,
    /// Put a folder or a package of this machine on the list. It stays where it is.
    Add {
        path: String,
    },
    /// Take an added path off the list. No file is deleted.
    Forget {
        path: String,
    },
    /// Copy a folder or a package to a new folder, with an id of its own.
    Clone {
        path: String,
        name: String,
        #[serde(default)]
        place: Place,
    },
    /// A new space, from a template of `spaces-cli new`.
    New {
        name: String,
        template: String,
        #[serde(default)]
        place: Place,
    },
    /// The files of a space.
    Files {
        path: String,
    },
    Read {
        path: String,
        file: String,
    },
    /// Write a whole file. `hash` is the one of the text that was read. `None` makes a new file,
    /// and never replaces one.
    Write {
        path: String,
        file: String,
        text: String,
        hash: Option<String>,
    },
    /// Give a file another path. It never replaces a file.
    Rename {
        path: String,
        file: String,
        to: String,
    },
    /// Delete one file. The manifest stays.
    Delete {
        path: String,
        file: String,
    },
    /// Write the hash of each `[libs]` entry into the manifest.
    PinLibs {
        path: String,
    },
    /// Run the tests of the space, or the one in `file`. It takes no turn of the other operations.
    Test {
        path: String,
        #[serde(default)]
        file: Option<String>,
    },
    /// What `spaces-cli check` finds, with places.
    Check {
        path: String,
    },
    /// The same for one file, as if it had this text. `file` is there or not, and nothing is written.
    CheckText {
        path: String,
        file: String,
        text: String,
    },
    /// Write the package of a folder into the registry with no signature, and put it on the list.
    Pack {
        path: String,
    },
    /// The version to publish next, from what the registry has.
    Next {
        path: String,
    },
    /// Check and test a folder, give it this version, and write its package into the registry,
    /// signed with the key of the user. Only the user asks for this. A published version never
    /// changes. It takes no turn of the other operations. `Event::WorkProgress` says how far it is,
    /// and `Request::CancelWork` stops it.
    Publish {
        path: String,
        version: String,
        /// The id of the [`Taken`] that the user saw and agreed to.
        #[serde(default)]
        agreed: Option<String>,
    },
}

/// Where a project keeps its spaces, in its folder.
pub const IN_PROJECT: &str = "spaces";

/// Is the folder at this path in a project a space of the project: the project itself, or a folder
/// in its `spaces/`? Only there do the tools of an agent accept a space.
pub fn of_project(rel: &str) -> bool {
    let inside = rel
        .strip_prefix(IN_PROJECT)
        .and_then(|r| r.strip_prefix('/'));
    rel.is_empty() || inside.is_some_and(|name| !name.is_empty() && !name.contains('/'))
}

/// An id that another folder published. Its data and its permissions go by the id, so whatever is
/// published under it gets them.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Taken {
    pub id: String,
    /// The folder that published it last. `None` when nothing says which one.
    pub folder: Option<String>,
}

/// Where a new space goes.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Place {
    /// The library of the user. The interface makes no space there, because an agent of a project
    /// cannot write into it.
    #[default]
    Library,
    /// A new folder in this folder of the machine. It is a project of its own.
    Folder(String),
    /// `spaces/` in the folder of the project, so that it is in version control with the project.
    Project,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "r", rename_all = "camelCase")]
pub enum WorkReply {
    List {
        spaces: Vec<Listed>,
    },
    /// The space that was added, copied or made. `left_out` names what a copy does not have.
    Space {
        space: Listed,
        left_out: Vec<String>,
    },
    Forgotten,
    /// A version that nobody has.
    Next {
        version: String,
        /// Another folder published the id of this space.
        #[serde(default)]
        taken: Option<Taken>,
    },
    Files(Files),
    Text(Text),
    Written {
        hash: String,
    },
    /// The file was renamed or deleted.
    Done,
    Tested(TestReport),
    Checked(Report),
    Packed(Packed),
    /// The publish was cancelled. The registry has nothing new.
    Cancelled,
}

/// How far a publish is. `done` of `total` parts of the whole publish are done, and `step` is the
/// one that runs now.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub step: Step,
    pub done: u32,
    pub total: u32,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Step {
    Check,
    /// One test. The message comes again for each one.
    Test,
    Pack,
    /// Also the end: the last message has `done` equal to `total`.
    Sign,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// An example of this build. Its folder goes with the build, so nothing writes into one.
    Example,
    /// A folder of the library.
    Mine,
    /// A folder of the project: its own folder, or one in its `spaces/`.
    Project,
    /// A folder that the user added from elsewhere.
    Added,
    /// A package, wherever it is. Nothing writes into one.
    Package,
}

impl Kind {
    pub fn editable(self) -> bool {
        !matches!(self, Kind::Example | Kind::Package)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub path: String,
    /// `space.id`. Empty when the manifest does not read. The rules of the settings go by it.
    pub id: String,
    pub name: String,
    pub description: String,
    pub icon: Option<String>,
    pub version: String,
    /// The whole manifest, for a person who looks at it before the space runs.
    pub manifest: Option<Box<Manifest>>,
    /// What its consent card asks, and the scopes behind that.
    pub asks: Vec<PermissionRow>,
    pub scopes: Vec<SpaceScope>,
    /// The fingerprint of the key that signed the package.
    pub signer: Option<String>,
    /// Why its manifest does not read, or why the package does not verify.
    pub error: Option<String>,
    pub kind: Kind,
    pub editable: bool,
    /// It is on the list because the user or `Pack` put it there, so `Forget` works on it.
    pub forgettable: bool,
}

impl Listed {
    /// Is it a space of the application, and so of no project?
    pub fn is_app(&self) -> bool {
        let manifest = self.manifest.as_ref();
        manifest.is_some_and(|m| m.space.scope.is_app())
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Files {
    pub kind: Kind,
    pub editable: bool,
    /// The entry of the manifest, when the manifest reads.
    pub entry: Option<String>,
    /// Each folder before what is in it, folders first.
    pub files: Vec<FileInfo>,
    /// There are more than the list holds.
    pub more: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FileInfo {
    pub path: String,
    pub dir: bool,
    pub size: u64,
    /// The editor can open it.
    pub text: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Text {
    pub text: String,
    /// The sha256 of the bytes, for the next `Write`.
    pub hash: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    /// The space does not load.
    Error,
    Warning,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    pub level: Severity,
    pub file: String,
    /// From 1. 0 when no line is to blame.
    pub line: u32,
    pub col: u32,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Report {
    pub problems: Vec<Problem>,
    /// The version of the API that the space runs on.
    pub api: Option<String>,
    pub modules: usize,
    /// What the consent card asks, one line each.
    pub permissions: Vec<String>,
}

impl Report {
    pub fn errors(&self) -> usize {
        let errors = self.problems.iter();
        errors.filter(|p| p.level == Severity::Error).count()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Packed {
    pub path: String,
    pub name: String,
    /// The size of the package.
    pub bytes: u64,
    pub files: usize,
    pub sha256: String,
    pub version: String,
    /// The fingerprint of the key that signed it.
    pub signer: Option<String>,
}

/// What the tests of a space said.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct TestReport {
    pub cases: Vec<TestCase>,
}

impl TestReport {
    pub fn failed(&self) -> usize {
        self.cases.iter().filter(|c| !c.passed).count()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct TestCase {
    pub name: String,
    /// `tests/count.json`. Empty for the start of a space that has no tests.
    pub file: String,
    pub passed: bool,
    pub ms: u64,
    pub failures: Vec<String>,
    /// The console of the run.
    pub console: Vec<String>,
    /// The step that failed, from 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<usize>,
    /// The error lines of the console, with their places.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
    /// The first texts that the surfaces had when the step failed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shown: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_space_of_a_project_is_the_project_or_a_folder_in_spaces() {
        for rel in ["", "spaces/board"] {
            assert!(of_project(rel), "{rel}");
        }
        for rel in [
            "board",
            "spaces",
            "spaces/",
            "spaces/a/b",
            "spacesx/a",
            "a/spaces/b",
        ] {
            assert!(!of_project(rel), "{rel}");
        }
    }
}
