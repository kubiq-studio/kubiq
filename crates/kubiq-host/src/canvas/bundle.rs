//! Reads a pack out of its web bundle, for a page that is saved with its libraries inside. The
//! layout is the one of `crate::web_assets::archive`, which writes it.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use flate2::read::DeflateDecoder;
use kubiq_proto::canvas::Pack;

use crate::web_assets::WebAssets;

const MAGIC: &[u8; 8] = b"KUBQBND1";
/// The most bytes that one bundle unpacks to. The largest pack has less than a quarter of it.
const BYTES_MAX: u64 = 64 * 1024 * 1024;

/// How long a save waits for one pack. A download has a limit of its own for each file.
const WAIT: Duration = Duration::from_secs(5 * 60);

/// Every file of a pack. The host that saves downloads it when it is not there: the window can be on
/// another computer, and then its libraries are there and not here. This waits, so it is not for the
/// run loop.
pub fn files(packs: &Mutex<WebAssets>, pack: Pack) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let of = format!("The libraries of the pack \"{}\"", pack.name());
    let asked = packs
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .want(pack.app());
    let bundle = asked
        .recv_timeout(WAIT)
        .map_err(|_| format!("{of} did not arrive in time. Save again."))?
        .map_err(|error| format!("{of} could not be downloaded: {error}"))?;
    read(&bundle).map_err(|error| format!("{of} do not read: {error}"))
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
