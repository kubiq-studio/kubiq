//! The pull requests of the Tasks mode: the lists, each one that is open, and the review draft.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui::{ListAlignment, ListState, px};
use kubiq_proto::ids::{BindingId, DraftEntryId, ProjectId, TaskSrcQueryId};
use kubiq_proto::providers::{
    Anchor, CheckState, DraftAt, PatchLine, PullDetail, PullFilter, PullRef, PullRow, Refusal,
    ReviewDraft, Rights, Side, Thread, patch_lines,
};
use serde::{Deserialize, Serialize};

/// What the pull requests were left on, kept with the view of the project.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullsChoice {
    #[serde(default)]
    pub providers: Vec<BindingId>,
    #[serde(default)]
    pub filter: PullFilter,
    /// The pull requests that have a tab, in tab order.
    #[serde(default)]
    pub tabs: Vec<PullRef>,
}

/// A page of an opened pull request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PullPage {
    #[default]
    Overview,
    Files,
    Threads,
    Checks,
}

impl PullPage {
    pub const ALL: [PullPage; 4] = [
        PullPage::Overview,
        PullPage::Files,
        PullPage::Threads,
        PullPage::Checks,
    ];

    pub fn label(self, detail: &PullDetail) -> String {
        match self {
            PullPage::Overview => "Overview".into(),
            PullPage::Files => format!("Files \u{b7} {}", detail.files.len()),
            PullPage::Threads => format!("Threads \u{b7} {} open", open_threads(detail)),
            PullPage::Checks => match failed(detail) {
                0 => format!("Checks \u{b7} {}", detail.checks.len()),
                n => format!("Checks \u{b7} {n} failed"),
            },
        }
    }
}

pub fn open_threads(detail: &PullDetail) -> usize {
    detail.threads.iter().filter(|one| !one.resolved).count()
}

pub fn failed(detail: &PullDetail) -> usize {
    detail
        .checks
        .iter()
        .filter(|one| one.state == CheckState::Failed)
        .count()
}

/// A pull request that was opened.
pub struct PullView {
    pub detail: Option<PullDetail>,
    pub rights: Rights,
    pub trouble: Option<Refusal>,
    /// The host refused a vote or a merge because the head moved, and why it says so. It stays
    /// until the user reloads, so a refresh that comes on its own does not hide it.
    pub moved: Option<String>,
    pub page: PullPage,
    /// The rows of the Files page. They are made once for each answer, because a patch can be long.
    pub rows: Rc<Vec<FileRow>>,
    /// The longest line of the patches, in characters.
    pub widest: usize,
    pub list: ListState,
    pub lit: Option<usize>,
}

impl Default for PullView {
    fn default() -> Self {
        Self {
            detail: None,
            rights: Rights::default(),
            trouble: None,
            moved: None,
            page: PullPage::default(),
            rows: Rc::default(),
            widest: 0,
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            lit: None,
        }
    }
}

impl PullView {
    /// The head that is on screen.
    pub fn head(&self) -> String {
        self.detail
            .as_ref()
            .map(|detail| detail.head.clone())
            .unwrap_or_default()
    }

    pub fn take(&mut self, detail: PullDetail, rights: Rights) {
        let rows = file_rows(&detail);
        if rows.len() != self.rows.len() {
            self.list = ListState::new(rows.len(), ListAlignment::Top, px(400.));
            self.lit = None;
        }
        self.widest = rows.iter().map(FileRow::chars).max().unwrap_or(0);
        self.rows = Rc::new(rows);
        self.rights = rights;
        self.trouble = None;
        self.detail = Some(detail);
    }

    /// Show one line of the changes. `false` when the line is not in them.
    pub fn go_to(&mut self, path: &str, line: u32, side: Side) -> bool {
        let file = self
            .detail
            .as_ref()
            .and_then(|detail| detail.files.iter().position(|held| held.path == path));
        let Some(row) = file.and_then(|file| row_of(&self.rows, file, line, side)) else {
            return false;
        };
        self.page = PullPage::Files;
        self.lit = Some(row);
        self.list.scroll_to(gpui::ListOffset {
            item_ix: row.saturating_sub(4),
            offset_in_item: px(0.),
        });
        true
    }
}

