//! The frames between the host and the process of one runtime (the worker).
//!
//! A frame is four bytes of length, one byte of kind and the fields. A text is four bytes of length
//! and UTF-8. The JSON that a script wrote travels as such a text, so nothing encodes it twice.
//! The reader checks the length against [`FRAME_CAP`] before it reads or parses the frame.

use std::io::{self, Read, Write};

use crate::runtime::BYTES_ARGS_CAP;

/// The largest frame: the arguments of one call, and its envelope.
pub const FRAME_CAP: usize = BYTES_ARGS_CAP + (64 << 10);
/// The first frame of the host holds the compiled SDK.
pub const INIT_CAP: usize = 64 << 20;
/// The version of the frames. The host and the worker are one executable, so a difference means
/// that the file changed between the two starts. Both ends say so and stop.
pub const VERSION: u64 = 6;
/// What a person reads when the two ends do not speak the same frames.
pub const OTHER_BUILD: &str = "The process of the space is of another build than the application. Start the application again.";
/// The kind of `ToWorker::Reply` on the pipe.
pub const REPLY: u8 = 7;

/// A frame that is being written. `done` sets the length.
pub struct Out(Vec<u8>);

impl Out {
    pub fn new(kind: u8) -> Out {
        Out(vec![0, 0, 0, 0, kind])
    }
    pub fn u8(mut self, v: u8) -> Out {
        self.0.push(v);
        self
    }
    pub fn u64(mut self, v: u64) -> Out {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    pub fn text(mut self, v: &str) -> Out {
        self.0.extend_from_slice(&(v.len() as u32).to_le_bytes());
        self.0.extend_from_slice(v.as_bytes());
        self
    }
    pub fn opt(self, v: Option<&str>) -> Out {
        match v {
            Some(v) => self.u8(1).text(v),
            None => self.u8(0),
        }
    }
    pub fn words(mut self, v: &[u32]) -> Out {
        self.0.extend_from_slice(&(v.len() as u32).to_le_bytes());
        for w in v {
            self.0.extend_from_slice(&w.to_le_bytes());
        }
        self
    }
    pub fn done(mut self) -> Vec<u8> {
        let n = (self.0.len() - 4) as u32;
        self.0[..4].copy_from_slice(&n.to_le_bytes());
        self.0
    }
}

/// The frame is not what its kind says.
#[derive(Debug)]
pub struct Bad;

/// The body of a frame that is being read.
pub struct In<'a> {
    buf: &'a [u8],
}

impl<'a> In<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Bad> {
        if self.buf.len() < n {
            return Err(Bad);
        }
        let (head, rest) = self.buf.split_at(n);
        self.buf = rest;
        Ok(head)
    }
    pub fn u8(&mut self) -> Result<u8, Bad> {
        Ok(self.take(1)?[0])
    }
    pub fn u32(&mut self) -> Result<u32, Bad> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    pub fn u64(&mut self) -> Result<u64, Bad> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    pub fn text(&mut self) -> Result<String, Bad> {
        let n = self.u32()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| Bad)
    }
    pub fn opt(&mut self) -> Result<Option<String>, Bad> {
        match self.u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.text()?)),
            _ => Err(Bad),
        }
    }
    pub fn words(&mut self) -> Result<Vec<u32>, Bad> {
        let n = self.u32()? as usize;
        let bytes = self.take(n.checked_mul(4).ok_or(Bad)?)?;
        Ok(bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect())
    }
    fn end(&self) -> Result<(), Bad> {
        match self.buf.is_empty() {
            true => Ok(()),
            false => Err(Bad),
        }
    }
}

/// Why a read of a frame ended.
#[derive(Debug)]
pub enum ReadError {
    /// The other end closed between two frames.
    Closed,
    /// The length is over the cap. Nothing of the frame was read.
    TooLarge(usize),
    Io(io::Error),
}

