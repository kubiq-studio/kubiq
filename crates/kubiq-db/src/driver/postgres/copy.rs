//! `COPY … FROM STDIN` and `COPY … TO STDOUT` over the driver protocol
//! (`PgConnection::copy_in_raw`, `copy_out_raw` of `sqlx-postgres` 0.9).
//!
//! Both run on the current session, in autocommit, and arm the cancel handle first, so a Stop
//! from the host's job registry reaches the backend with `pg_cancel_backend`.
//!
//! - In: the source is read in [`CHUNK`] pieces, each sent as `CopyData`. A read error or a stop
//!   sends `CopyFail`, so the server rolls the statement back and the session stays usable.
//! - Out: each `CopyData` is written to the sink. A write error or a stop cancels the statement
//!   from a side session (on a thread of its own: the cancel blocks on a runtime of its own), and
//!   the rest of the stream is read and dropped until the server's error ends it. The session is
//!   then ready for the next statement.

use std::io::{ErrorKind, Read, Write};
use std::time::Instant;

use futures_util::StreamExt;

use super::{Postgres, err};
use crate::conn::DbKind;
use crate::driver::{CancelHandle as _, log_statement};
use crate::model::{DbError, Result};
use crate::pg::copy::CopyOutcome;

/// The bytes read from the file per `CopyData` message.
const CHUNK: usize = 256 * 1024;

pub(super) fn copy_in(
    pg: &mut Postgres,
    sql: &str,
    source: &mut dyn Read,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<CopyOutcome> {
    let started = Instant::now();
    let result = (|| {
        pg.arm_cancel()?;
        let (rt, conn) = pg.sess(None)?;
        rt.block_on(async {
            let mut copy = conn.copy_in_raw(sql).await.map_err(err)?;
            let mut buf = vec![0u8; CHUNK];
            let mut bytes = 0u64;
            loop {
                let n = match source.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) => {
                        let _ = copy.abort("the file could not be read").await;
                        return Err(DbError::Query(format!("cannot read the file: {e}")));
                    }
                };
                copy.send(&buf[..n]).await.map_err(err)?;
                bytes += n as u64;
                if !progress(bytes) {
                    let _ = copy.abort("stopped by the user").await;
                    return Err(DbError::Cancelled);
                }
            }
            let rows = copy.finish().await.map_err(err)?;
            Ok(CopyOutcome {
                bytes,
                rows: Some(rows),
            })
        })
    })();
    log_statement(DbKind::Postgres, "copy in", sql, false, started, result)
}

pub(super) fn copy_out(
    pg: &mut Postgres,
    sql: &str,
    sink: &mut dyn Write,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<CopyOutcome> {
    let started = Instant::now();
    let cancel = pg.cancel.clone();
    let result = (|| {
        pg.arm_cancel()?;
        let (rt, conn) = pg.sess(None)?;
        rt.block_on(async {
            let mut stream = conn.copy_out_raw(sql).await.map_err(err)?;
            let mut bytes = 0u64;
            // Why the copy stopped early: a write error, or the user. The stream is drained.
            let mut stopped: Option<DbError> = None;
            let stop = |why: DbError, stopped: &mut Option<DbError>| {
                if stopped.is_none() {
                    *stopped = Some(why);
                    let cancel = cancel.clone();
                    let _ = std::thread::Builder::new()
                        .name("kubiq-db-copy-cancel".into())
                        .spawn(move || {
                            if let Err(e) = cancel.cancel() {
                                tracing::warn!("a COPY cancel failed: {e}");
                            }
                        });
                }
            };
            while let Some(chunk) = stream.next().await {
                let chunk = match chunk {
                    Ok(chunk) => chunk,
                    // The cancel this side sent ends the stream: report why it was sent.
                    Err(e) => return Err(stopped.take().unwrap_or_else(|| err(e))),
                };
                if stopped.is_some() {
                    continue;
                }
                if let Err(e) = sink.write_all(&chunk) {
                    stop(DbError::Query(format!("cannot write the file: {e}")), &mut stopped);
                    continue;
                }
                bytes += chunk.len() as u64;
                if !progress(bytes) {
                    stop(DbError::Cancelled, &mut stopped);
                }
            }
            if let Some(why) = stopped {
                return Err(why);
            }
            sink.flush()
                .map_err(|e| DbError::Query(format!("cannot write the file: {e}")))?;
            Ok(CopyOutcome { bytes, rows: None })
        })
    })();
    log_statement(DbKind::Postgres, "copy out", sql, false, started, result)
}