/// One row of the Files page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileRow {
    /// The head of a file, by its place in the detail.
    File(usize),
    Line {
        file: usize,
        old: Option<u32>,
        new: Option<u32>,
        mark: char,
        text: String,
    },
    /// A thread under its line, by its place in the detail.
    Thread(usize),
    /// The provider sent no patch for this file.
    NoPatch(usize),
}

impl FileRow {
    fn chars(&self) -> usize {
        match self {
            FileRow::Line { text, .. } => text.chars().count(),
            _ => 0,
        }
    }
}

/// The changes as rows, with each thread under its line. A thread on a line that is not in the
/// patch stands at the end of its file.
pub fn file_rows(detail: &PullDetail) -> Vec<FileRow> {
    let mut rows = Vec::new();
    for (file, held) in detail.files.iter().enumerate() {
        rows.push(FileRow::File(file));
        let mut left: Vec<(usize, &Anchor)> = detail
            .threads
            .iter()
            .enumerate()
            .filter_map(|(at, thread)| Some((at, thread.at.as_ref()?)))
            .filter(|(_, at)| at.path == held.path)
            .collect();
        let Some(patch) = &held.patch else {
            rows.push(FileRow::NoPatch(file));
            rows.extend(left.into_iter().map(|(at, _)| FileRow::Thread(at)));
            continue;
        };
        for line in patch_lines(patch) {
            let here = |at: &Anchor| line.at(at.side) == Some(at.line);
            rows.push(FileRow::Line {
                file,
                old: line.old,
                new: line.new,
                mark: line.mark,
                // A tab has no width in the row's text, so it is drawn as spaces.
                text: line.text.replace('\t', "    "),
            });
            left.retain(|(at, anchor)| {
                let hit = here(anchor);
                if hit {
                    rows.push(FileRow::Thread(*at));
                }
                !hit
            });
        }
        rows.extend(left.into_iter().map(|(at, _)| FileRow::Thread(at)));
    }
    rows
}

fn row_of(rows: &[FileRow], within: usize, line: u32, side: Side) -> Option<usize> {
    rows.iter().position(|row| match row {
        FileRow::Line { file, old, new, .. } if *file == within => {
            (match side {
                Side::Old => *old,
                Side::New => *new,
            }) == Some(line)
        }
        _ => false,
    })
}

/// A place in the code that a text names as `@path:line`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeRef {
    pub path: String,
    pub line: u32,
}

/// The code references of a text, each one once.
pub fn code_refs(text: &str) -> Vec<CodeRef> {
    let mut out: Vec<CodeRef> = Vec::new();
    for word in text.split_whitespace() {
        let Some(rest) = word.strip_prefix('@') else {
            continue;
        };
        let Some((path, tail)) = rest.split_once(':') else {
            continue;
        };
        let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
        let good = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '/' | '-' | '_');
        let Ok(line) = digits.parse::<u32>() else {
            continue;
        };
        let found = CodeRef {
            path: path.into(),
            line,
        };
        if !path.is_empty() && path.chars().all(good) && line > 0 && !out.contains(&found) {
            out.push(found);
        }
    }
    out
}

/// The changed lines of a pull request that a comment can name, for the code reference tool.
pub fn changed_lines(detail: &PullDetail, query: &str) -> Vec<(CodeRef, String)> {
    let query = query.trim().to_lowercase();
    let mut out = Vec::new();
    for file in &detail.files {
        let lines = file.patch.as_deref().map(patch_lines);
        for PatchLine {
            new, mark, text, ..
        } in lines.into_iter().flatten()
        {
            let (Some(line), '+') = (new, mark) else {
                continue;
            };
            let found = CodeRef {
                path: file.path.clone(),
                line,
            };
            let hay = format!("{}:{line} {text}", file.path).to_lowercase();
            if hay.contains(&query) {
                out.push((found, text.trim().to_string()));
            }
        }
    }
    out
}