/// Read one frame: its kind and its fields. This blocks until the frame is whole.
pub fn read(reader: &mut impl Read, cap: usize) -> Result<Vec<u8>, ReadError> {
    let mut head = [0u8; 4];
    match reader.read_exact(&mut head) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Err(ReadError::Closed),
        Err(e) => return Err(ReadError::Io(e)),
    }
    let n = u32::from_le_bytes(head) as usize;
    if n == 0 || n > cap {
        return Err(ReadError::TooLarge(n));
    }
    // The memory grows with the bytes that came, not with the length that the frame states.
    let mut body = Vec::with_capacity(n.min(64 << 10));
    match reader.take(n as u64).read_to_end(&mut body) {
        Ok(got) if got == n => Ok(body),
        Ok(_) => Err(ReadError::Closed),
        Err(e) => Err(ReadError::Io(e)),
    }
}

/// One operation on the `state` of an instance.
#[derive(Debug, Clone, PartialEq)]
pub enum StateOp {
    Set(String, String),
    Delete(String),
    Clear,
}

/// A question of the worker that it waits for.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    /// Where an import of a file of the space leads.
    Resolve { base: String, spec: String },
    /// The source of a module of the space.
    Load { name: String },
    HtmlOpen {
        surface: String,
        page: String,
        data: String,
    },
    /// May this NSH surface open? The worker asks before it compiles the view.
    NshMay { surface: String },
    /// Give the view of an NSH surface to the interface. `modules` is JSON, and the first is the view.
    NshOpen {
        surface: String,
        modules: String,
        data: String,
        look: String,
    },
}

/// One compiled module of the SDK: its file name, its code and its position map.
pub type SdkFile = (String, String, Vec<u32>);

/// Host to worker.
#[derive(Debug, Clone, PartialEq)]
pub enum ToWorker {
    /// The first frame. `boot` is JSON, `modules` are public names and their files.
    Init {
        boot: String,
        modules: Vec<(String, String)>,
        files: Vec<SdkFile>,
    },
    /// One message for the dispatch function of the SDK.
    Deliver {
        seq: u64,
        /// A person started it: a press, a key or a command.
        user: bool,
        /// A short name of what the step is for, for the report of the worker.
        label: String,
        kind: String,
        text: String,
    },
    /// The answer of a call. `text` is the value, or the error, as JSON.
    Answer {
        seq: u64,
        id: u64,
        ok: bool,
        text: String,
    },
    Eval {
        seq: u64,
        /// Comes back in [`ToHost::Evaluated`]. 0 when nobody waits for the answer.
        ask: u64,
        source: String,
    },
    Inspect {
        seq: u64,
    },
    /// Run `space.onClose`. The host ends the process after the answer.
    Close {
        seq: u64,
    },
    /// The answer to an [`Ask`].
    Reply {
        ok: bool,
        text: String,
    },
    /// Another runtime of the same instance changed the state.
    State(StateOp),
    /// Send a report. `heap` asks for the counts that walk the heap.
    Report {
        heap: bool,
    },
    /// The host held the process back for this long. It is not the time of a step.
    Paused {
        us: u64,
    },
    /// Compile this script file and do not run it. Only for a worker with `Boot::compile`, which
    /// answers each one with [`ToHost::Compiled`], in the same order.
    Compile {
        name: String,
        source: String,
    },
}

/// Worker to host.
#[derive(Debug, Clone, PartialEq)]
pub enum ToHost {
    /// The worker has locked itself down. `lock` says what holds, `version` is [`VERSION`].
    Hello {
        version: u64,
        lock: String,
    },
    /// A step starts. `seq` is 0 for a step that the worker started: a timer, or jobs that wait.
    Begin {
        seq: u64,
    },
    /// The step has ended, or the request made no step. The numbers are what the worker says.
    End {
        seq: u64,
        took_us: u64,
        memory: u64,
        timers: u64,
    },
    /// The native `send` of the SDK.
    Send {
        kind: String,
        text: String,
    },
    Console {
        level: u8,
        text: String,
        origin: Option<String>,
        stack: Option<String>,
    },
    Call {
        id: u64,
        op: String,
        text: String,
    },
    Kill {
        id: u64,
    },
    State(StateOp),
    HtmlEmit {
        surface: String,
        name: String,
        data: String,
    },
    HtmlAnswer {
        surface: String,
        call: u64,
        ok: bool,
        data: String,
    },
    Ask(Ask),
    /// The entry module has finished, or has failed with `reason`.
    Entry {
        ok: bool,
        reason: String,
    },
    /// The runtime hit a limit and takes no more steps.
    Fatal {
        reason: String,
    },
    Inspected {
        seq: u64,
        text: String,
    },
    /// The answer to `ToWorker::Report`, as JSON.
    Report {
        text: String,
    },
    /// The answer to a `ToWorker::Eval` with an `ask`: the value, or the error.
    Evaluated {
        ask: u64,
        ok: bool,
        text: String,
    },
    /// The answer to `ToWorker::Compile`. The place is one of the source, from 1, and 0 when there is
    /// none. `text` is empty when the engine takes the file.
    Compiled {
        text: String,
        line: u64,
        col: u64,
    },
}

