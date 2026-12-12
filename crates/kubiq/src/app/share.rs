//! The window's side of the share family: the host's live shares through a Send server, as it
//! last said them.
//!
//! State only. The share dialog and the explorer mark read it.

use gpui::Context;
use kubiq_proto::ids::{ProjectId, ShareId};
use kubiq_proto::messages::Message;
use kubiq_proto::share::{DOWNLOADS, MAX_BYTES, ShareInfo, SharePhase, format_size};

use super::AppState;
use crate::state::FileDialog;

/// The share dialog's choices, while it is up.
pub struct ShareForm {
    pub project: ProjectId,
    pub rel_path: String,
    pub downloads: u32,
    pub expiry_secs: u32,
    /// The Zip box, for a single file. A folder or several files are zipped whatever this says.
    pub zip: bool,
    /// Share was pressed and the host has not answered yet.
    pub submitted: bool,
    /// The delete question is up.
    pub confirm_delete: bool,
    /// The delete was confirmed and `ShareDeleted` has not come yet.
    pub deleting: bool,
    /// The link was just copied: the Copy button shows a check until this passes.
    pub copied: bool,
}

/// How a summary reads: `name (size)` for one file, else `n files, m folders (size)`.
pub fn describe_summary(name: &str, summary: &ShareSummary) -> String {
    // At the cap the host stops counting, so every figure is a lower bound.
    let capped = summary.bytes > MAX_BYTES;
    let size = match capped {
        true => format!("more than {}", format_size(MAX_BYTES)),
        false => format_size(summary.bytes),
    };
    let least = if capped { "at least " } else { "" };
    match (summary.is_dir, summary.files) {
        (false, _) => format!("{name} ({size})"),
        (true, files) => {
            let folders = summary.folders;
            format!(
                "{least}{files} {}, {folders} {} ({size})",
                if files == 1 { "file" } else { "files" },
                if folders == 1 { "folder" } else { "folders" },
            )
        }
    }
}

/// An expiry as the choice says it: `5m`, `1h`.
pub fn expiry_label(secs: u32) -> String {
    match secs % 3600 {
        0 => format!("{}h", secs / 3600),
        _ => format!("{}m", secs / 60),
    }
}

impl ShareForm {
    /// Whether the payload is zipped whatever the box says.
    pub fn zip_forced(summary: Option<&ShareSummary>) -> bool {
        summary.is_some_and(|summary| summary.is_dir || summary.files > 1)
    }
}

/// What one [`Message::ShareSummarized`] said about a file or folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShareSummary {
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
    pub is_dir: bool,
}

/// The last progress of one share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShareProgress {
    pub phase: SharePhase,
    pub done_bytes: u64,
    pub total_bytes: u64,
}

/// What this window knows about the host's shares.
#[derive(Default)]
pub struct ShareState {
    /// Every live share, in start order.
    pub live: Vec<ShareInfo>,
    /// The last progress of each live share that has said any.
    pub progress: Vec<(ShareId, ShareProgress)>,
    /// The last summary: the project, the path, and what is there.
    pub summary: Option<(ProjectId, String, ShareSummary)>,
    /// The last [`Message::ShareFailed`]: the project, the path and the reason.
    pub failed: Option<(ProjectId, String, String)>,
    /// The dialog's choices, while the share dialog is up.
    pub form: Option<ShareForm>,
}

impl ShareState {
    /// The live share of this path, if there is one.
    pub fn of_path(&self, project_id: ProjectId, rel_path: &str) -> Option<&ShareInfo> {
        self.live
            .iter()
            .find(|share| share.project_id == project_id && share.rel_path == rel_path)
    }

    /// The last progress of a share.
    pub fn progress_of(&self, share_id: ShareId) -> Option<ShareProgress> {
        self.progress
            .iter()
            .find(|(id, _)| *id == share_id)
            .map(|(_, progress)| *progress)
    }

    /// The summary of this path, if it is the last one asked for.
    pub fn summary_of(&self, project_id: ProjectId, rel_path: &str) -> Option<ShareSummary> {
        self.summary
            .as_ref()
            .filter(|(project, path, _)| *project == project_id && path == rel_path)
            .map(|(_, _, summary)| *summary)
    }

    fn put(&mut self, share: ShareInfo) {
        match self.live.iter_mut().find(|live| live.id == share.id) {
            Some(live) => *live = share,
            None => self.live.push(share),
        }
    }

    fn gone(&mut self, share_id: ShareId) {
        self.live.retain(|share| share.id != share_id);
        self.progress.retain(|(id, _)| *id != share_id);
    }
}

