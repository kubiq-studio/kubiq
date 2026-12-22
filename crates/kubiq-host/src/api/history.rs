//! The kept sends of each request, under `local/api/history/<source>/<path of the request>/`.
//!
//! The folders follow the collection's own, so a rename of a folder is one rename here. A file is
//! two lines of JSON: the row, then the exchange. The list reads only the first.
//!
//! **Only a masked exchange gets here.** The caller masks. This module cuts each body.

use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};

use kubiq_proto::api::{Exchange, HistoryRow, Pair, ResponseView, SentView};
use kubiq_proto::ids::{ApiHistoryId, ApiSourceId};
use serde::{Deserialize, Serialize};

use super::collection::clean;
use crate::atomic::write_atomic;

/// The most sends kept for one request.
pub const KEPT: usize = 50;
/// The most of a body that is kept.
pub const MAX_BODY: usize = 256 * 1024;

#[derive(Serialize, Deserialize)]
struct Kept {
    sent: SentView,
    /// `None`: no answer came.
    response: Option<KeptResponse>,
}

/// A response with its body as text. A binary body is its size only.
#[derive(Serialize, Deserialize)]
pub struct KeptResponse {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<Pair>,
    pub body: String,
    pub size: u64,
    pub truncated: bool,
    pub elapsed_ms: u64,
    pub redirects: Vec<String>,
}

/// A body as text, or `None` for a binary one. The client can cut a body inside a character.
pub fn as_text(body: &[u8], truncated: bool) -> Option<&str> {
    let text = match std::str::from_utf8(body) {
        Ok(text) => text,
        Err(error) if truncated && error.error_len().is_none() => {
            std::str::from_utf8(&body[..error.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    (!text.contains('\0')).then_some(text)
}

fn cut(text: &mut String) -> bool {
    if text.len() <= MAX_BODY {
        return false;
    }
    text.truncate(text.floor_char_boundary(MAX_BODY));
    true
}

/// The history of one project.
pub struct History {
    dir: PathBuf,
}

impl History {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    fn of(&self, source: ApiSourceId, rel: &str) -> Result<PathBuf, String> {
        let rel = clean(rel)?;
        if rel.is_empty() {
            return Err("That is not a request.".into());
        }
        Ok(self.dir.join(source.to_string()).join(rel))
    }

    /// Keep one send, then drop the oldest ones over [`KEPT`].
    pub fn add(
        &self,
        source: ApiSourceId,
        rel: &str,
        row: &HistoryRow,
        mut sent: SentView,
        mut response: Option<KeptResponse>,
    ) -> Result<(), String> {
        let dir = self.of(source, rel)?;
        cut(&mut sent.body);
        if let Some(response) = &mut response {
            response.truncated |= cut(&mut response.body);
        }
        let said = |error: serde_json::Error| error.to_string();
        let row_line = serde_json::to_string(row).map_err(said)?;
        let kept = serde_json::to_string(&Kept { sent, response }).map_err(said)?;
        write_atomic(
            &dir.join(format!("{}.jsonl", row.id)),
            format!("{row_line}\n{kept}\n").as_bytes(),
        )
        .map_err(|error| error.to_string())?;
        for old in rows(&dir).into_iter().skip(KEPT) {
            let _ = std::fs::remove_file(dir.join(format!("{}.jsonl", old.id)));
        }
        Ok(())
    }

    /// Newest first.
    pub fn list(&self, source: ApiSourceId, rel: &str) -> Vec<HistoryRow> {
        self.of(source, rel)
            .map(|dir| rows(&dir))
            .unwrap_or_default()
    }

    pub fn read(
        &self,
        source: ApiSourceId,
        rel: &str,
        id: ApiHistoryId,
    ) -> Result<Exchange, String> {
        let path = self.of(source, rel)?.join(format!("{id}.jsonl"));
        let text = std::fs::read_to_string(path)
            .map_err(|_| "That send is not in the history any more.".to_string())?;
        let mut lines = text.lines();
        let row = lines
            .next()
            .and_then(|line| serde_json::from_str::<HistoryRow>(line).ok());
        let kept = lines
            .next()
            .and_then(|line| serde_json::from_str::<Kept>(line).ok());
        let (Some(row), Some(kept)) = (row, kept) else {
            return Err("That send cannot be read.".into());
        };
        let Some(response) = kept.response else {
            return Err(match row.outcome {
                kubiq_proto::api::HistoryOutcome::Failed(why) => why,
                kubiq_proto::api::HistoryOutcome::Answered { .. } => {
                    "That send cannot be read.".into()
                }
            });
        };
        Ok(Exchange {
            sent: kept.sent,
            response: ResponseView {
                status: response.status,
                status_text: response.status_text,
                headers: response.headers,
                body: response.body.into_bytes(),
                size: response.size,
                truncated: response.truncated,
                elapsed_ms: response.elapsed_ms,
                redirects: response.redirects,
            },
        })
    }

    /// A request or a folder has a new path.
    pub fn moved(&self, source: ApiSourceId, from: &str, to: &str) {
        let (Ok(from), Ok(to)) = (self.of(source, from), self.of(source, to)) else {
            return;
        };
        if from == to || !from.is_dir() {
            return;
        }
        // What is at the new path belongs to a file that is gone.
        remove(&to);
        if let Some(parent) = to.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(error) = std::fs::rename(&from, &to) {
            tracing::warn!("the history of a renamed API request was not moved: {error}");
        }
    }

    /// Forget a request's sends, or those of each request in a folder.
    pub fn remove(&self, source: ApiSourceId, rel: &str) {
        if let Ok(dir) = self.of(source, rel) {
            remove(&dir);
        }
    }
}

fn remove(dir: &Path) {
    if dir.is_dir()
        && let Err(error) = std::fs::remove_dir_all(dir)
    {
        tracing::warn!("an API request's history was not removed: {error}");
    }
}

fn rows(dir: &Path) -> Vec<HistoryRow> {
    let mut out: Vec<HistoryRow> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "jsonl"))
        .filter_map(|entry| {
            let mut line = String::new();
            BufReader::new(std::fs::File::open(entry.path()).ok()?)
                .read_line(&mut line)
                .ok()?;
            serde_json::from_str(&line).ok()
        })
        .collect();
    out.sort_by_key(|row| std::cmp::Reverse((row.at, row.id)));
    out
}