fn state_out(out: Out, op: &StateOp) -> Out {
    match op {
        StateOp::Set(k, v) => out.u8(0).text(k).text(v),
        StateOp::Delete(k) => out.u8(1).text(k),
        StateOp::Clear => out.u8(2),
    }
}

fn state_in(r: &mut In) -> Result<StateOp, Bad> {
    Ok(match r.u8()? {
        0 => StateOp::Set(r.text()?, r.text()?),
        1 => StateOp::Delete(r.text()?),
        2 => StateOp::Clear,
        _ => return Err(Bad),
    })
}

impl ToWorker {
    pub fn encode(&self) -> Vec<u8> {
        match self {
            ToWorker::Init {
                boot,
                modules,
                files,
            } => {
                let mut out = Out::new(1).text(boot).u64(modules.len() as u64);
                for (name, file) in modules {
                    out = out.text(name).text(file);
                }
                out = out.u64(files.len() as u64);
                for (name, code, map) in files {
                    out = out.text(name).text(code).words(map);
                }
                out
            }
            ToWorker::Deliver {
                seq,
                user,
                label,
                kind,
                text,
            } => Out::new(2)
                .u64(*seq)
                .u8(*user as u8)
                .text(label)
                .text(kind)
                .text(text),
            ToWorker::Answer { seq, id, ok, text } => {
                Out::new(3).u64(*seq).u64(*id).u8(*ok as u8).text(text)
            }
            ToWorker::Eval { seq, ask, source } => Out::new(4).u64(*seq).u64(*ask).text(source),
            ToWorker::Inspect { seq } => Out::new(5).u64(*seq),
            ToWorker::Close { seq } => Out::new(6).u64(*seq),
            ToWorker::Reply { ok, text } => Out::new(7).u8(*ok as u8).text(text),
            ToWorker::State(op) => state_out(Out::new(8), op),
            ToWorker::Report { heap } => Out::new(9).u8(*heap as u8),
            ToWorker::Paused { us } => Out::new(10).u64(*us),
            ToWorker::Compile { name, source } => Out::new(11).text(name).text(source),
        }
        .done()
    }

    pub fn decode(body: &[u8]) -> Result<ToWorker, Bad> {
        let mut r = In { buf: body };
        let frame = match r.u8()? {
            1 => {
                let boot = r.text()?;
                let mut modules = Vec::new();
                for _ in 0..r.u64()? {
                    modules.push((r.text()?, r.text()?));
                }
                let mut files = Vec::new();
                for _ in 0..r.u64()? {
                    files.push((r.text()?, r.text()?, r.words()?));
                }
                ToWorker::Init {
                    boot,
                    modules,
                    files,
                }
            }
            2 => ToWorker::Deliver {
                seq: r.u64()?,
                user: r.u8()? != 0,
                label: r.text()?,
                kind: r.text()?,
                text: r.text()?,
            },
            3 => ToWorker::Answer {
                seq: r.u64()?,
                id: r.u64()?,
                ok: r.u8()? != 0,
                text: r.text()?,
            },
            4 => ToWorker::Eval {
                seq: r.u64()?,
                ask: r.u64()?,
                source: r.text()?,
            },
            5 => ToWorker::Inspect { seq: r.u64()? },
            6 => ToWorker::Close { seq: r.u64()? },
            7 => ToWorker::Reply {
                ok: r.u8()? != 0,
                text: r.text()?,
            },
            8 => ToWorker::State(state_in(&mut r)?),
            9 => ToWorker::Report { heap: r.u8()? != 0 },
            10 => ToWorker::Paused { us: r.u64()? },
            11 => ToWorker::Compile {
                name: r.text()?,
                source: r.text()?,
            },
            _ => return Err(Bad),
        };
        r.end()?;
        Ok(frame)
    }
}

