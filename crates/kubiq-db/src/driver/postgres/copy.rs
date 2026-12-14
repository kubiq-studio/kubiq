//! `COPY … FROM STDIN` and `COPY … TO STDOUT` over the driver protocol
//! (`PgConnection::copy_in_raw`, `copy_out_raw` of `sqlx-postgres` 0.9).
//!
//! Both run on the current session, the import in autocommit, and arm the cancel handle first, so
//! a Stop from the host's job registry reaches the backend with `pg_cancel_backend`.
//!
//! - In: the source is read in [`CHUNK`] pieces, each sent as `CopyData`. A read error or a stop
//!   sends `CopyFail`, so the server rolls the statement back. When the server failed the
//!   statement first (a row it rejected), sqlx's `abort` leaves the server's `ReadyForQuery`
//!   unread, and every later statement would read the reply of the one before. The session is
//!   then closed and the error is [`DbError::Disconnected`]: the next statement opens a new one.
//!   The driver sees a server's failure only at `CopyDone`, so the whole file is sent first.
//! - Out: the statement runs inside `BEGIN READ ONLY` … `COMMIT`, so a view's code cannot write
//!   (an export of a view runs it). Each `CopyData` is written to the sink. A write error or a
//!   stop cancels the statement from a side session (on a thread of its own: the cancel blocks on
//!   a runtime of its own), and the rest of the stream is read and dropped until the server's error
//!   ends it. The cancel goes out only while the copy still runs, so it does not hit the next
//!   statement on the backend. The transaction then rolls back, and the session is ready for the
//!   next statement.

use std::io::{ErrorKind, Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use futures_util::StreamExt;
use sqlx_core::raw_sql::raw_sql;
use sqlx_postgres::{PgConnection, PgCopyIn};

use super::{OPEN_TRANSACTION, Postgres, begin_read_only, err, message, open_transaction};
use crate::conn::DbKind;
use crate::driver::{CancelHandle as _, log_statement};
use crate::model::{DbError, Result};
use crate::pg::copy::CopyOutcome;

/// The bytes read from the file per `CopyData` message.
const CHUNK: usize = 256 * 1024;

/// Send `CopyFail`. `Err` is the session out of step with the server: the caller closes it.
async fn abort(copy: PgCopyIn<&mut PgConnection>, why: &str) -> std::result::Result<(), DbError> {
    copy.abort(why).await.map_err(|e| {
        DbError::Disconnected(format!(
            "the import stopped after the server failed it, so its session was closed: {}",
            message(&e)
        ))
    })
}

pub(super) fn copy_in(
    pg: &mut Postgres,
    sql: &str,
    source: &mut dyn Read,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<CopyOutcome> {
    let started = Instant::now();
    let mut broken = false;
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
                        if let Err(lost) = abort(copy, "the file could not be read").await {
                            broken = true;
                            return Err(lost);
                        }
                        return Err(DbError::Query(format!("cannot read the file: {e}")));
                    }
                };
                copy.send(&buf[..n]).await.map_err(err)?;
                bytes += n as u64;
                if !progress(bytes) {
                    if let Err(lost) = abort(copy, "stopped by the user").await {
                        broken = true;
                        return Err(lost);
                    }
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
    if broken {
        pg.sessions.remove(&pg.current);
        pg.pids.remove(&pg.current);
    }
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
    // Cleared before `copy_out` returns: a late cancel then goes nowhere.
    let running = Arc::new(AtomicBool::new(true));
    let conn_ro = pg.cfg.read_only;
    let result = (|| {
        pg.arm_cancel()?;
        let (rt, conn) = pg.sess(None)?;
        // a read-only transaction: a view's code runs here, and must not write
        if open_transaction(rt, conn, conn_ro)? {
            return Err(DbError::ReadOnly(OPEN_TRANSACTION.into()));
        }
        begin_read_only(rt, conn, None)?;
        let outcome = rt.block_on(async {
            let mut stream = conn.copy_out_raw(sql).await.map_err(err)?;
            let mut bytes = 0u64;
            // Why the copy stopped early: a write error, or the user. The stream is drained.
            let mut stopped: Option<DbError> = None;
            let stop = |why: DbError, stopped: &mut Option<DbError>| {
                if stopped.is_none() {
                    *stopped = Some(why);
                    let cancel = cancel.clone();
                    let running = running.clone();
                    let _ = std::thread::Builder::new()
                        .name("kubiq-db-copy-cancel".into())
                        .spawn(move || {
                            let still = || running.load(Ordering::SeqCst);
                            if let Err(e) = cancel.cancel_if(&still) {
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
                    stop(
                        DbError::Query(format!("cannot write the file: {e}")),
                        &mut stopped,
                    );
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
        });
        let end = if outcome.is_ok() {
            "COMMIT"
        } else {
            "ROLLBACK"
        };
        let ended = rt.block_on(raw_sql(end).execute(&mut *conn));
        let outcome = outcome?;
        ended.map_err(err)?;
        Ok(outcome)
    })();
    running.store(false, Ordering::SeqCst);
    log_statement(DbKind::Postgres, "copy out", sql, false, started, result)
}
