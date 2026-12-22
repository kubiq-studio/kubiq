//! What the canvas agent does to its page: the tools of `kubiq-canvas-page`.
//!
//! Each change starts from the revision that the user sees, and makes a new one. An error is for the
//! agent to correct in the same turn.

use std::collections::BTreeMap;
use std::sync::mpsc;
use std::time::Duration;

use kubiq_proto::canvas::{
    CanvasDoc, CanvasEvent, CommentEntry, ENTRY_FILE, FILES_BYTES_MAX, LOOK_TIMEOUT_SECS, Looked,
    Pack, Snapshot,
};
use serde_json::Value;

use super::runs::Seat;
use super::store::{Stored, check, check_data, page_path};
use super::{Canvases, NO_CANVAS, clip, comment_mut, line, message, prompt, room};
use crate::mcp::AgentFacts;
use crate::shelf::Files;

/// A change of the files, as the tool read it.
#[derive(Default)]
pub struct Write {
    pub files: BTreeMap<String, String>,
    pub template: Option<String>,
    pub remove: Vec<String>,
    pub packs: Option<Vec<Pack>>,
    pub note: String,
    pub status: Option<String>,
}

/// A replacement in one file.
pub struct Patch {
    pub file: String,
    pub old: String,
    pub new: String,
    pub all: bool,
    pub note: String,
    pub status: Option<String>,
}

/// What a look answers.
pub struct Seen {
    pub text: String,
    /// A PNG in base64.
    pub picture: Option<String>,
}

fn set_status(stored: &mut Stored, status: Option<String>) -> bool {
    let Some(status) = status.map(|it| line(&it, 200)) else {
        return false;
    };
    let new = stored.record.status != status;
    stored.record.status = status;
    new
}

impl Canvases {
    /// The canvas, for a call of its agent. The turn has to be the one that made the call.
    fn mine(&self, files: &Files, seat: &Seat) -> Result<Stored, String> {
        self.still(seat)?;
        self.load(files, &seat.at)
            .filter(|stored| !stored.closed())
            .ok_or_else(|| NO_CANVAS.to_string())
    }

    fn current(&self, files: &Files, stored: &Stored) -> Option<CanvasDoc> {
        let record = &stored.record;
        self.inner
            .store
            .doc(&files.agent, &record.id, record.current)
    }

    /// `canvas_write`.
    pub fn write(&self, key: &str, write: Write) -> Result<String, String> {
        let seat = self.seat(key)?;
        let files = self.files(seat.at.agent);
        let stored = self.mine(&files, &seat)?;
        let mut doc = self.current(&files, &stored).unwrap_or_else(|| CanvasDoc {
            packs: stored.record.packs.clone(),
            ..Default::default()
        });
        if let Some(name) = &write.template {
            let html = prompt::template(name)
                .ok_or_else(|| format!("`template`: use one of {}", prompt::template_names()))?;
            doc.files.insert(ENTRY_FILE.to_string(), html.to_string());
        }
        for path in &write.remove {
            if doc.files.remove(path).is_none() {
                return Err(format!(
                    "`remove`: the page has no file \"{}\"",
                    clip(path, 120)
                ));
            }
        }
        doc.files.extend(write.files);
        if let Some(packs) = write.packs {
            doc.packs = packs;
        }
        self.commit(&files, &seat, stored, doc, &write.note, write.status)
    }

    /// `canvas_patch`.
    pub fn patch(&self, key: &str, patch: Patch) -> Result<String, String> {
        let seat = self.seat(key)?;
        let files = self.files(seat.at.agent);
        let stored = self.mine(&files, &seat)?;
        let mut doc = self
            .current(&files, &stored)
            .ok_or("there is no page yet. Use canvas_write.")?;
        let text = doc.files.get_mut(&patch.file).ok_or_else(|| {
            format!(
                "`file`: the page has no file \"{}\"",
                clip(&patch.file, 120)
            )
        })?;
        if patch.old.is_empty() {
            return Err("`old` is empty".to_string());
        }
        let count = text.matches(&patch.old).count();
        match count {
            0 => {
                return Err(
                    "`old` is not in the file. Read the file with canvas_look and `file`."
                        .to_string(),
                );
            }
            1 => {}
            _ if patch.all => {}
            _ => {
                return Err(format!(
                    "`old` is in the file {count} times. Give more of the text around it, or set \
                     `all`."
                ));
            }
        }
        // Many short matches and a long `new` make a text that does not fit in memory.
        let size = count
            .checked_mul(patch.new.len())
            .and_then(|new| new.checked_add(text.len() - count * patch.old.len()));
        if size.is_none_or(|size| size > FILES_BYTES_MAX) {
            return Err(format!(
                "the file is too large after this change. The files of a page have {} KB at most.",
                FILES_BYTES_MAX / 1024
            ));
        }
        *text = text.replace(&patch.old, &patch.new);
        self.commit(&files, &seat, stored, doc, &patch.note, patch.status)
    }