/// Where a line comment goes: the same place that the host checks.
pub fn anchor(at: &CodeRef) -> DraftAt {
    DraftAt::Line(Anchor {
        path: at.path.clone(),
        side: Side::New,
        line: at.line,
    })
}

/// How many entries *Publish* sends.
pub fn goes(draft: Option<&ReviewDraft>) -> usize {
    draft.map_or(0, |draft| {
        draft.entries.iter().filter(|entry| entry.goes()).count()
    })
}

/// Whether *Publish* has something to send: an entry or a verdict.
pub fn can_publish(draft: Option<&ReviewDraft>) -> bool {
    goes(draft) > 0 || draft.is_some_and(|draft| draft.verdict.is_some())
}

/// The threads with the open ones first. The order of the provider stays inside each half.
pub fn threads_open_first(detail: &PullDetail) -> Vec<&Thread> {
    let (open, closed): (Vec<&Thread>, Vec<&Thread>) =
        detail.threads.iter().partition(|one| !one.resolved);
    open.into_iter().chain(closed).collect()
}

/// The task of an agent that answers the open threads of a pull request.
pub fn threads_prompt(detail: &PullDetail) -> String {
    let mut text = String::new();
    for thread in detail.threads.iter().filter(|one| !one.resolved) {
        let place = thread.at.as_ref().map_or("the pull request".into(), |at| {
            format!("{}:{}", at.path, at.line)
        });
        text.push_str(&format!("Thread {} at {place}\n", thread.id));
        for comment in &thread.comments {
            text.push_str(&format!("{}: {}\n", comment.author.name, comment.text));
        }
        text.push('\n');
    }
    format!(
        "Address the open review threads of the pull request {} in {}. This workspace has its \
         branch.\nChange the code where a thread asks for it. Then propose a reply to each thread \
         with the propose_reply tool of the kubiq-items server. A reply is a draft that the user \
         publishes. Do not push.\n\n{}\n",
        detail.row.key,
        detail.row.repo_name,
        crate::state::items::data(&text)
    )
}

/// Why a pull request is checked out. The answer brings the workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckedOut {
    /// Go to the workspace.
    Go,
    /// Stay here. The review draft is open.
    Review,
    /// Give the open threads to an agent there.
    Threads,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PullsAsk {
    List,
    Open(PullRef),
    /// A write, with the thread or the check that waits for it.
    Write(PullRef, String),
    CheckOut(PullRef, CheckedOut),
    Publish(PullRef),
}

/// Which tool of the draft is open over an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DraftTool {
    /// A code reference into the text that is edited.
    Reference,
    Link,
    /// The line of a new comment.
    NewLine,
}

#[derive(Default)]
pub struct PullsState {
    pub rows: BTreeMap<BindingId, Vec<PullRow>>,
    pub trouble: BTreeMap<BindingId, Refusal>,
    pub asked: Option<Vec<BindingId>>,
    pub ask: Option<TaskSrcQueryId>,
    pub waiting: BTreeSet<BindingId>,
    pub picked: Option<PullRef>,
    pub views: BTreeMap<PullRef, PullView>,
    pub drafts: BTreeMap<PullRef, ReviewDraft>,
    /// What went wrong in the last publish of a draft. The user decides what goes again.
    pub unsent: BTreeMap<PullRef, Vec<String>>,
    /// The pull requests whose draft is on the right.
    pub reviewing: BTreeSet<PullRef>,
    /// The entry that is edited.
    pub editing: Option<(PullRef, DraftEntryId)>,
    pub tool: Option<DraftTool>,
    /// The address in the link tool is not one that opens.
    pub bad_link: bool,
    /// The strategy that was picked, for each pull request.
    pub strategy: BTreeMap<PullRef, kubiq_proto::providers::Strategy>,
    /// The workspace that holds the head of each one.
    pub here: BTreeMap<PullRef, ProjectId>,
}

