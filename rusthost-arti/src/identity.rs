//! Keeps the onion address stable.
//!
//! Arti creates a new identity whenever it finds none, which would silently
//! change the address after a lost or half-restored key. Only an empty state
//! directory permits generation. A separate record detects a changed key.

use std::{
    fs,
    io::{self, Read as _, Write as _},
    path::Path,
};

use arti_client::{TorClient, TorClientConfig};
use rusthost_plugin::protocol::CallError;
use safelog::DisplayRedacted as _;
use serde::{Deserialize, Serialize};
use tor_hsservice::{HsId, OnionService, OnionServiceConfig};
use tor_keymgr::KeystoreSelector;
use tor_rtcompat::PreferredRuntime;

use crate::failure;

const RECORD: &str = "identity.json";
const FORMAT: u32 = 1;
/// The compact format-1 record is about 100 bytes.
const MAX_RECORD_BYTES: u64 = 4096;

#[derive(Deserialize)]
struct Header {
    format: u32,
}

#[derive(Serialize, Deserialize)]
struct Record {
    format: u32,
    onion_address: String,
}

/// Open the inactive service and establish its address before connecting.
///
/// # Errors
/// Refuses incomplete or mismatched state without generating replacement keys.
pub fn open(
    folder: &Path,
    tor: &TorClientConfig,
    onion: OnionServiceConfig,
) -> Result<(OnionService, String), CallError> {
    // Even an inert Arti client creates the keystore. Inspect the plugin's
    // dedicated state directory first, including interrupted writes and cache.
    if !state_directory(folder) {
        return Err(failure::state(
            "the plugin's state folder must be an accessible directory without redirection",
        ));
    }
    let fresh = fs::read_dir(folder)
        .and_then(|mut entries| entries.next().transpose())
        .map_err(|_error| failure::state("the plugin's state folder cannot be read"))?
        .is_none();
    let recorded = read_record(folder)?;
    if !fresh && !has_native_key(folder, onion.nickname().as_ref()) {
        return Err(missing_identity());
    }
    let service = TorClient::<PreferredRuntime>::create_onion_service(tor, onion)
        .map_err(|error| failure::describe("The plugin's state could not be opened", &error))?;
    let found = service.onion_address();
    if let Some(recorded) = recorded {
        check(found, &recorded)?;
        return Ok((service, recorded));
    }
    let identity = match found {
        Some(identity) => identity,
        // Asking Arti to generate a missing key can also remove old service keys.
        None if fresh => service
            .generate_identity_key(KeystoreSelector::Primary)
            .map_err(|error| failure::describe("The onion identity could not be opened", &error))?,
        None => return Err(missing_identity()),
    };
    let address = address(identity);
    write_record(folder, &address)
        .map_err(|_error| failure::state("the onion address could not be saved. Check the state folder and retry with the original key"))?;
    Ok((service, address))
}

fn state_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|entry| entry.is_dir() && !is_link(&entry))
}

// Arti 0.49 can report an address from a standalone public key. This plugin
// only creates native keypairs. Check the layout before Arti can create
// directories or follow a restored link. Arti still validates the key itself.
fn has_native_key(folder: &Path, nickname: &str) -> bool {
    let mut store = folder.to_path_buf();
    for component in ["arti", "keystore", "hss", nickname] {
        store.push(component);
        if !state_directory(&store) {
            return false;
        }
    }
    let key = store.join("ks_hs_id.ed25519_expanded_private");
    let public = store.join("kp_hs_id.ed25519_public");
    fs::symlink_metadata(key).is_ok_and(|entry| entry.is_file() && !is_link(&entry))
        && matches!(fs::symlink_metadata(public), Err(error) if error.kind() == io::ErrorKind::NotFound)
}

fn missing_identity() -> CallError {
    failure::state(
        "the onion identity is missing or cannot be read in existing state; nothing was changed. \
         Restore the plugin's whole state folder from one backup",
    )
}

