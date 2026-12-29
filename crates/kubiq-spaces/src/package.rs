//! The `.kubiqspace` package: a zip with a fixed shape and a `SHA256SUMS` over every file.
//!
//! `pack` refuses a folder that would not run. `open` refuses an archive that is not exactly what
//! `pack` writes, and gives the verified bytes, so a package runs in place and nothing on the disk
//! can change under it. See `docs/package-format.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, anyhow, bail};

use crate::api::{self, Line};
use crate::bundle::{self, Bundle};
use crate::grants::sha256_hex;
use crate::manifest::{self, Manifest};
use crate::paths;
use crate::runtime::loader::{self, Graph};
use crate::signing::{self, SecretKey, Signer};

pub const EXTENSION: &str = "kubiqspace";
pub const SUMS: &str = "SHA256SUMS";
pub const MAX_ENTRIES: usize = 2_000;
pub const MAX_FILE: u64 = 16 << 20;
pub const MAX_TOTAL: u64 = 64 << 20;
/// The largest ratio of real size to packed size, for a file over `RATIO_FLOOR`.
pub const MAX_RATIO: u64 = 200;
pub const RATIO_FLOOR: u64 = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packed {
    pub path: PathBuf,
    pub files: usize,
    /// The bytes of the files before compression.
    pub bytes: u64,
    /// The size of the package.
    pub size: u64,
    pub sha256: String,
    pub signer: Option<Signer>,
    /// What the folder holds and the package leaves out.
    pub skipped: Vec<String>,
}

/// File bytes by plain path.
pub(crate) type Files = BTreeMap<String, Vec<u8>>;

fn no_key(name: &str, data: &[u8]) -> anyhow::Result<()> {
    if signing::holds_a_key(data) {
        bail!(
            "`{name}` holds a private key. Keep the key outside the folder. Who has it can publish updates in your name."
        );
    }
    Ok(())
}

/// The files of a folder that belong in a package, by plain path. A link is an error.
pub(crate) fn collect(root: &Path) -> anyhow::Result<(Files, Vec<String>)> {
    let mut files = BTreeMap::new();
    let mut skipped = Vec::new();
    let mut total = 0u64;
    let mut todo = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = todo.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&dir)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = format!("{prefix}{name}");
            let meta = entry.path().symlink_metadata()?;
            if bundle::ignored(&name) {
                // It would not ship, but the folder itself is copied and published too.
                if meta.is_file() && meta.len() < 4096 {
                    no_key(&rel, &std::fs::read(entry.path())?)?;
                }
                skipped.push(rel);
                continue;
            }
            if meta.file_type().is_symlink() {
                bail!("`{rel}` is a symbolic link. A package holds only real files.");
            }
            if paths::normalize(&rel).as_deref() != Some(rel.as_str()) {
                bail!("`{rel}` is not a name a package can hold.");
            }
            if meta.is_dir() {
                todo.push((entry.path(), format!("{rel}/")));
            } else if meta.is_file() {
                if meta.len() > MAX_FILE {
                    bail!("`{rel}` is larger than {} MiB.", MAX_FILE >> 20);
                }
                total += meta.len();
                if total > MAX_TOTAL || files.len() >= MAX_ENTRIES {
                    bail!(
                        "The space is larger than {} MiB or {MAX_ENTRIES} files.",
                        MAX_TOTAL >> 20
                    );
                }
                let data = std::fs::read(entry.path())?;
                no_key(&rel, &data)?;
                files.insert(rel, data);
            } else {
                bail!("`{rel}` is not a regular file.");
            }
        }
    }
    skipped.sort();
    Ok((files, skipped))
}

/// What `check` read.
pub struct Checked {
    pub manifest: Manifest,
    pub line: &'static Line,
    pub graph: Graph,
}

/// Check that a bundle would load: the manifest, the version of the API, every import and every
/// library hash.
pub fn check(bundle: &Bundle) -> anyhow::Result<Checked> {
    loader::deep(|| check_here(bundle))?
}

