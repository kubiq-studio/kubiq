//! One output of a notebook cell, drawn: text, an image, markdown, a table, a chart or a live
//! widget, else a placeholder that names its types.

use gpui::{AnyElement, Context};
use kubiq_notebook::output as out;
use kubiq_proto::notebook::Output;

use crate::app::AppState;
use crate::state::notebook::Key;
use crate::theme;
use crate::ui::cells::output;

pub(super) fn output_view(_key: &Key, cell: &str, i: usize, o: &Output, cx: &mut Context<AppState>) -> AnyElement {
    let id = format!("nb-out-{cell}-{i}");
    let title = format!("Cell {cell} \u{b7} output {}", i + 1);
    match o {
        Output::Stream { name, text } => {
            let text = out::terminal_text(text);
            let lines = text.lines().count();
            let tone = if name == "stderr" {
                theme::danger()
            } else {
                theme::text()
            };
            output::text_block(
                id,
                title,
                format!("{name} \u{b7} {lines} lines"),
                text,
                tone,
            )
        }
        Output::Error {
            ename,
            evalue,
            traceback,
        } => {
            let text = out::terminal_text(&traceback.join("\n"));
            let text = if text.trim().is_empty() {
                format!("{ename}: {evalue}")
            } else {
                text
            };
            output::text_block(
                id,
                title,
                format!("error \u{b7} {ename}"),
                text,
                theme::danger(),
            )
        }
        Output::Data { bundle, .. } => match out::richest(bundle) {
            Some((mime @ ("image/png" | "image/jpeg" | "image/gif" | "image/svg+xml"), data)) => {
                match output::image(cx, mime, data) {
                    Some(image) => output::image_block(id, title, image, 480.),
                    None => output::placeholder(id, &[mime], None),
                }
            }
            Some(("text/markdown", md)) => output::markdown_block(id, md.to_string()),
            Some((mime, text)) => {
                let text = if mime == "text/plain" {
                    out::terminal_text(text)
                } else {
                    text.to_string()
                };
                output::text_block(id, title, mime.to_string(), text, theme::text())
            }
            None => {
                let mimes: Vec<&str> = bundle.iter().map(|(m, _)| m.as_str()).collect();
                let plain = bundle
                    .iter()
                    .find(|(m, _)| m == "text/plain")
                    .map(|(_, v)| v.as_str());
                output::placeholder(id, &mimes, plain)
            }
        },
    }
}