impl AppState {
    /// The share family. `None` means the message was ours.
    pub(super) fn receive_share(
        &mut self,
        message: Message,
        cx: &mut Context<Self>,
    ) -> Option<Message> {
        match message {
            Message::ShareSummarized {
                project_id,
                rel_path,
                files,
                folders,
                bytes,
                is_dir,
            } => {
                let summary = ShareSummary {
                    files,
                    folders,
                    bytes,
                    is_dir,
                };
                self.shares.summary = Some((project_id, rel_path, summary));
            }
            Message::ShareStarted { share } | Message::ShareReady { share } => {
                if let Some(form) = &mut self.shares.form
                    && form.project == share.project_id
                    && form.rel_path == share.rel_path
                {
                    form.submitted = false;
                }
                self.shares.put(share);
            }
            Message::ShareProgress {
                share_id,
                phase,
                done_bytes,
                total_bytes,
                ..
            } => {
                let progress = ShareProgress {
                    phase,
                    done_bytes,
                    total_bytes,
                };
                // A progress that arrives after its share went is dropped.
                let live = self.shares.live.iter_mut().find(|s| s.id == share_id)?;
                live.phase = phase;
                match self
                    .shares
                    .progress
                    .iter_mut()
                    .find(|(id, _)| *id == share_id)
                {
                    Some((_, last)) => *last = progress,
                    None => self.shares.progress.push((share_id, progress)),
                }
            }
            Message::ShareFailed {
                project_id,
                rel_path,
                share_id,
                reason,
            } => {
                tracing::warn!("share of {rel_path:?} failed: {reason}");
                if let Some(form) = &mut self.shares.form
                    && form.project == project_id
                    && form.rel_path == rel_path
                {
                    form.submitted = false;
                    form.confirm_delete = false;
                    form.deleting = false;
                }
                if let Some(share_id) = share_id {
                    self.shares.gone(share_id);
                }
                // The dialog falls back to setup, which needs the summary again. A failure with
                // no share id is the summary's own, so it is not asked again.
                let reopened =
                    self.shares.form.as_ref().is_some_and(|form| {
                        form.project == project_id && form.rel_path == rel_path
                    });
                if reopened && share_id.is_some() {
                    self.ask_share_summary(project_id, rel_path.clone());
                }
                self.shares.failed = Some((project_id, rel_path, reason));
            }
            Message::ShareDeleted { share_id, .. } => {
                // The dialog of the share that went has nothing left to show.
                let path = self
                    .shares
                    .live
                    .iter()
                    .find(|share| share.id == share_id)
                    .map(|share| (share.project_id, share.rel_path.clone()));
                self.shares.gone(share_id);
                if let (Some((project, rel)), Some(form)) = (path, &self.shares.form)
                    && form.project == project
                    && form.rel_path == rel
                {
                    self.close_share_dialog(cx);
                }
            }
            Message::Shares { shares } => {
                self.shares
                    .progress
                    .retain(|(id, _)| shares.iter().any(|s| s.id == *id));
                self.shares.live = shares;
            }
            other => return Some(other),
        }
        cx.notify();
        None
    }

    /// Ask the host what sharing a path of the current project would send.
    pub fn ask_share_summary(&mut self, project_id: ProjectId, rel_path: String) {
        self.bus.send(Message::ShareSummary {
            project_id,
            rel_path,
        });
    }

    /// Start a share. The options are values from `kubiq_proto::share`.
    pub fn start_share(
        &mut self,
        project_id: ProjectId,
        rel_path: String,
        downloads: u32,
        expiry_secs: u32,
        zip: bool,
    ) {
        self.shares.failed = None;
        self.bus.send(Message::StartShare {
            project_id,
            rel_path,
            downloads,
            expiry_secs,
            zip,
        });
    }

    /// Delete one share, on the server too.
    pub fn delete_share(&mut self, project_id: ProjectId, share_id: ShareId) {
        self.bus.send(Message::DeleteShare {
            project_id,
            share_id: Some(share_id),
        });
    }
}

impl AppState {
    /// Raise the share dialog for a path. A path already shared opens live; otherwise the host is
    /// asked what sharing it would send.
    pub(super) fn open_share_dialog(&mut self, rel_path: String, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        self.shares.failed = None;
        if self.shares.of_path(project, &rel_path).is_none() {
            self.ask_share_summary(project, rel_path.clone());
        }
        self.shares.form = Some(ShareForm {
            project,
            rel_path: rel_path.clone(),
            downloads: DOWNLOADS[0],
            expiry_secs: 3600,
            zip: true,
            submitted: false,
            confirm_delete: false,
            deleting: false,
            copied: false,
        });
        self.workbench.file_dialog = Some(FileDialog::Share { rel_path });
        cx.notify();
    }

    /// The dialog goes away. A running share keeps running.
    pub fn close_share_dialog(&mut self, cx: &mut Context<Self>) {
        self.shares.form = None;
        self.shares.failed = None;
        if matches!(self.workbench.file_dialog, Some(FileDialog::Share { .. })) {
            self.workbench.file_dialog = None;
        }
        cx.notify();
    }

