//! Safe explanations of errors.
//!
//! Arti's own messages may name relays, addresses and folders, so operators
//! only see a text chosen by the kind of the error.

use arti_client::{ErrorKind, HasKind};
use rusthost_plugin::protocol::{CallError, code};

/// The plugin's own state cannot be used.
const STATE: &str = "rusthost-arti.state";

pub fn state(message: impl Into<String>) -> CallError {
    CallError::new(STATE, message)
}

/// Turn an error of Arti into one that can be shown.
pub fn describe(doing: &str, error: &impl HasKind) -> CallError {
    let kind = error.kind();
    let code = if is_local(kind) {
        STATE
    } else {
        code::UNAVAILABLE
    };
    CallError::new(code, format!("{doing}: {}", explain(kind)))
}

pub fn not_started(error: &impl HasKind) -> CallError {
    describe("Tor could not be started", error)
}

/// Whether the cause is on this computer, so that waiting does not help.
pub const fn is_local(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::BadApiUsage
            | ErrorKind::CacheAccessFailed
            | ErrorKind::FeatureDisabled
            | ErrorKind::FsPermissions
            | ErrorKind::Internal
            | ErrorKind::InvalidConfig
            | ErrorKind::KeystoreAccessFailed
            | ErrorKind::KeystoreCorrupted
            | ErrorKind::LocalResourceAlreadyInUse
            | ErrorKind::PersistentStateAccessFailed
            | ErrorKind::PersistentStateCorrupted
            | ErrorKind::SoftwareDeprecated
    )
}

pub const fn explain(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::FsPermissions => {
            "the plugin's state folder, something in it or a folder above it belongs to another \
             account or is open to other accounts; nothing was changed. The account that runs \
             RustHost must own the state folder and be the only one with access to it, and no \
             other account may write to the folders above"
        }
        ErrorKind::KeystoreCorrupted => {
            "the onion identity in the plugin's state folder is damaged; nothing was changed. \
             Restore it from a backup, or remove the plugin and delete its data to get a new address"
        }
        ErrorKind::KeystoreAccessFailed => {
            "the onion identity in the plugin's state folder cannot be read; nothing was changed"
        }
        ErrorKind::PersistentStateCorrupted => {
            "the Tor state in the plugin's state folder is damaged or from another version; \
             nothing was changed"
        }
        ErrorKind::PersistentStateAccessFailed => {
            "the Tor state in the plugin's state folder cannot be read or written"
        }
        ErrorKind::CacheAccessFailed | ErrorKind::CacheCorrupted => {
            "the Tor cache cannot be used; disable the plugin and delete state/cache, \
             which holds no identity"
        }
        ErrorKind::LocalResourceAlreadyInUse => "another process is using the plugin's state",
        ErrorKind::SoftwareDeprecated => {
            "this version is too old for the Tor network; update the plugin"
        }
        ErrorKind::ClockSkew => "the clock of this computer seems to be wrong",
        ErrorKind::LocalNetworkError | ErrorKind::TorAccessFailed => {
            "the Tor network cannot be reached; check the internet connection and the firewall"
        }
        ErrorKind::TorNetworkTimeout => "the Tor network did not answer in time",
        ErrorKind::DirectoryExpired
        | ErrorKind::TorDirectoryError
        | ErrorKind::TorDirectoryUnusable => "no usable Tor directory could be downloaded",
        _ => "an unexpected Tor error",
    }
}