impl PullsState {
    /// The reviews that wait for the user, over every provider.
    pub fn needs_me(&self) -> usize {
        self.rows
            .values()
            .flatten()
            .filter(|row| row.needs_me())
            .count()
    }

    /// The rows of the shown providers, newest first.
    pub fn listed(&self, shown: &[BindingId], filter: PullFilter) -> Vec<(PullRef, &PullRow)> {
        let mut out: Vec<(PullRef, &PullRow)> = self
            .rows
            .iter()
            .filter(|(id, _)| shown.contains(id))
            .flat_map(|(id, rows)| rows.iter().map(|row| (at(*id, row), row)))
            .filter(|(_, row)| filter.keeps(row))
            .collect();
        out.sort_by_key(|(_, row)| std::cmp::Reverse(row.updated_at));
        out
    }

    /// What is known of a pull request: its detail, or its row in a list.
    pub fn row(&self, pull: &PullRef) -> Option<&PullRow> {
        self.views
            .get(pull)
            .and_then(|view| view.detail.as_ref())
            .map(|detail| &detail.row)
            .or_else(|| {
                self.rows
                    .get(&pull.provider)?
                    .iter()
                    .find(|row| row.number == pull.number && row.repo == pull.repo)
            })
    }

    pub fn refuse(&mut self, provider: Option<BindingId>, why: Refusal) {
        let who: Vec<BindingId> = match provider {
            Some(one) => vec![one],
            None => self.waiting.iter().copied().collect(),
        };
        for one in who {
            self.waiting.remove(&one);
            self.trouble.insert(one, why.clone());
        }
    }
}

pub fn at(provider: BindingId, row: &PullRow) -> PullRef {
    PullRef {
        provider,
        repo: row.repo.clone(),
        number: row.number,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_proto::providers::ChangedFile;

    fn detail() -> PullDetail {
        let file = |path: &str| ChangedFile {
            path: path.into(),
            patch: Some("@@ -1,2 +1,3 @@\n a\n+b\n c".into()),
            ..ChangedFile::default()
        };
        let thread = |id: &str, path: &str, line: u32| Thread {
            id: id.into(),
            at: Some(Anchor {
                path: path.into(),
                side: Side::New,
                line,
            }),
            resolved: false,
            resolvable: true,
            url: String::new(),
            comments: Vec::new(),
        };
        PullDetail {
            files: vec![file("a.rs"), file("b.rs")],
            threads: vec![thread("1", "b.rs", 2), thread("2", "a.rs", 99)],
            ..PullDetail::default()
        }
    }

    #[test]
    fn a_thread_stands_under_its_line_or_at_the_end_of_its_file() {
        let rows = file_rows(&detail());
        let at = |want: usize| {
            rows.iter()
                .position(|r| *r == FileRow::Thread(want))
                .unwrap()
        };
        let second = rows.iter().position(|r| *r == FileRow::File(1)).unwrap();
        assert_eq!(at(1), second - 1, "a line outside the patch ends its file");
        assert!(at(0) > second);
        assert!(matches!(
            &rows[at(0) - 1],
            FileRow::Line { new: Some(2), .. }
        ));
    }

    #[test]
    fn a_reference_opens_the_line_of_its_own_file() {
        let mut view = PullView::default();
        view.take(detail(), Rights::default());
        assert!(view.go_to("b.rs", 2, Side::New));
        let second = view.rows.iter().position(|r| *r == FileRow::File(1));
        assert!(view.lit > second);
        assert!(!view.go_to("b.rs", 40, Side::New));
        assert!(!view.go_to("c.rs", 2, Side::New));
    }

    #[test]
    fn references_are_read_from_words() {
        let refs =
            code_refs("See @src/query.ts:11, and @a.rs:3. Not me@x.example:4 or @bob or @x:0");
        let read: Vec<_> = refs.iter().map(|r| (r.path.as_str(), r.line)).collect();
        assert_eq!(read, vec![("src/query.ts", 11), ("a.rs", 3)]);
    }

    #[test]
    fn only_changed_lines_are_offered() {
        let found = changed_lines(&detail(), "b.rs");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0.line, 2);
    }
}
