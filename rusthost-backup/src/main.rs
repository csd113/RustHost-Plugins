//! Backups of sites and applications. The SDK owns framing and dispatch.

mod api;
mod archive;
mod create;
mod database;
mod instance;
mod restore;
mod storage;
mod swap;

use std::io;

use rusthost_plugin::{
    Call, Plugin,
    protocol::{CallError, code},
};

use api::{Archives, Named, NoArgs, Status};
use instance::Instance;

type Result<T> = std::result::Result<T, CallError>;

/// The request cannot be carried out as it is.
fn refuse(message: impl Into<String>) -> CallError {
    CallError::new(code::INVALID_ARGUMENTS, message)
}

/// Something else has to happen first.
fn unavailable(message: impl Into<String>) -> CallError {
    CallError::retryable(code::UNAVAILABLE, message)
}

fn internal(message: impl Into<String>) -> CallError {
    CallError::new(code::INTERNAL, message)
}

/// Errors of the standard library name no path.
fn failed(what: &str) -> impl Fn(io::Error) -> CallError {
    move |error| match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            CallError::new(code::LIMIT_EXCEEDED, format!("{what}: the disk is full"))
        }
        _ => internal(format!("{what}: {error}")),
    }
}

fn main() -> rusthost_plugin::Result<()> {
    Plugin::from_manifest(include_str!("../plugin.toml"))?
        .request("rusthost-backup.status", status)
        .request("rusthost-backup.list", list)
        .request("rusthost-backup.inspect", |call: &Call, args: Named| {
            archive::manifest(&Instance::open(call)?.archive(call, &args.archive)?)
        })
        .job("rusthost-backup.create", |call: &Call, args| {
            create::create(call, &args)
        })
        .job("rusthost-backup.verify", |call: &Call, args: Named| {
            let path = Instance::open(call)?.archive(call, &args.archive)?;
            archive::read(call, &path, "Verifying", &mut |_| Ok(None))
                .map(archive::Contents::verified)
        })
        .job("rusthost-backup.preview", |call: &Call, args| {
            restore::preview(call, &args)
        })
        .job("rusthost-backup.restore", |call: &Call, args| {
            restore::restore(call, &args)
        })
        .job("rusthost-backup.recover", |call: &Call, args| {
            restore::recover(call, &args)
        })
        .run_backup()
}

fn status(call: &Call, _args: NoArgs) -> Result<Status> {
    let at = Instance::open(call)?;
    let deployment = at.deployment();
    Ok(Status {
        running: !at.host.stopped,
        recovery_needed: at.needs_recovery(),
        destination: at.destination(call)?.display().to_string(),
        site: match &deployment {
            Ok(Some(found)) => found.app.as_ref().map_or("awaiting-approval", |_app| "app"),
            Ok(None) => "static",
            Err(_unreadable) => "unavailable",
        },
        app: deployment
            .ok()
            .flatten()
            .and_then(|found| found.app)
            .map(|app| app.id.to_string()),
        app_data: at.stored_apps()?,
    })
}

fn list(call: &Call, _args: NoArgs) -> Result<Archives> {
    archive::list(&Instance::open(call)?.destination(call)?)
}