fn check_here(bundle: &Bundle) -> anyhow::Result<Checked> {
    let manifest = bundle.manifest()?;
    let line = api::pick(api::lines(), manifest.space.api.as_deref()).map_err(|e| anyhow!(e))?;
    let graph = loader::graph(bundle, &manifest, line).map_err(|e| anyhow!(e))?;
    for (name, lib) in &manifest.libs {
        let path = paths::normalize(&lib.path).unwrap_or_default();
        loader::load(bundle, &manifest, line, &path).map_err(|e| anyhow!("libs.{name}: {e}"))?;
    }
    Ok(Checked {
        manifest,
        line,
        graph,
    })
}

fn sums(files: &BTreeMap<String, Vec<u8>>) -> String {
    files
        .iter()
        .map(|(name, bytes)| format!("{}  {name}\n", sha256_hex(bytes)))
        .collect()
}

/// The version of a signed package. Signed versions replace each other, so they need an order.
pub fn ordered(version: &str) -> anyhow::Result<semver::Version> {
    semver::Version::parse(version).map_err(|_| {
        anyhow!("The version `{version}` of a signed space must be MAJOR.MINOR.PATCH, for example 1.4.0.")
    })
}

/// Write the package of a folder, without a signature.
pub fn pack(folder: &Path, out: Option<&Path>) -> anyhow::Result<Packed> {
    pack_with(folder, out, None)
}

/// Write the package of a folder, signed when there is a key. The same folder and the same key give
/// the same bytes.
pub fn pack_with(
    folder: &Path,
    out: Option<&Path>,
    key: Option<&SecretKey>,
) -> anyhow::Result<Packed> {
    let bundle =
        Bundle::folder(folder).with_context(|| format!("cannot open {}", folder.display()))?;
    let Checked { manifest, line, .. } = check(&bundle)?;
    if manifest.space.api.is_none() {
        bail!(api::missing(line));
    }
    for (name, lib) in &manifest.libs {
        if lib.sha256.is_none() {
            bail!(
                "libs.{name} has no sha256 in {}. A package names the exact file of every library. Add the hash with _tools/vendor-lib.mjs.",
                manifest::FILE
            );
        }
    }
    let (files, skipped) = collect(bundle.path())?;
    if !files.contains_key(manifest::FILE) {
        bail!("The folder has no {}.", manifest::FILE);
    }
    for own in [SUMS, signing::FILE] {
        // `verify` refuses two names that differ only by the case of a letter.
        if files.keys().any(|k| k.eq_ignore_ascii_case(own)) {
            bail!("The folder holds a file named {own}. The package writes its own.");
        }
    }
    if let Some(key) = key {
        ordered(&manifest.space.version)?;
        if let Some((name, _)) = files.iter().find(|(_, data)| key.is_in(data)) {
            bail!("`{name}` holds the private key.");
        }
    }

    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .last_modified_time(zip::DateTime::default())
        .unix_permissions(0o644);
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    // The manifest is first, so a reader finds what the package is without the index.
    let mut order: Vec<&String> = files
        .keys()
        .filter(|k| k.as_str() != manifest::FILE)
        .collect();
    order.insert(0, files.get_key_value(manifest::FILE).unwrap().0);
    for name in order {
        writer.start_file(name.as_str(), options)?;
        writer.write_all(&files[name])?;
    }
    writer.start_file(SUMS, options)?;
    let sums = sums(&files);
    writer.write_all(sums.as_bytes())?;
    if let Some(key) = key {
        writer.start_file(signing::FILE, options)?;
        let space = &manifest.space;
        writer.write_all(
            key.sign(&space.id, &space.version, sums.as_bytes())
                .as_bytes(),
        )?;
    }
    let bytes = writer.finish()?.into_inner();

    let path = match out {
        Some(p) => p.to_path_buf(),
        None => folder.join(format!(
            "{}-{}.{EXTENSION}",
            manifest.space.id, manifest.space.version
        )),
    };
    crate::powers::write_atomic(&path, &bytes)
        .with_context(|| format!("cannot write {}", path.display()))?;
    Ok(Packed {
        path,
        files: files.len(),
        bytes: files.values().map(|b| b.len() as u64).sum(),
        size: bytes.len() as u64,
        sha256: sha256_hex(&bytes),
        signer: key.map(SecretKey::signer),
        skipped,
    })
}

