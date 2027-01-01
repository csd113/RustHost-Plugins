//! Document previews, text and PDF files for applications. The program is
//! started twice: `RustHost` starts the plugin, which starts one worker for
//! each job. Only the worker reads documents.

mod api;
mod compose;
mod markdown;
mod pdf;
mod pdf_markdown;
mod text;
mod worker;

use std::alloc::System;

use cap::Cap;
use rusthost_plugin::{
    Plugin,
    protocol::{CallError, code},
};

type Result<T> = std::result::Result<T, CallError>;

/// Unlimited in the plugin itself. A worker sets the operator's limit before it
/// opens a document, so that no decoder can use more.
#[global_allocator]
static MEMORY: Cap<System> = Cap::new(System, usize::MAX);

fn invalid(message: impl Into<String>) -> CallError {
    CallError::new(code::INVALID_ARGUMENTS, message)
}

fn unsupported(message: impl Into<String>) -> CallError {
    CallError::new(code::UNSUPPORTED_INPUT, message)
}

fn limit(message: impl Into<String>) -> CallError {
    CallError::new(code::LIMIT_EXCEEDED, message)
}

/// The cause goes to the plugin's log.
fn internal(message: &str, cause: &dyn std::fmt::Display) -> CallError {
    eprintln!("Documents: {message}: {cause}");
    CallError::new(code::INTERNAL, message)
}

fn main() -> rusthost_plugin::Result<()> {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == worker::FLAG)
    {
        return Ok(worker::main()?);
    }
    let mut plugin = Plugin::from_manifest(include_str!("../plugin.toml"))?;
    for operation in worker::OPERATIONS {
        plugin = plugin.job(operation, move |call, args| {
            worker::run(call, operation, args)
        });
    }
    plugin.run()
}
