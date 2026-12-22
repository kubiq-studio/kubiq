//! Reads a pack out of its web bundle, for a page that is saved with its libraries inside. The
//! layout is the one of `crate::web_assets::archive`, which writes it.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use flate2::read::DeflateDecoder;
use kubiq_proto::canvas::Pack;

const MAGIC: &[u8; 8] = b"KUBQBND1";
/// The most bytes that one bundle unpacks to. The largest pack has less than a quarter of it.
const BYTES_MAX: u64 = 64 * 1024 * 1024;

/// Every file of a pack. `web` is the directory with one folder for each bundle.
pub fn files(web: &Path, pack: Pack) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let bundle = newest(&web.join(pack.app())).ok_or_else(|| {
        format!(
            "The libraries of the pack \"{}\" are not on this computer yet. Open the canvas and \
             save again.",
            pack.name()
        )
    })?;
    read(&bundle).map_err(|error| {
        format!(
            "The libraries of the pack \"{}\" do not read: {error}",
            pack.name()
        )
    })
}

/// A new version of a pack is a new file beside the old one.
fn newest(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|it| it == "bundle"))
        .max_by_key(|path| path.metadata().and_then(|it| it.modified()).ok())
}

fn read(path: &Path) -> std::io::Result<BTreeMap<String, Vec<u8>>> {
    let broken = || std::io::Error::other("the bundle is damaged");
    let mut file = File::open(path)?;
    let end = file.metadata()?.len().checked_sub(16).ok_or_else(broken)?;
    let mut footer = [0u8; 16];
    file.seek(SeekFrom::Start(end))?;
    file.read_exact(&mut footer)?;
    let (at, magic) = footer.split_at(8);
    let index = u64::from_le_bytes(at.try_into().map_err(|_| broken())?);
    if magic != MAGIC || index > end || end > BYTES_MAX {
        return Err(broken());
    }
    let mut span = |from: u64, size: u64| -> std::io::Result<Vec<u8>> {
        if from.checked_add(size).is_none_or(|to| to > end) {
            return Err(broken());
        }
        let mut bytes = vec![0; size as usize];
        file.seek(SeekFrom::Start(from))?;
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    };
    let entries: Vec<(String, u64, u64, u64)> = serde_json::from_slice(&span(index, end - index)?)?;
    let mut left = BYTES_MAX;
    let mut files = BTreeMap::new();
    for (name, from, packed, size) in entries {
        left = left.checked_sub(size).ok_or_else(broken)?;
        let mut bytes = Vec::new();
        let packed = span(from, packed)?;
        DeflateDecoder::new(&packed[..])
            .take(size + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 != size {
            return Err(broken());
        }
        files.insert(name, bytes);
    }
    Ok(files)
}
