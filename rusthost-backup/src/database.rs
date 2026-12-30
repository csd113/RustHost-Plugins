//! Copies of application databases.

use std::{path::Path, sync::mpsc, thread, time::Duration};

use rusqlite::{
    Connection, OpenFlags,
    backup::{Backup, StepResult},
};
use rusthost_plugin::{
    Call,
    protocol::{CallError, code},
};

use crate::{Result, refuse, unavailable};

/// Pages copied between two looks at a cancellation: 4 MiB at the usual size.
const STEP: i32 = 1024;

fn unusable(error: &rusqlite::Error) -> CallError {
    use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked, DiskFull};
    match error.sqlite_error_code() {
        Some(DiskFull) => CallError::new(code::LIMIT_EXCEEDED, "the disk is full"),
        Some(DatabaseBusy | DatabaseLocked) => {
            unavailable("the application's database is busy; try again")
        }
        // The text of other errors can name the file.
        found => refuse(format!(
            "the application's database cannot be read{}",
            found.map_or_else(String::new, |code| format!(" ({code:?})"))
        )),
    }
}

fn open(path: &Path) -> rusqlite::Result<Connection> {
    // The write-ahead log of a running application needs write access.
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    Connection::open_with_flags(path, flags)
}

/// Copy a database as it is at one moment, while others may write to it.
pub fn snapshot(call: &Call, live: &Path, to: &Path) -> Result<()> {
    let source = open(live).map_err(|error| unusable(&error))?;
    // The open transaction keeps every step at the same moment.
    source
        .execute_batch("PRAGMA query_only = ON; BEGIN; SELECT count(*) FROM sqlite_schema;")
        .map_err(|error| unusable(&error))?;
    drop(crate::storage::private_file(to).map_err(crate::failed("The database copy"))?);
    let mut target = open(to).map_err(|error| unusable(&error))?;
    let backup = Backup::new(&source, &mut target).map_err(|error| unusable(&error))?;
    loop {
        call.check_cancelled()?;
        match backup.step(STEP).map_err(|error| unusable(&error))? {
            StepResult::Done => return Ok(()),
            StepResult::More => {
                let at = backup.progress();
                let left = f64::from(at.remaining) / f64::from(at.pagecount.max(1));
                call.progress("Copying the database", Some(1.0 - left));
            }
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Check a private copy, and report every upload that it knows.
pub fn check(
    call: &Call,
    path: &Path,
    upload: &mut dyn FnMut(&str, u64) -> Result<()>,
) -> Result<()> {
    call.check_cancelled()?;
    let database = open(path).map_err(|error| unusable(&error))?;
    // quick_check can scan the entire database before returning its first row.
    // The SDK call is borrowed, so it cannot live in a 'static SQLite hook.
    let interrupt = database.get_interrupt_handle();
    let result = thread::scope(|scope| {
        let (done, wait) = mpsc::channel::<()>();
        thread::Builder::new()
            .spawn_scoped(scope, move || {
                while wait.recv_timeout(Duration::from_millis(50))
                    == Err(mpsc::RecvTimeoutError::Timeout)
                {
                    if call.is_cancelled() {
                        interrupt.interrupt();
                    }
                }
            })
            .map_err(crate::failed("Cannot monitor database cancellation"))?;
        let result = inspect(&database, call, upload);
        drop(done);
        result
    });
    // Keep the host's cancellation or timeout error when SQLite interrupts a query.
    call.check_cancelled()?;
    result
}

fn inspect(
    database: &Connection,
    call: &Call,
    upload: &mut dyn FnMut(&str, u64) -> Result<()>,
) -> Result<()> {
    // It may come from an archive, whose schema must not call anything.
    database
        .execute_batch("PRAGMA trusted_schema = OFF;")
        .map_err(|error| unusable(&error))?;
    let found: String = database
        .query_row("PRAGMA quick_check(1)", [], |row| row.get(0))
        .map_err(|error| unusable(&error))?;
    if found != "ok" {
        return Err(refuse("the application's database is damaged"));
    }
    let mut query = database
        .prepare("SELECT id, size FROM _rusthost_files WHERE deleted = 0 ORDER BY id")
        .map_err(|error| unusable(&error))?;
    let mut rows = query.query([]).map_err(|error| unusable(&error))?;
    while let Some(row) = rows.next().map_err(|error| unusable(&error))? {
        call.check_cancelled()?;
        let (id, size) = (
            row.get::<_, String>(0).map_err(|error| unusable(&error))?,
            row.get::<_, i64>(1).map_err(|error| unusable(&error))?,
        );
        let size = u64::try_from(size).ok().filter(|_| is_upload(&id));
        upload(
            &id,
            size.ok_or_else(|| refuse("the application's database is damaged"))?,
        )?;
    }
    Ok(())
}

/// The name of a stored file.
pub fn is_upload(name: &str) -> bool {
    name.strip_prefix("f_").is_some_and(|digits| {
        digits.len() == 32
            && digits
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// The current time in UTC, such as `2026-01-31T08:05:09Z`.
pub fn now() -> Result<String> {
    Connection::open_in_memory()
        .and_then(|sqlite| {
            sqlite.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%SZ')", [], |row| {
                row.get(0)
            })
        })
        .map_err(|error| unusable(&error))
}

/// The same time in a form for file names.
pub fn stamp(time: &str) -> String {
    time.chars().filter(|c| !matches!(c, '-' | ':')).collect()
}
