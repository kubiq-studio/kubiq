//! Share via wormhole: a project file or folder uploaded, end-to-end encrypted, to a Send server.
//!
//! The host owns every share. It encrypts and uploads on a thread of its own and keeps the owner
//! token, which is what deletes the remote copy, in its memory only. The interface asks for a
//! share and reads the live ones from the messages the host broadcasts. A share is runtime state:
//! nothing here is written to disk, and a host that restarts has no shares.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::{ProjectId, ShareId};

/// The Send server a share goes to when the host settings name none
/// (`HostSettings::share_server`).
pub const DEFAULT_SERVER: &str = "https://send.vis.ee";

/// The largest payload a share accepts, in bytes. Checked on the file or folder before anything
/// is packed, and again on the archive before anything is sent.
pub const MAX_BYTES: u64 = 100 * 1024 * 1024;

/// The download limits a share may ask for. The default server accepts at most 20.
pub const DOWNLOADS: [u32; 4] = [1, 5, 10, 20];

/// The expiry times a share may ask for, in seconds: 5m, 15m, 30m, 1h, 6h, 24h. The default
/// server accepts at most 72 hours.
pub const EXPIRY_SECS: [u32; 6] = [300, 900, 1800, 3600, 6 * 3600, 24 * 3600];

/// Whether `downloads` and `expiry_secs` are values a share may ask for. The error names the one
/// that is not.
pub fn check_options(downloads: u32, expiry_secs: u32) -> Result<(), String> {
    if !DOWNLOADS.contains(&downloads) {
        return Err(format!("{downloads} downloads is not an allowed limit"));
    }
    if !EXPIRY_SECS.contains(&expiry_secs) {
        return Err(format!("an expiry of {expiry_secs} seconds is not allowed"));
    }
    Ok(())
}

/// Where a share is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SharePhase {
    /// The payload is packed into a zip archive.
    Compressing,
    /// The payload is encrypted and uploaded.
    Sending,
    /// The upload is complete and the link works.
    Ready,
}

/// A share link with its key taken out: what a log line and the bus tape may hold. The key is the
/// link's fragment, and whoever has it can read the share.
pub fn without_key(url: &str) -> String {
    match url.split_once('#') {
        Some((base, _)) => format!("{base}#***"),
        None => url.to_string(),
    }
}

/// A byte count the way the share dialog writes it: `123b`, `123kb`, `3.4M`.
pub fn format_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * 1024;
    if bytes < KB {
        format!("{bytes}b")
    } else if bytes < MB {
        format!("{}kb", bytes / KB)
    } else {
        format!("{:.1}M", bytes as f64 / MB as f64)
    }
}

/// One live share, as the host announces it.
///
/// `Debug` is written by hand so that the key in [`Self::url`] never reaches a log line.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareInfo {
    pub id: ShareId,
    pub project_id: ProjectId,
    /// The shared file or folder, project-relative, forward-slashed.
    pub rel_path: String,
    /// The link to give out, with the decryption key in its fragment. `None` until the upload is
    /// complete.
    pub url: Option<String>,
    pub phase: SharePhase,
    /// How many downloads the server allows before it deletes the share.
    pub downloads: u32,
    /// How long the server keeps the share after the upload, in seconds.
    pub expiry_secs: u32,
    /// Whether the payload is sent as a zip archive. Always `true` for a folder.
    pub zip: bool,
    /// When the server deletes the share. `None` until the upload is complete.
    pub expires_at: Option<DateTime<Utc>>,
}

impl std::fmt::Debug for ShareInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShareInfo")
            .field("id", &self.id)
            .field("project_id", &self.project_id)
            .field("rel_path", &self.rel_path)
            .field("url", &self.url.as_deref().map(without_key))
            .field("phase", &self.phase)
            .field("downloads", &self.downloads)
            .field("expiry_secs", &self.expiry_secs)
            .field("zip", &self.zip)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}
