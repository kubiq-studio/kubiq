//! The API source list, `apis.toml` in the project's data directory, and the two rules that each
//! TOML file of this family obeys.
//!
//! - A file from a newer Kubiq is refused and never overwritten.
//! - A file that does not parse is an error, and it stays where it is. The shared file can hold a
//!   merge conflict that a person must see. The local one holds the protected marks, and to read
//!   it as empty would drop them.
//!
//! A key that this Kubiq does not know stays with its source, so an older Kubiq does not remove
//! what a newer one wrote.

use std::path::Path;

use kubiq_proto::api::{ApiSource, CollectionPlace};
use kubiq_proto::ids::ApiSourceId;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::atomic::write_atomic;
use crate::store::StoreError;

/// The format this Kubiq writes and understands, of `apis.toml` and of `api-values.toml`.
pub const API_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Row {
    id: ApiSourceId,
    name: String,
    collection: CollectionPlace,
    /// What this Kubiq does not know.
    #[serde(flatten)]
    rest: toml::Table,
}

#[derive(Default, Serialize, Deserialize)]
struct ListFile {
    version: u32,
    #[serde(default, rename = "source", skip_serializing_if = "Vec::is_empty")]
    sources: Vec<Row>,
}

/// The list. A missing file is no sources.
pub fn load(path: &Path) -> Result<Vec<ApiSource>, StoreError> {
    Ok(read::<ListFile>(path)?
        .unwrap_or_default()
        .sources
        .into_iter()
        .map(|row| ApiSource {
            id: row.id,
            name: row.name,
            collection: row.collection,
        })
        .collect())
}

/// Replace the list.
pub fn save(path: &Path, sources: &[ApiSource]) -> Result<(), StoreError> {
    let mut held = read::<ListFile>(path)?.unwrap_or_default().sources;
    let sources = sources
        .iter()
        .map(|source| Row {
            id: source.id,
            name: source.name.clone(),
            collection: source.collection.clone(),
            rest: held
                .iter_mut()
                .find(|row| row.id == source.id)
                .map(|row| std::mem::take(&mut row.rest))
                .unwrap_or_default(),
        })
        .collect();
    write(
        path,
        &ListFile {
            version: API_VERSION,
            sources,
        },
    )
}

/// Read a versioned file. `None` is no file.
pub fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, StoreError> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(StoreError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    #[derive(Deserialize)]
    struct Probe {
        #[serde(default)]
        version: u32,
    }
    if let Ok(Probe { version }) = toml::from_str::<Probe>(&raw)
        && version > API_VERSION
    {
        return Err(StoreError::UnknownVersion {
            path: path.to_path_buf(),
            found: version,
            supported: API_VERSION,
        });
    }
    toml::from_str::<T>(&raw)
        .map(Some)
        .map_err(|error| StoreError::Parse {
            path: path.to_path_buf(),
            preserved_as: None,
            message: error.message().to_string(),
        })
}

/// Write a file that [`read`] accepted: each caller reads it first, on the same thread.
pub fn write<T: Serialize>(path: &Path, file: &T) -> Result<(), StoreError> {
    let io = |source| StoreError::Io {
        path: path.to_path_buf(),
        source,
    };
    let body = toml::to_string_pretty(file).map_err(|error| io(std::io::Error::other(error)))?;
    write_atomic(path, body.as_bytes()).map_err(io)
}