/// Whether the key that was `found` belongs to the `expected` address. For use
/// before the service runs.
///
/// # Errors
/// Fails if there is no usable key or another one.
pub fn check(found: Option<HsId>, expected: &str) -> Result<(), CallError> {
    match found.map(address) {
        Some(found) if found == expected => Ok(()),
        Some(_) => Err(failure::state(
            "the onion identity is not the one this plugin has published; nothing was changed. \
             Restore the plugin's whole state folder from one backup",
        )),
        None => Err(missing_identity()),
    }
}

/// Like [`check`], for a service that runs. Arti has read the key by itself, and
/// has created one if the old one disappeared after the last check. Such a key
/// stays where it is, and [`open`] refuses it from then on.
///
/// # Errors
/// Fails if there is no usable key or another one.
pub fn check_running(found: Option<HsId>, expected: &str) -> Result<(), CallError> {
    check(found, expected).map_err(|_other_words| {
        failure::state(
            "the onion identity was removed or replaced while the plugin started, so the service \
             was stopped. The record of the address was not changed. Restore the plugin's whole \
             state folder from one backup",
        )
    })
}

fn address(identity: HsId) -> String {
    identity.display_unredacted().to_string()
}

#[cfg(unix)]
fn is_link(metadata: &fs::Metadata) -> bool {
    metadata.is_symlink()
}

#[cfg(windows)]
fn is_link(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn private_record(metadata: &fs::Metadata) -> bool {
    if !metadata.is_file() || is_link(metadata) {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;

        metadata.uid() == rustix::process::geteuid().as_raw()
            && matches!(metadata.mode() & 0o7777, 0o400 | 0o600)
            && metadata.nlink() == 1
    }
    #[cfg(windows)]
    {
        // New files inherit the supervisor's private state directory ACL.
        true
    }
}

#[cfg(unix)]
fn open_record(path: &Path) -> io::Result<fs::File> {
    use rustix::fs::{Mode, OFlags, open};

    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    Ok(open(path, flags, Mode::empty())?.into())
}

#[cfg(windows)]
fn open_record(path: &Path) -> io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt as _;

    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn read_record(folder: &Path) -> Result<Option<String>, CallError> {
    let damaged = || {
        failure::state(
            "the record of the onion address (identity.json) is damaged; nothing was changed. \
             Restore the plugin's state folder from a backup",
        )
    };
    let unsafe_record = || {
        failure::state(
            "identity.json must be a private regular file owned by the RustHost account; nothing was changed",
        )
    };
    let path = folder.join(RECORD);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if !private_record(&metadata) => return Err(unsafe_record()),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_unreadable) => return Err(unsafe_record()),
    }
    let file = open_record(&path).map_err(|_error| unsafe_record())?;
    let metadata = file.metadata().map_err(|_error| unsafe_record())?;
    if !private_record(&metadata) {
        return Err(unsafe_record());
    }
    let mut bytes = Vec::new();
    if metadata.len() > MAX_RECORD_BYTES
        || io::copy(&mut file.take(MAX_RECORD_BYTES + 1), &mut bytes).map_err(|_error| damaged())?
            > MAX_RECORD_BYTES
    {
        return Err(damaged());
    }
    let header: Header = serde_json::from_slice(&bytes).map_err(|_invalid| damaged())?;
    if header.format != FORMAT {
        return Err(failure::state(
            "the plugin's state was written by an incompatible version of the plugin; nothing was \
             changed. Install that version again",
        ));
    }
    let record: Record = serde_json::from_slice(&bytes).map_err(|_invalid| damaged())?;
    Ok(Some(record.onion_address))
}

/// Install only a complete record. Never replace a file that appeared meanwhile.
fn write_record(folder: &Path, address: &str) -> io::Result<()> {
    let record = serde_json::to_vec(&Record {
        format: FORMAT,
        onion_address: address.to_owned(),
    })?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(&record)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(folder.join(RECORD))?;
    #[cfg(unix)]
    fs::File::open(folder)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/identity.rs"]
mod tests;
