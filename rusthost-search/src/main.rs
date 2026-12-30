//! Full-text search for applications. Every call opens the caller's own index,
//! so nothing is shared between applications and nothing stays in memory.

mod api;
mod index;
mod query;
mod search;
mod store;
mod update;

use rusthost_plugin::{
    Plugin,
    protocol::{CallError, code},
};
use tantivy::{
    TantivyError,
    directory::error::{LockError, OpenReadError},
};

type Result<T> = std::result::Result<T, CallError>;

/// The application has not added any document yet, or dropped the index.
const INDEX_MISSING: &str = "rusthost-search.index-missing";
/// The index has to be dropped and filled again.
const INDEX_UNUSABLE: &str = "rusthost-search.index-unusable";

fn invalid(message: impl Into<String>) -> CallError {
    CallError::new(code::INVALID_ARGUMENTS, message)
}

fn limit(message: impl Into<String>) -> CallError {
    CallError::new(code::LIMIT_EXCEEDED, message)
}

/// The cause goes to the plugin's log, because it can contain a path.
fn storage(error: &dyn std::fmt::Display) -> CallError {
    eprintln!("Search storage failed: {error}");
    CallError::new(code::INTERNAL, "the search index could not be accessed")
}

fn unusable() -> CallError {
    CallError::new(
        INDEX_UNUSABLE,
        "the index is damaged or from another version; drop it and add its documents again",
    )
}

fn engine(error: TantivyError) -> CallError {
    match error {
        TantivyError::DataCorruption(_)
        | TantivyError::IncompatibleIndex(_)
        | TantivyError::OpenReadError(
            OpenReadError::FileDoesNotExist(_) | OpenReadError::IncompatibleIndex(_),
        )
        | TantivyError::SchemaError(_) => unusable(),
        TantivyError::LockFailure(LockError::LockBusy, _) => {
            CallError::retryable(code::UNAVAILABLE, "the index is being updated")
        }
        error => storage(&error),
    }
}

fn main() -> rusthost_plugin::Result<()> {
    Plugin::from_manifest(include_str!("../plugin.toml"))?
        .job("rusthost-search.update", update::update)
        .job("rusthost-search.drop", |call, args| {
            update::drop_index(call, &args)
        })
        .request("rusthost-search.search", |call, args| {
            search::search(call, &args)
        })
        .run()
}
