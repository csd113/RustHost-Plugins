//! Keeps the onion address stable.
//!
//! Arti creates a new identity whenever it finds none, which would silently
//! change the address after a lost or half-restored key. A small record of the
//! address, next to Arti's state, tells a new installation from such a loss.

use std::{fs, io, path::Path};

use rusthost_plugin::protocol::CallError;
use safelog::DisplayRedacted as _;
use serde::{Deserialize, Serialize};
use tor_hsservice::{HsId, OnionService};
use tor_keymgr::KeystoreSelector;

use crate::failure;

const RECORD: &str = "identity.json";
const NEW_RECORD: &str = "identity.json.new";
const FORMAT: u32 = 1;

#[derive(Deserialize)]
struct Header {
    format: u32,
}

#[derive(Serialize, Deserialize)]
struct Record {
    format: u32,
    onion_address: String,
}

/// The address of `service`. Creates an identity only if there never was one.
///
/// # Errors
/// Fails without changing anything if the identity is missing, damaged or not
/// the recorded one.
pub fn open(folder: &Path, service: &OnionService) -> Result<String, CallError> {
    if let Some(recorded) = read_record(folder)? {
        return match service.onion_address().map(address) {
            Some(found) if found == recorded => Ok(found),
            Some(_) => Err(failure::state(
                "the onion identity is not the one this plugin has published; nothing was changed. \
                 Restore the plugin's whole state folder from one backup",
            )),
            None => Err(failure::state(
                "the onion identity is missing or cannot be read; nothing was changed. Restore the \
                 plugin's state folder from a backup, or remove the plugin and delete its data to \
                 get a new address",
            )),
        };
    }
    let identity = service
        .generate_identity_key(KeystoreSelector::Primary)
        .map_err(|error| failure::describe("The onion identity could not be opened", &error))?;
    let address = address(identity);
    write_record(folder, &address)
        .map_err(|_error| failure::state("the plugin's state folder cannot be written"))?;
    Ok(address)
}

fn address(identity: HsId) -> String {
    identity.display_unredacted().to_string()
}

fn read_record(folder: &Path) -> Result<Option<String>, CallError> {
    let damaged = || {
        failure::state(
            "the record of the onion address (identity.json) is damaged; nothing was changed. \
             Restore the plugin's state folder from a backup",
        )
    };
    let bytes = match fs::read(folder.join(RECORD)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_unreadable) => return Err(failure::state("the plugin's state cannot be read")),
    };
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

/// Replaces the record in one step, so that a crash cannot leave half of it.
fn write_record(folder: &Path, address: &str) -> io::Result<()> {
    use io::Write as _;

    let record = serde_json::to_vec(&Record {
        format: FORMAT,
        onion_address: address.to_owned(),
    })?;
    let path = folder.join(NEW_RECORD);
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&path)?;
    file.write_all(&record)?;
    file.sync_all()?;
    drop(file);
    fs::rename(path, folder.join(RECORD))
}

#[cfg(test)]
#[path = "../tests/unit/identity.rs"]
mod tests;