impl ToHost {
    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        self.encode_into(&mut bytes);
        bytes
    }

    /// Add the frame to `bytes`. The worker joins the frames of one step into one write.
    pub fn encode_into(&self, bytes: &mut Vec<u8>) {
        let out = match self {
            ToHost::Hello { version, lock } => Out::new(1).u64(*version).text(lock),
            ToHost::Begin { seq } => Out::new(2).u64(*seq),
            ToHost::End {
                seq,
                took_us,
                memory,
                timers,
            } => Out::new(3)
                .u64(*seq)
                .u64(*took_us)
                .u64(*memory)
                .u64(*timers),
            ToHost::Send { kind, text } => Out::new(4).text(kind).text(text),
            ToHost::Console {
                level,
                text,
                origin,
                stack,
            } => Out::new(5)
                .u8(*level)
                .text(text)
                .opt(origin.as_deref())
                .opt(stack.as_deref()),
            ToHost::Call { id, op, text } => Out::new(6).u64(*id).text(op).text(text),
            ToHost::Kill { id } => Out::new(7).u64(*id),
            ToHost::State(op) => state_out(Out::new(8), op),
            ToHost::HtmlEmit {
                surface,
                name,
                data,
            } => Out::new(9).text(surface).text(name).text(data),
            ToHost::HtmlAnswer {
                surface,
                call,
                ok,
                data,
            } => Out::new(10)
                .text(surface)
                .u64(*call)
                .u8(*ok as u8)
                .text(data),
            ToHost::Ask(Ask::Resolve { base, spec }) => Out::new(11).text(base).text(spec),
            ToHost::Ask(Ask::Load { name }) => Out::new(12).text(name),
            ToHost::Ask(Ask::HtmlOpen {
                surface,
                page,
                data,
            }) => Out::new(13).text(surface).text(page).text(data),
            ToHost::Ask(Ask::NshOpen {
                surface,
                modules,
                data,
                look,
            }) => Out::new(19)
                .text(surface)
                .text(modules)
                .text(data)
                .text(look),
            ToHost::Ask(Ask::NshMay { surface }) => Out::new(20).text(surface),
            ToHost::Entry { ok, reason } => Out::new(14).u8(*ok as u8).text(reason),
            ToHost::Fatal { reason } => Out::new(15).text(reason),
            ToHost::Inspected { seq, text } => Out::new(16).u64(*seq).text(text),
            ToHost::Report { text } => Out::new(17).text(text),
            ToHost::Evaluated { ask, ok, text } => Out::new(18).u64(*ask).u8(*ok as u8).text(text),
            ToHost::Compiled { text, line, col } => Out::new(21).text(text).u64(*line).u64(*col),
        };
        bytes.extend_from_slice(&out.done());
    }

    pub fn decode(body: &[u8]) -> Result<ToHost, Bad> {
        let mut r = In { buf: body };
        let frame = match r.u8()? {
            1 => ToHost::Hello {
                version: r.u64()?,
                lock: r.text()?,
            },
            2 => ToHost::Begin { seq: r.u64()? },
            3 => ToHost::End {
                seq: r.u64()?,
                took_us: r.u64()?,
                memory: r.u64()?,
                timers: r.u64()?,
            },
            4 => ToHost::Send {
                kind: r.text()?,
                text: r.text()?,
            },
            5 => ToHost::Console {
                level: r.u8()?,
                text: r.text()?,
                origin: r.opt()?,
                stack: r.opt()?,
            },
            6 => ToHost::Call {
                id: r.u64()?,
                op: r.text()?,
                text: r.text()?,
            },
            7 => ToHost::Kill { id: r.u64()? },
            8 => ToHost::State(state_in(&mut r)?),
            9 => ToHost::HtmlEmit {
                surface: r.text()?,
                name: r.text()?,
                data: r.text()?,
            },
            10 => ToHost::HtmlAnswer {
                surface: r.text()?,
                call: r.u64()?,
                ok: r.u8()? != 0,
                data: r.text()?,
            },
            11 => ToHost::Ask(Ask::Resolve {
                base: r.text()?,
                spec: r.text()?,
            }),
            12 => ToHost::Ask(Ask::Load { name: r.text()? }),
            19 => ToHost::Ask(Ask::NshOpen {
                surface: r.text()?,
                modules: r.text()?,
                data: r.text()?,
                look: r.text()?,
            }),
            20 => ToHost::Ask(Ask::NshMay { surface: r.text()? }),
            13 => ToHost::Ask(Ask::HtmlOpen {
                surface: r.text()?,
                page: r.text()?,
                data: r.text()?,
            }),
            14 => ToHost::Entry {
                ok: r.u8()? != 0,
                reason: r.text()?,
            },
            15 => ToHost::Fatal { reason: r.text()? },
            16 => ToHost::Inspected {
                seq: r.u64()?,
                text: r.text()?,
            },
            17 => ToHost::Report { text: r.text()? },
            18 => ToHost::Evaluated {
                ask: r.u64()?,
                ok: r.u8()? != 0,
                text: r.text()?,
            },
            21 => ToHost::Compiled {
                text: r.text()?,
                line: r.u64()?,
                col: r.u64()?,
            },
            _ => return Err(Bad),
        };
        r.end()?;
        Ok(frame)
    }
}