    pub fn set_share_downloads(&mut self, downloads: u32, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.shares.form {
            form.downloads = downloads;
            cx.notify();
        }
    }

    pub fn set_share_expiry(&mut self, secs: u32, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.shares.form {
            form.expiry_secs = secs;
            cx.notify();
        }
    }

    pub fn toggle_share_zip(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.shares.form {
            form.zip = !form.zip;
            cx.notify();
        }
    }

    /// Send the share the dialog describes. Refused over the size limit and while one is in
    /// flight.
    pub fn submit_share(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.shares.form else {
            return;
        };
        let summary = self.shares.summary_of(form.project, &form.rel_path);
        let Some(summary) = summary else {
            return;
        };
        if form.submitted || summary.bytes > MAX_BYTES {
            return;
        }
        let zip = form.zip || ShareForm::zip_forced(Some(&summary));
        let (project, rel, downloads, expiry) = (
            form.project,
            form.rel_path.clone(),
            form.downloads,
            form.expiry_secs,
        );
        if let Some(form) = &mut self.shares.form {
            form.submitted = true;
        }
        self.start_share(project, rel, downloads, expiry, zip);
        cx.notify();
    }

    pub fn ask_share_delete(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.shares.form {
            form.confirm_delete = true;
            cx.notify();
        }
    }

    pub fn cancel_share_delete(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.shares.form
            && !form.deleting
        {
            form.confirm_delete = false;
            cx.notify();
        }
    }

    /// The delete question's yes. The dialog closes when `ShareDeleted` arrives.
    pub fn confirm_share_delete(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.shares.form else {
            return;
        };
        if let Some(id) = self
            .shares
            .of_path(form.project, &form.rel_path)
            .map(|share| share.id)
        {
            let project = form.project;
            self.delete_share(project, id);
            if let Some(form) = &mut self.shares.form {
                form.deleting = true;
            }
        }
        cx.notify();
    }

    /// Open the ready link through the browser question.
    pub fn open_share_link(&mut self, url: String, cx: &mut Context<Self>) {
        self.open_web_link(url, cx);
    }

    /// Enter in the dialog: the delete question's yes while it is up, Copy once the link is
    /// ready, else Share.
    pub(super) fn share_enter(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.shares.form else {
            return;
        };
        if form.deleting {
            return;
        }
        let live = self.shares.of_path(form.project, &form.rel_path);
        if form.confirm_delete {
            self.confirm_share_delete(cx);
        } else if let Some(share) = live {
            if let Some(url) = share
                .url
                .clone()
                .filter(|_| share.phase == SharePhase::Ready)
            {
                self.copy_share_link(url, cx);
            }
        } else {
            self.submit_share(cx);
        }
    }

    /// Escape in the dialog: back from the delete question, else close.
    pub fn escape_share(&mut self, cx: &mut Context<Self>) {
        match self.shares.form.as_ref() {
            Some(form) if form.deleting => {}
            Some(form) if form.confirm_delete => self.cancel_share_delete(cx),
            _ => self.close_share_dialog(cx),
        }
    }

    /// Put the link on the clipboard, and show a check on the button for a moment.
    pub fn copy_share_link(&mut self, url: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
        if let Some(form) = &mut self.shares.form {
            form.copied = true;
        }
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |state, cx| {
                if let Some(form) = &mut state.shares.form {
                    form.copied = false;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_proto::share::EXPIRY_SECS;

    #[test]
    fn sizes_read_as_the_dialog_says_them() {
        assert_eq!(format_size(0), "0b");
        assert_eq!(format_size(123), "123b");
        assert_eq!(format_size(1023), "1023b");
        assert_eq!(format_size(1024), "1kb");
        assert_eq!(format_size(123 * 1024 + 500), "123kb");
        assert_eq!(format_size(1024 * 1024 - 1), "1023kb");
        assert_eq!(format_size(1024 * 1024), "1.0M");
        assert_eq!(format_size(3 * 1024 * 1024 + 400 * 1024), "3.4M");
    }

    #[test]
    fn expiries_read_short() {
        let labels: Vec<_> = EXPIRY_SECS.iter().map(|s| expiry_label(*s)).collect();
        assert_eq!(labels, ["5m", "15m", "30m", "1h", "6h", "24h"]);
    }

    #[test]
    fn summaries_read_by_kind() {
        let file = ShareSummary {
            files: 1,
            folders: 0,
            bytes: 2048,
            is_dir: false,
        };
        assert_eq!(describe_summary("a.txt", &file), "a.txt (2kb)");
        let dir = ShareSummary {
            files: 3,
            folders: 1,
            bytes: 5 * 1024 * 1024,
            is_dir: true,
        };
        assert_eq!(describe_summary("src", &dir), "3 files, 1 folder (5.0M)");
        assert!(ShareForm::zip_forced(Some(&dir)));
        assert!(!ShareForm::zip_forced(Some(&file)));
    }
}
