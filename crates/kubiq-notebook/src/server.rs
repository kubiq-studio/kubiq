//! A Jupyter message as a Jupyter Server's `channels` WebSocket carries it: one JSON object with a
//! `channel` field per text frame, or a binary frame with that JSON first and the buffers after it.
//! Pure: the host owns the connection. Nothing is signed here; the server signs toward the kernel.

use crate::json::{self, Json, Style};
use crate::wire::JupyterMessage;

/// The text frame for `msg` on `channel` (`shell`, `control`, `stdin`).
pub fn to_text(msg: &JupyterMessage, channel: &str) -> String {
    let frame = Json::sorted(vec![
        ("buffers".into(), Json::Arr(Vec::new())),
        ("channel".into(), Json::str(channel)),
        ("content".into(), msg.content.clone()),
        ("header".into(), msg.header.clone()),
        ("metadata".into(), msg.metadata.clone()),
        ("parent_header".into(), msg.parent_header.clone()),
    ]);
    json::write(
        &frame,
        Style {
            indent: None,
            trailing_newline: false,
        },
    )
}

/// The channel and the message of a text frame.
pub fn from_text(text: &str) -> Result<(String, JupyterMessage), String> {
    let frame = json::parse(text).map_err(|e| e.to_string())?;
    let part = |key: &str| match frame.get(key) {
        Some(value @ Json::Obj(_)) => value.clone(),
        _ => Json::Obj(Vec::new()),
    };
    let channel = frame
        .get("channel")
        .and_then(Json::as_str)
        .ok_or("no channel")?;
    Ok((
        channel.to_string(),
        JupyterMessage {
            identities: Vec::new(),
            header: part("header"),
            parent_header: part("parent_header"),
            metadata: part("metadata"),
            content: part("content"),
            buffers: Vec::new(),
        },
    ))
}

/// The same of a binary frame: a count, that many offsets (all big-endian `u32`), the JSON, the
/// buffers.
pub fn from_binary(bytes: &[u8]) -> Result<(String, JupyterMessage), String> {
    let word = |at: usize| -> Option<usize> {
        let word: [u8; 4] = bytes.get(at..at + 4)?.try_into().ok()?;
        Some(u32::from_be_bytes(word) as usize)
    };
    let count = word(0).ok_or("a short frame")?;
    if count == 0 || count >= bytes.len() / 4 {
        return Err("a frame with a wrong count".into());
    }
    let mut offsets: Vec<usize> = (1..=count)
        .map(|n| word(n * 4))
        .collect::<Option<_>>()
        .ok_or("a short frame")?;
    offsets.push(bytes.len());
    let parts: Vec<&[u8]> = offsets
        .windows(2)
        .map(|w| bytes.get(w[0]..w[1]))
        .collect::<Option<_>>()
        .ok_or("a frame with wrong offsets")?;
    let text = std::str::from_utf8(parts[0]).map_err(|_| "a frame that is not UTF-8")?;
    let (channel, mut msg) = from_text(text)?;
    msg.buffers = parts[1..].iter().map(|b| b.to_vec()).collect();
    Ok((channel, msg))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_with_their_channel_and_buffers() {
        let content = Json::sorted(vec![("code".into(), Json::str("1"))]);
        let mut msg = JupyterMessage::new("execute_request", content, "m", "s", "d");
        let text = to_text(&msg, "shell");
        assert_eq!(from_text(&text).unwrap(), ("shell".into(), msg.clone()));

        let mut frame = Vec::new();
        for word in [3, 16, 16 + text.len(), 18 + text.len()] {
            frame.extend((word as u32).to_be_bytes());
        }
        frame.extend(text.as_bytes());
        frame.extend(b"abcde");
        msg.buffers = vec![b"ab".to_vec(), b"cde".to_vec()];
        assert_eq!(from_binary(&frame).unwrap(), ("shell".into(), msg));
        for bad in [&frame[..3], &[0xff; 12], &[0; 12], &frame[..20]] {
            assert!(from_binary(bad).is_err());
        }
    }
}
