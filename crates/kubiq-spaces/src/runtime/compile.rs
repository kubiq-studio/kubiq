//! The compile of script files in QuickJS, without a run.
//!
//! QuickJS refuses a few things that oxc takes, such as a regular expression that it cannot read. Its
//! compiler is as little trusted as its interpreter, so this runs in a locked worker as each space
//! does ([`crate::worker`]), and never in the host. No module runs, and an import leads to an empty
//! module.

use std::io::Read;
use std::time::{Duration, Instant};

use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::{Context, Ctx, Module, Runtime};

use super::{Boot, Port, STACK_BYTES, cut, loader};
use crate::process::{Life, Link, WorkerMode};
use crate::wire::{self, OTHER_BUILD, ToHost, ToWorker};
use crate::worker::lock;

/// The heap of the compiler.
const MEMORY_MB: u64 = 256;
/// All files together have this long.
const LIMIT: Duration = Duration::from_secs(20);
const TEXT_CAP: usize = 1 << 10;
const FRAME_CAP: usize = 16 << 10;

// ── in the worker ───────────────────────────────────────────────────────

struct Empty;

impl Resolver for Empty {
    fn resolve<'js>(
        &mut self,
        _: &Ctx<'js>,
        _: &str,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        // Never the name of the file that compiles now.
        Ok(format!("import:{name}"))
    }
}

impl Loader for Empty {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js>> {
        Module::declare(ctx.clone(), name, "")
    }
}

/// Answer each `ToWorker::Compile` until the host closes the pipe.
pub(crate) fn serve(port: &Port, inbox: &flume::Receiver<ToWorker>) -> Result<(), String> {
    for frame in inbox.iter() {
        if let ToWorker::Compile { name, source } = frame {
            let (text, line, col) = refusal(&name, source)?.unwrap_or_default();
            let (line, col) = (line as u64, col as u64);
            port.post(&ToHost::Compiled { text, line, col });
            port.flush();
        }
    }
    Ok(())
}

/// Why QuickJS does not take this file, with the place in the source.
fn refusal(name: &str, source: String) -> Result<Option<(String, u32, u32)>, String> {
    // The host has the errors of oxc already.
    let Ok(loaded) = loader::build(name, source) else {
        return Ok(None);
    };
    let fail = |e: rquickjs::Error| format!("Cannot start QuickJS: {e}");
    // A runtime for each file, so that no file changes what the next one meets.
    let runtime = Runtime::new().map_err(fail)?;
    runtime.set_memory_limit((MEMORY_MB as usize) << 20);
    runtime.set_max_stack_size(STACK_BYTES);
    runtime.set_loader(Empty, Empty);
    let context = Context::full(&runtime).map_err(fail)?;
    Ok(context.with(|ctx| {
        let why = Module::declare(ctx.clone(), name, loaded.code).err()?;
        if !why.is_exception() {
            return Some((why.to_string(), 0, 0));
        }
        let thrown = ctx.catch();
        let error = thrown.as_exception();
        let text = error.and_then(|e| e.message()).unwrap_or_default();
        let stack = error.and_then(|e| e.stack()).unwrap_or_default();
        let (line, col) = match place_in(&stack) {
            Some((line, col)) => loaded.map.lookup(line, col),
            None => (0, 0),
        };
        let text = match text.is_empty() {
            true => "a syntax error".into(),
            false => text,
        };
        Some((text, line, col))
    }))
}

/// The line and the column at the end of the first line of a stack: `at name:12:4`.
fn place_in(stack: &str) -> Option<(u32, u32)> {
    let first = stack.lines().next()?.trim().trim_end_matches(')');
    let mut parts = first.rsplit(':');
    let (last, before) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok());
    Some(match before {
        Some(line) => (line, last),
        None => (last, 1),
    })
}

// ── in the host ─────────────────────────────────────────────────────────

/// What the engine does not take: the number of the file, the place, and why.
pub type Refused = (usize, u32, u32, String);