/// Read the end record of the archive, and refuse every shape that `pack` does not write.
///
/// The answer is the entry count the archive states. The reader folds two entries of one name into
/// one, so this number is how a doubled name shows. For that the record must be the real one: it is
/// the last 22 bytes, with no comment after it. A comment can hold bytes that look like a record.
fn end_record(bytes: &[u8]) -> anyhow::Result<usize> {
    let odd = || {
        anyhow!(
            "The package is not an archive as `pack` writes it: it has a comment, bytes before or after the archive, or the large format."
        )
    };
    let at = bytes.len().checked_sub(22).ok_or_else(odd)?;
    let end = &bytes[at..];
    let u16_at = |i: usize| u16::from_le_bytes([end[i], end[i + 1]]) as usize;
    let u32_at =
        |i: usize| u32::from_le_bytes([end[i], end[i + 1], end[i + 2], end[i + 3]]) as usize;
    let (on_disk, count, index_size, index_at) = (u16_at(8), u16_at(10), u32_at(12), u32_at(16));
    let plain = end[..4] == [0x50, 0x4b, 0x05, 0x06]
        // One disk, and no comment.
        && end[4..8] == [0; 4]
        && u16_at(20) == 0
        && on_disk == count
        // These values send a reader to the record of the large format.
        && count != 0xffff
        && index_size != 0xffff_ffff
        && index_at != 0xffff_ffff
        // The index ends where the record starts, and the archive starts with an entry.
        && index_at.checked_add(index_size) == Some(at)
        && bytes.starts_with(&[0x50, 0x4b, 0x03, 0x04])
        && !(at >= 20 && bytes[at - 20..at - 16] == [0x50, 0x4b, 0x06, 0x07]);
    if !plain {
        return Err(odd());
    }
    Ok(count)
}

/// The checked files of a package.
#[derive(Debug)]
pub struct Verified {
    /// Every file but `SHA256SUMS` and `SIGNATURE`.
    pub files: BTreeMap<String, Arc<Vec<u8>>>,
    pub manifest: Manifest,
    /// `None` for a package with no signature. A wrong one is an error and never `None`.
    pub signer: Option<Signer>,
}

