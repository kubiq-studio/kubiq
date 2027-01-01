//! The long views, each with its scrollbar: a tree, a markdown preview, a runbook, a notebook, a
//! chat and a settings page.

use kubiq_proto::files::EntryKind;
use kubiq_proto::messages::Message;
use kubiq_proto::notebook::{KernelState, NotebookEvent, RunPolicy};

use super::*;

pub(super) fn contents(fx: &mut Fx, rel: &str, text: &str) {
    let state = fx.state.clone();
    let path = rel.to_string();
    state.update(&mut fx.cx, |s, cx| s.select_file(path, cx));
    fx.cx.run_until_parked();
    let len = text.len() as u64;
    let project_id = fx.project;
    fx.send(Message::ProjectFileContents {
        project_id,
        rel_path: rel.to_string(),
        contents: kubiq_proto::files::FileContents {
            bytes: text.as_bytes().to_vec(),
            len,
            truncated: false,
            is_binary: false,
            version: Some(kubiq_proto::files::FileVersion {
                len,
                modified: None,
            }),
        },
    });
}

#[test]
#[ignore]
fn scrollbars_capture() {
    let mut fx = open();
    let p = fx.project;
    let mut entries: Vec<_> = (0..80)
        .map(|n| entry("", &format!("file-{n:02}.rs"), EntryKind::File))
        .collect();
    for name in ["long.md", "long.runbook.md", "long.ipynb"] {
        entries.push(entry("", name, EntryKind::File));
    }
    fx.send(Message::ProjectTreeListing {
        project_id: p,
        rel_path: String::new(),
        listings: vec![listing("", entries)],
    });
    fx.mode(RailMode::IDE);

    let prose = |n: usize| {
        format!(
            "## Section {n}\n\nA paragraph of the section, long enough to wrap once or twice in the column it is read in, so the page is taller than its pane.\n\n"
        )
    };
    let markdown: String = (1..60).map(prose).collect();
    contents(&mut fx, "long.md", &markdown);
    fx.shot("bars-warmup");
    update(&mut fx, |s, _, cx| {
        let key = s
            .open_project(cx)
            .and_then(|o| o.editor.active_file().map(|f| f.key()))
            .expect("a file is open");
        s.set_view_layout(&key, kubiq::state::editor::ViewLayout::Preview, cx);
    });
    fx.shot("bars-markdown");
    scroll(&mut fx, -1500.);
    fx.shot("bars-markdown-later");

    let runbook: String = (1..40)
        .map(|n| format!("{}```bash {{#cell-{n}}}\necho {n}\n```\n\n", prose(n)))
        .collect();
    contents(
        &mut fx,
        "long.runbook.md",
        &format!("---\nkubiq: runbook\n---\n\n# Long\n\n{runbook}"),
    );
    fx.shot("bars-runbook");

    contents(&mut fx, "long.ipynb", "{}");
    fx.shot("bars-notebook-warmup");
    let cells = (0..40)
        .map(|n| kubiq_notebook::CellView {
            id: format!("c{n}"),
            kind: kubiq_notebook::CellKind::Markdown,
            source: format!("### Cell {n}\n\nSome words."),
            execution_count: None,
            outputs: Vec::new(),
            stale: false,
        })
        .collect();
    fx.send(Message::NotebookEvent {
        project_id: p,
        path: "long.ipynb".to_string(),
        event: Box::new(NotebookEvent::Snapshot {
            rev: 1,
            cells,
            dirty: false,
            can_undo: false,
            can_redo: false,
            kernel: KernelState::Off,
            kernel_label: None,
            language: None,
            policy: RunPolicy::Ask,
            bound: None,
            auto_notify: false,
            pending_notify: 0,
        }),
    });
    fx.shot("bars-notebook");

    update(&mut fx, |s, _, cx| s.toggle_settings(cx));
    fx.shot("bars-settings");
}

#[test]
#[ignore]
fn chat_scrollbar_capture() {
    use kubiq_proto::conversation::{ConvContent, ConvUpdate};
    let (mut fx, id) = open_agent(1200., 760.);
    for seq in 0..60_u64 {
        let content = ConvContent::Text(format!("Message {seq}, with a few words in it."));
        let update = if seq % 2 == 0 {
            ConvUpdate::UserChunk {
                content,
                message_id: Some(format!("u{seq}")),
                at: None,
            }
        } else {
            ConvUpdate::AgentChunk {
                content,
                message_id: Some(format!("m{seq}")),
                subagent: None,
                at: None,
            }
        };
        fx.send(Message::ConversationUpdate {
            agent_id: id,
            seq: seq + 1,
            update: Box::new(update),
            raw: None,
        });
    }
    fx.mode(RailMode::IDE);
    update(&mut fx, |s, _, cx| {
        if let Some(tab) = s.open_chat_tab_now(cx) {
            s.attach_chat(tab, Some(id), cx);
        }
    });
    fx.shot("bars-chat-warmup");
    fx.shot("bars-chat");
}

/// The panels beside the documents: a lane of the board and the branches of a repository.
#[test]
#[ignore]
fn panel_scrollbars_capture() {
    let mut fx = open_sized(1200., 600.);
    let p = fx.project;
    for n in 0..40 {
        // Cards of two heights, so the bar of the lane has to guess at the ones it did not draw.
        let words = if n % 3 == 0 {
            " with a longer title that wraps"
        } else {
            ""
        };
        fx.send(Message::TaskCreated {
            project_id: p,
            task: a_task(
                &format!("T-{n}"),
                &format!("Task {n}{words}"),
                Status::Ready,
            ),
        });
    }
    fx.mode(RailMode::TASKS);
    fx.shot("bars-board-warmup");
    fx.shot("bars-board");

    fx.send(Message::GitRefs {
        project_id: p,
        repo: String::new(),
        refs: (0..60)
            .map(|n| gref(&format!("branch-{n:02}"), GitRefKind::Local, n == 0))
            .collect(),
    });
    fx.mode(RailMode::GIT);
    fx.shot("bars-git-warmup");
    fx.shot("bars-git");
}