    /// Make a revision of `doc`.
    fn commit(
        &self,
        files: &Files,
        seat: &Seat,
        mut stored: Stored,
        mut doc: CanvasDoc,
        note: &str,
        status: Option<String>,
    ) -> Result<String, String> {
        doc.packs.retain(|pack| *pack != Pack::Core);
        doc.packs.sort();
        doc.packs.dedup();
        check(&doc)?;
        let new_status = set_status(&mut stored, status);
        if self.current(files, &stored).as_ref() == Some(&doc) {
            if new_status {
                self.save(files, &seat.at, &mut stored)?;
            }
            return Ok(format!(
                "nothing changed: the page is still revision {}",
                doc.revision
            ));
        }
        let mut answer = String::new();
        if stored.agent_revision != stored.record.current {
            answer = format!(
                "The user went back to revision {}, so this change starts from it. ",
                stored.record.current
            );
        }
        let now = crate::coordinator::now_ms();
        let dropped = self
            .inner
            .store
            .add(&files.agent, &mut stored, &mut doc, now, line(note, 120))
            .map_err(|error| format!("Kubiq could not write the page: {error}"))?;
        self.save(files, &seat.at, &mut stored)?;
        self.inner
            .store
            .drop_docs(&files.agent, &seat.at.id, &dropped);
        let paths: Vec<&str> = doc.files.keys().map(String::as_str).collect();
        answer.push_str(&format!(
            "The page is at revision {}. Its files: {}. Use canvas_look to check it.",
            doc.revision,
            paths.join(", ")
        ));
        self.say_open(&seat.at, || CanvasEvent::Doc(Box::new(doc)));
        Ok(answer)
    }

    /// `canvas_data`.
    pub fn data(&self, key: &str, data: Value, status: Option<String>) -> Result<String, String> {
        check_data(&data)?;
        let seat = self.seat(key)?;
        let files = self.files(seat.at.agent);
        let mut stored = self.mine(&files, &seat)?;
        let mut doc = self
            .current(&files, &stored)
            .ok_or("there is no page yet. Use canvas_write first.")?;
        doc.data = data;
        self.inner
            .store
            .save_doc(&files.agent, &seat.at.id, &doc)
            .map_err(|error| format!("Kubiq could not write the data: {error}"))?;
        // Also without a new status: this finds a conversation that was deleted.
        set_status(&mut stored, status);
        self.save(&files, &seat.at, &mut stored)?;
        let revision = doc.revision;
        self.say_open(&seat.at, || CanvasEvent::Data {
            revision,
            data: doc.data,
        });
        Ok(format!("The page of revision {revision} has the new data."))
    }

    /// `canvas_reply`.
    pub fn reply(
        &self,
        key: &str,
        number: u64,
        text: &str,
        resolve: bool,
    ) -> Result<String, String> {
        let text = message(text)?;
        let seat = self.seat(key)?;
        let files = self.files(seat.at.agent);
        let mut stored = self.mine(&files, &seat)?;
        let comment = comment_mut(&mut stored, number)?;
        room(comment)?;
        comment.thread.push(CommentEntry {
            from_agent: true,
            text: text.to_string(),
            at: crate::coordinator::now_ms(),
        });
        comment.resolved |= resolve;
        self.save(&files, &seat.at, &mut stored)?;
        self.say_open(&seat.at, || CanvasEvent::Comments(stored.comments));
        Ok(format!("The user sees your answer to comment {number}."))
    }

    /// `canvas_look` with `file`.
    pub fn read(&self, key: &str, file: &str) -> Result<String, String> {
        page_path(file)?;
        let seat = self.seat(key)?;
        let files = self.files(seat.at.agent);
        let stored = self.mine(&files, &seat)?;
        let doc = self
            .current(&files, &stored)
            .ok_or("there is no page yet. Use canvas_write.")?;
        doc.files
            .get(file)
            .cloned()
            .ok_or_else(|| format!("the page has no file \"{file}\""))
    }

    /// `canvas_look`: ask the window that shows the page. A canvas that nobody sees is no error.
    pub fn look(&self, key: &str, facts: &AgentFacts) -> Result<Seen, String> {
        let seat = self.seat(key)?;
        let (answer, waiting) = mpsc::channel();
        let look = {
            let mut state = self.lock();
            if !state.watching.contains(&seat.at) {
                return Ok(Seen {
                    text: "No window shows the canvas now, so there is no picture and nothing \
                           checked the page. The user can open it later. Read your code again, and \
                           end your turn if it is right."
                        .to_string(),
                    picture: None,
                });
            }
            state.last_look += 1;
            let look = state.last_look;
            state.looks.insert(look, (seat.at.clone(), answer));
            look
        };
        self.say(&seat.at, CanvasEvent::Look { look });
        let answered = waiting.recv_timeout(Duration::from_secs(LOOK_TIMEOUT_SECS));
        self.lock().looks.remove(&look);
        self.still(&seat)?;
        let looked = match answered {
            Ok(Ok(looked)) => looked,
            Ok(Err(reason)) => {
                return Err(format!(
                    "the window could not look at the page: {}",
                    line(&reason, 400)
                ));
            }
            Err(_) => {
                return Err(
                    "the window did not answer in time. The page can be too slow, or in an endless \
                     loop."
                        .to_string(),
                );
            }
        };
        Ok(self.seen(&seat, looked, facts))
    }