/// Read and verify a package from its bytes.
pub fn verify(bytes: &[u8]) -> anyhow::Result<Verified> {
    if bytes.len() as u64 > MAX_TOTAL {
        bail!("The package is larger than {} MiB.", MAX_TOTAL >> 20);
    }
    // The count is checked before the reader builds its index of the entries.
    let stated = end_record(bytes)?;
    if stated > MAX_ENTRIES + 2 {
        bail!("The package holds more than {MAX_ENTRIES} files.");
    }
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).context("the package is not a zip archive")?;
    if stated != archive.len() {
        bail!("The package holds two entries with one name, or its index is damaged.");
    }
    let mut files: BTreeMap<String, Arc<Vec<u8>>> = BTreeMap::new();
    let mut folded = BTreeSet::new();
    let mut total = 0u64;
    for i in 0..archive.len() {
        let mut file = archive
            .by_index(i)
            .context("the package has an entry that cannot be read")?;
        let name = file
            .name()
            .map_err(|_| anyhow!("The package has a name that is not UTF-8."))?
            .into_owned();
        if file.is_dir()
            || file.is_symlink()
            || file
                .unix_mode()
                .is_some_and(|m| m & 0o170000 != 0 && m & 0o170000 != 0o100000)
        {
            bail!("`{name}` is a folder, a link or a device. A package holds only files.");
        }
        if file.encrypted() {
            bail!("`{name}` is encrypted.");
        }
        if paths::normalize(&name).as_deref() != Some(name.as_str()) || name.is_empty() {
            bail!("`{name}` is not a path inside the package.");
        }
        if name != SUMS && name.split('/').any(bundle::ignored) {
            bail!("`{name}` does not belong in a package.");
        }
        if !folded.insert(name.to_lowercase()) {
            bail!("The package holds `{name}` twice.");
        }
        let (size, packed) = (file.size(), file.compressed_size());
        if size > MAX_FILE {
            bail!("`{name}` is larger than {} MiB.", MAX_FILE >> 20);
        }
        if size > RATIO_FLOOR && size / packed.max(1) > MAX_RATIO {
            bail!("`{name}` unpacks to more than {MAX_RATIO} times its packed size.");
        }
        total += size;
        if total > MAX_TOTAL {
            bail!("The package unpacks to more than {} MiB.", MAX_TOTAL >> 20);
        }
        // The stated size is a claim. The read stops one byte after it, whatever the data says.
        let mut data = Vec::with_capacity(size as usize);
        (&mut file)
            .take(size + 1)
            .read_to_end(&mut data)
            .with_context(|| format!("cannot unpack `{name}`"))?;
        if data.len() as u64 != size {
            bail!("`{name}` does not have the size the package states.");
        }
        files.insert(name, Arc::new(data));
    }

    let signature = files.remove(signing::FILE);
    let signed = files
        .remove(SUMS)
        .ok_or_else(|| anyhow!("The package has no {SUMS}."))?;
    if files.len() > MAX_ENTRIES {
        bail!("The package holds more than {MAX_ENTRIES} files.");
    }
    let sums = std::str::from_utf8(&signed).map_err(|_| anyhow!("{SUMS} is not text."))?;
    let mut listed = BTreeSet::new();
    for line in sums.lines() {
        let (hash, name) = line
            .split_once("  ")
            .ok_or_else(|| anyhow!("{SUMS} has a line that is not `<sha256>  <path>`."))?;
        let Some(data) = files.get(name) else {
            bail!("{SUMS} lists `{name}`, and the package does not hold it.")
        };
        if !listed.insert(name) {
            bail!("{SUMS} lists `{name}` twice.");
        }
        if sha256_hex(data) != hash {
            bail!("`{name}` does not match its hash in {SUMS}.");
        }
    }
    if let Some(extra) = files.keys().find(|k| !listed.contains(k.as_str())) {
        bail!("The package holds `{extra}`, and {SUMS} does not list it.");
    }
    if !files.contains_key(manifest::FILE) {
        bail!("The package has no {}.", manifest::FILE);
    }
    let manifest = std::str::from_utf8(&files[manifest::FILE])
        .map_err(|_| anyhow!("{} is not text.", manifest::FILE))
        .and_then(|t| Manifest::parse(t).map_err(|e| anyhow!("{}: {e}", manifest::FILE)))?;
    let signer = match signature {
        None => None,
        Some(file) => {
            let space = &manifest.space;
            let signer = signing::verify(&file, &space.id, &space.version, &signed)?;
            ordered(&space.version)?;
            Some(signer)
        }
    };
    Ok(Verified {
        files,
        manifest,
        signer,
    })
}

/// Open a package to run in place, from its verified bytes.
pub fn open(path: &Path) -> anyhow::Result<Bundle> {
    let size = std::fs::metadata(path)
        .with_context(|| format!("cannot read {}", path.display()))?
        .len();
    if size > MAX_TOTAL {
        bail!("The package is larger than {} MiB.", MAX_TOTAL >> 20);
    }
    let bytes = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    let Verified {
        files,
        manifest,
        signer,
    } = verify(&bytes).with_context(|| format!("{} is not a valid package", path.display()))?;
    Ok(Bundle::Package {
        path: path.to_path_buf(),
        sha256: sha256_hex(&bytes),
        signer,
        id: manifest.space.id,
        files,
    })
}

/// Write the verified files of a package into an empty or absent folder.
pub fn unpack(path: &Path, dest: &Path) -> anyhow::Result<usize> {
    let Bundle::Package { files, .. } = open(path)? else {
        unreachable!()
    };
    if dest.exists() && std::fs::read_dir(dest)?.next().is_some() {
        bail!("{} is not empty.", dest.display());
    }
    std::fs::create_dir_all(dest)?;
    let root = dest.canonicalize()?;
    for (name, data) in &files {
        let target = root.join(name);
        std::fs::create_dir_all(target.parent().unwrap_or(&root))?;
        std::fs::write(target, data.as_ref())?;
    }
    Ok(files.len())
}