/// Compile these files, each with its name and its source, in one worker. The error says why nothing
/// is known about the files.
pub fn check(mode: &WorkerMode, files: &[(String, String)]) -> Result<Vec<Refused>, String> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let end = Instant::now() + LIMIT;
    let boot = Boot {
        memory_mb: MEMORY_MB,
        lock: mode.locks(),
        wire: wire::VERSION,
        compile: true,
        ..Boot::default()
    };
    let init = ToWorker::Init {
        boot: serde_json::to_string(&boot).map_err(|e| e.to_string())?,
        modules: Vec::new(),
        files: Vec::new(),
    };
    let link = mode.connect();
    let link = link.map_err(|e| format!("The process of the compiler did not start: {e}"))?;
    let Link {
        mut reader,
        mut writer,
        mut life,
    } = link;
    let mut frames = vec![init.encode()];
    frames.extend(files.iter().map(|(name, source)| {
        let (name, source) = (name.clone(), source.clone());
        ToWorker::Compile { name, source }.encode()
    }));
    // The pipe stays open until the answers are there, because its end is the end of the worker.
    let (close, open) = flume::bounded::<()>(0);
    let threads = std::thread::Builder::new()
        .name("spaces-to-compiler".into())
        .spawn(move || {
            for frame in frames {
                if wire::write(&mut writer, &frame).is_err() {
                    return;
                }
            }
            let _ = open.recv();
        });
    let (to, answers) = flume::unbounded();
    let threads = threads.and_then(|_| {
        std::thread::Builder::new()
            .name("spaces-from-compiler".into())
            .spawn(move || {
                while let Some(frame) = read(&mut reader) {
                    if to.send(frame).is_err() {
                        break;
                    }
                }
            })
    });
    let result = match threads {
        Ok(_) => heard(&boot, files, &answers, end, &mut *life),
        Err(e) => Err(format!("The host cannot start a thread: {e}")),
    };
    life.kill();
    drop(close);
    result
}

fn read(reader: &mut Box<dyn Read + Send>) -> Option<ToHost> {
    let body = wire::read(reader, FRAME_CAP).ok()?;
    ToHost::decode(&body).ok()
}

/// The worker is not trusted, so an answer is a short text and a place, and nothing more.
fn heard(
    boot: &Boot,
    files: &[(String, String)],
    answers: &flume::Receiver<ToHost>,
    end: Instant,
    life: &mut dyn Life,
) -> Result<Vec<Refused>, String> {
    match answers.recv_deadline(end) {
        Ok(ToHost::Hello { version, .. }) if version != wire::VERSION => {
            return Err(OTHER_BUILD.into());
        }
        Ok(ToHost::Hello { lock, .. }) => {
            if let Some(missing) = boot.lock.then(|| lock::missing(&lock)).flatten() {
                return Err(missing);
            }
        }
        Ok(ToHost::Fatal { reason }) => return Err(plain(&reason)),
        Ok(_) => return Err(OTHER_BUILD.into()),
        Err(_) => {
            let how = life.ended().map(|how| format!(": {how}"));
            return Err(format!(
                "The process of the compiler did not start{}.",
                how.unwrap_or_default()
            ));
        }
    }
    let mut out = Vec::new();
    for (i, (_, source)) in files.iter().enumerate() {
        match answers.recv_deadline(end) {
            Ok(ToHost::Compiled { text, .. }) if text.is_empty() => {}
            Ok(ToHost::Compiled { text, line, col }) => {
                let lines = source.lines().count() as u64;
                let (line, col) = match line <= lines && col <= source.len() as u64 {
                    true => (line as u32, col as u32),
                    false => (0, 0),
                };
                out.push((i, line, col, plain(&text)));
            }
            Ok(ToHost::Fatal { reason }) => return Err(plain(&reason)),
            Ok(_) => return Err(OTHER_BUILD.into()),
            // A runtime that loads this file ends in the same way.
            Err(flume::RecvTimeoutError::Disconnected) => {
                let how = life.ended().unwrap_or_else(|| "no reason".into());
                let text = format!("The process of the compiler ended at this file: {how}");
                out.push((i, 0, 0, plain(&text)));
                break;
            }
            Err(flume::RecvTimeoutError::Timeout) => {
                return Err(format!(
                    "The files did not compile in {} s.",
                    LIMIT.as_secs()
                ));
            }
        }
    }
    Ok(out)
}

fn plain(text: &str) -> String {
    cut(text, TEXT_CAP).replace(crate::manifest::hidden, " ")
}