    fn seen(&self, seat: &Seat, looked: Looked, facts: &AgentFacts) -> Seen {
        let mut text = format!("This is revision {} on the screen.", looked.revision);
        let picture = match looked.snapshot {
            None => {
                text.push_str(
                    " There is no picture, because the page does not draw itself as an SVG or a \
                     canvas element. kubiq.snapshot gives it one.",
                );
                None
            }
            Some(Snapshot::Png(png)) => match png_size(&png) {
                Some((width, height)) => {
                    text.push_str(&format!(" The picture is {width}x{height}."));
                    Some(png)
                }
                None => {
                    text.push_str(" The page sent a picture that is not a PNG.");
                    None
                }
            },
            Some(Snapshot::Svg(svg)) => {
                // A window is found by the conversation it shows.
                let facts = AgentFacts {
                    key: seat.at.agent.to_string(),
                    ..facts.clone()
                };
                let words = svg_text(&svg);
                let drawn = self
                    .inner
                    .window
                    .draw_svg(&self.inner.figures, &facts, "Canvas", svg);
                match drawn {
                    Ok((_, Some(png))) if png_size(&png).is_some() => Some(png),
                    Ok(_) => {
                        text.push_str(&format!(" No window drew the picture. {words}"));
                        None
                    }
                    Err(reason) => {
                        text.push_str(&format!(
                            " Kubiq could not draw the picture: {}. {words}",
                            line(&reason, 400)
                        ));
                        None
                    }
                }
            }
        };
        for (name, lines) in [
            ("script errors", looked.errors),
            ("findings", looked.findings),
        ] {
            match lines.is_empty() {
                true => text.push_str(&format!("\n\nNo {name}.")),
                false => text.push_str(&format!(
                    "\n\n{} {name}. The lines are {}:\n{}",
                    lines.len(),
                    prompt::DATA,
                    prompt::data(&lines.join("\n"))
                )),
            }
        }
        Seen { text, picture }
    }
}

/// The words in an SVG, for a look that has no picture.
fn svg_text(svg: &str) -> String {
    let mut words = String::new();
    let mut tag = false;
    for c in svg.chars() {
        match c {
            '<' => tag = true,
            '>' => {
                tag = false;
                words.push(' ');
            }
            _ if !tag => words.push(c),
            _ => {}
        }
        if words.len() > 8000 {
            break;
        }
    }
    let words = line(&words, 2000);
    match words.is_empty() {
        true => format!("It is an SVG of {} bytes without text.", svg.len()),
        false => format!(
            "It is an SVG of {} bytes. The words in it are {}:\n{}",
            svg.len(),
            prompt::DATA,
            prompt::data(&words)
        ),
    }
}

/// The size of a PNG in base64, read from its first chunk. `None` for anything else, and for a
/// picture that is too large to show a model.
fn png_size(base64: &str) -> Option<(u32, u32)> {
    const SIDE_MAX: u32 = 8192;
    let value = |byte: u8| match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let body = base64.trim_end_matches('=');
    if !base64.len().is_multiple_of(4) || base64.len() - body.len() > 2 {
        return None;
    }
    if !body.bytes().all(|byte| value(byte).is_some()) {
        return None;
    }
    let mut head = Vec::new();
    for four in body.as_bytes().get(..32)?.chunks(4) {
        let bits = four.iter().fold(0u32, |bits, byte| {
            bits << 6 | u32::from(value(*byte).unwrap_or(0))
        });
        head.extend_from_slice(&bits.to_be_bytes()[1..]);
    }
    if head[..8] != *b"\x89PNG\r\n\x1a\n" || head[12..16] != *b"IHDR" {
        return None;
    }
    let side = |at: usize| {
        let side = u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
        (1..=SIDE_MAX).contains(&side).then_some(side)
    };
    Some((side(16)?, side(20)?))
}

#[cfg(test)]
pub(super) const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_png_is_a_picture() {
        assert_eq!(png_size(PNG), Some((1, 1)));
        for wrong in [
            "",
            "iVBORw0KGgo=",
            &PNG[1..],
            &PNG.replace('A', " "),
            "R0lGODlhAQABAAAAACw=",
        ] {
            assert_eq!(png_size(wrong), None, "{wrong}");
        }
    }
}