/// Write whole frames. The bytes are already framed.
pub fn write(writer: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    writer.write_all(bytes)?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_comes_back_as_it_went() {
        let frames = [
            ToHost::Begin { seq: 7 },
            ToHost::Console {
                level: 3,
                text: "é".into(),
                origin: Some("a:1:2".into()),
                stack: None,
            },
            ToHost::State(StateOp::Set("k".into(), "1".into())),
            ToHost::Ask(Ask::Load { name: "x".into() }),
            ToHost::Evaluated {
                ask: 3,
                ok: true,
                text: "42".into(),
            },
            ToHost::Compiled {
                text: "no".into(),
                line: 2,
                col: 3,
            },
        ];
        let mut bytes = Vec::new();
        for f in &frames {
            f.encode_into(&mut bytes);
        }
        let mut reader = &bytes[..];
        for f in &frames {
            let body = read(&mut reader, FRAME_CAP).unwrap();
            assert_eq!(&ToHost::decode(&body).unwrap(), f);
        }
        assert!(matches!(
            read(&mut reader, FRAME_CAP),
            Err(ReadError::Closed)
        ));
        let init = ToWorker::Init {
            boot: "{}".into(),
            modules: vec![("kubiq".into(), "index.ts".into())],
            files: vec![("index.ts".into(), "x".into(), vec![1, 2, 3, 4])],
        };
        assert_eq!(ToWorker::decode(&init.encode()[4..]).unwrap(), init);
    }

    #[test]
    fn a_frame_that_lies_is_refused() {
        // A length over the cap is refused before any byte of the body is read.
        let mut huge = &[0xff, 0xff, 0xff, 0x7f, 1][..];
        assert!(matches!(
            read(&mut huge, FRAME_CAP),
            Err(ReadError::TooLarge(_))
        ));
        // A text that states more bytes than the frame has.
        assert!(ToHost::decode(&[1, 9, 0, 0, 0, b'a']).is_err());
        // Bytes after the last field, an unknown kind, and text that is not UTF-8.
        assert!(ToHost::decode(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_err());
        assert!(ToHost::decode(&[99]).is_err());
        assert!(ToHost::decode(&[1, 1, 0, 0, 0, 0xff]).is_err());
        // A frame that ends early.
        let mut short = &[5, 0, 0, 0, 2, 0][..];
        assert!(matches!(
            read(&mut short, FRAME_CAP),
            Err(ReadError::Closed)
        ));
    }
}
