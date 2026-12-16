//! What the test worker keeps on disk: the configuration (`tests.toml`, shared, trusted per
//! machine), the last run of each suite (`last-run.json`, this machine's) and the read-only probe
//! an adapter's detection reads the project through.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use kubiq_proto::ids::ProjectId;
use kubiq_proto::projects::TrustKind;
use kubiq_proto::tests::{RunInfo, TestConfig, TestResult};
use kubiq_test::ProjectProbe;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::atomic::write_atomic;
use crate::store::project_dir::ProjectData;

/// The largest file detection reads. A manifest is small; anything bigger is not one.
const READ_CAP: u64 = 1024 * 1024;

/// Where the configuration is: the project's data directory, `.kubiq/` for a project-managed
/// project (`D173`).
pub fn config_path(root: &Path, project: ProjectId) -> PathBuf {
    ProjectData::resolved(root, project).tests_config()
}

/// This machine's test data — report files and the last runs. Always under the config root,
/// never in the project's folder.
pub fn local_dir(root: &Path, project: ProjectId) -> PathBuf {
    ProjectData::under_config(root, project).tests()
}

/// The configuration on disk. `Ok(None)` when the project has none.
pub fn load(root: &Path, project: ProjectId) -> Result<Option<TestConfig>, String> {
    let path = config_path(root, project);
    match std::fs::read_to_string(&path) {
        Ok(text) => toml::from_str(&text)
            .map(Some)
            .map_err(|error| format!("{} does not parse: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{} could not be read: {error}", path.display())),
    }
}

/// The configuration's fingerprint: SHA-256 over the parsed record, serialized canonically
/// (struct fields in order, every map a `BTreeMap`).
pub fn fingerprint(config: &TestConfig) -> String {
    let mut hasher = Sha256::new();
    hasher.update(serde_json::to_vec(config).unwrap_or_default());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Write the configuration and trust it on this machine, in one operation (`D230`): the
/// fingerprint is of the record as written and read back, never of a later re-read.
pub fn save(root: &Path, project: ProjectId, config: &TestConfig) -> Result<(), String> {
    let text = toml::to_string(config).map_err(|error| error.to_string())?;
    let written: TestConfig = toml::from_str(&text).map_err(|error| error.to_string())?;
    let path = config_path(root, project);
    write_atomic(&path, text.as_bytes())
        .map_err(|error| format!("{} could not be written: {error}", path.display()))?;
    crate::trust::record(
        root,
        project,
        TrustKind::Tests,
        super::TRUST_ID,
        Some(fingerprint(&written)),
    );
    Ok(())
}

/// Whether this machine trusts `config` as it is.
pub fn trusted(root: &Path, project: ProjectId, config: &TestConfig) -> bool {
    crate::trust::Trusted::of(root, project)
        .reason(TrustKind::Tests, super::TRUST_ID, &fingerprint(config))
        .is_none()
}

/// One suite's last run, in full.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LastRun {
    pub info: RunInfo,
    pub results: Vec<TestResult>,
}

/// `last-run.json`: each suite's last run, by suite name.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LastRuns {
    #[serde(default)]
    pub suites: BTreeMap<String, LastRun>,
}

fn last_path(root: &Path, project: ProjectId) -> PathBuf {
    local_dir(root, project).join("last-run.json")
}

/// The last runs on disk. Absent or unreadable is none: they are derived by running again.
pub fn load_last(root: &Path, project: ProjectId) -> LastRuns {
    std::fs::read_to_string(last_path(root, project))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn store_last(root: &Path, project: ProjectId, last: &LastRuns) {
    let path = last_path(root, project);
    let written = serde_json::to_vec(last)
        .map_err(std::io::Error::other)
        .and_then(|bytes| write_atomic(&path, &bytes));
    if let Err(error) = written {
        tracing::warn!("tests: {} could not be written: {error}", path.display());
    }
}

/// The project's files, read-only, for an adapter's detection.
pub struct FsProbe {
    pub root: PathBuf,
}

impl FsProbe {
    /// `rel` under the root, or `None` when it would leave it.
    fn path(&self, rel: &str) -> Option<PathBuf> {
        let rel = Path::new(rel);
        if rel.is_absolute()
            || rel
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            return None;
        }
        Some(self.root.join(rel))
    }
}

impl ProjectProbe for FsProbe {
    fn exists(&self, rel: &str) -> bool {
        self.path(rel).is_some_and(|path| path.exists())
    }

    fn read(&self, rel: &str) -> Option<String> {
        let path = self.path(rel)?;
        if std::fs::metadata(&path).ok()?.len() > READ_CAP {
            return None;
        }
        std::fs::read_to_string(path).ok()
    }

    fn list(&self, rel: &str) -> Vec<String> {
        let Some(path) = self.path(rel) else {
            return Vec::new();
        };
        let mut names: Vec<String> = std::fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}
