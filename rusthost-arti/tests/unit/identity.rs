//! The onion address must survive everything except its own deletion. These
//! tests use Arti's real key store, and no network.

use std::path::PathBuf;

use arti_client::TorClient;

use super::*;
use crate::{onion::configure, settings::Settings};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const SETTINGS: Settings = Settings {
    max_connections: 1,
    max_connections_per_circuit: 1,
    max_circuits: 1,
    first_byte_timeout_secs: 60,
    idle_timeout_secs: 60,
};

/// Open the identity like a newly started plugin. Arti insists on a runtime.
fn open_in(folder: &Path) -> Result<String, CallError> {
    let (tor, onion) = configure(folder, &SETTINGS)?;
    let service = TorClient::builder()
        .config(tor.clone())
        .create_inert()
        .and_then(|client| client.create_onion_service(&tor, onion))
        .map_err(|error| failure::describe("state", &error))?;
    open(folder, &service)
}

fn key_file(folder: &Path) -> PathBuf {
    folder.join("arti/keystore/hss/rusthost/ks_hs_id.ed25519_expanded_private")
}

#[tokio::test]
async fn an_identity_is_created_once() -> TestResult {
    let folder = tempfile::tempdir()?;
    let address = open_in(folder.path())?;
    let key = fs::read(key_file(folder.path()))?;
    assert_eq!(address.find(".onion"), Some(56));

    assert_eq!(open_in(folder.path())?, address);
    // As after a crash between creating the key and recording its address.
    fs::remove_file(folder.path().join(RECORD))?;
    assert_eq!(open_in(folder.path())?, address);
    assert!(fs::read(key_file(folder.path()))? == key);
    Ok(())
}

#[tokio::test]
async fn unusable_state_is_refused_and_left_alone() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (key, record) = (key_file(folder.path()), folder.path().join(RECORD));
    open_in(folder.path())?;
    let (good_key, good_record) = (fs::read(&key)?, fs::read(&record)?);
    let half = good_key.get(..good_key.len() / 2).unwrap_or_default();

    // Which file changes to what. `None` deletes it.
    let cases: [(&Path, Option<&[u8]>); 5] = [
        (&key, None),
        (&key, Some(half)),
        (&record, Some(b"{")),
        (&record, Some(br#"{"format":2,"address":"new"}"#)),
        (&record, Some(br#"{"format":1,"onion_address":"x.onion"}"#)),
    ];
    for (path, content) in cases {
        match content {
            Some(content) => fs::write(path, content)?,
            None => fs::remove_file(path)?,
        }
        let Err(error) = open_in(folder.path()) else {
            return Err(format!("{content:?} was accepted").into());
        };
        assert!(error.message.contains("nothing was changed"), "{error}");
        assert!(!error.message.contains(".onion"), "{error}");
        assert_eq!(fs::read(path).ok().as_deref(), content);
        fs::write(&key, &good_key)?;
        fs::write(&record, &good_record)?;
    }
    open_in(folder.path())?;

    // A damaged key is not replaced even if nothing recorded its address.
    fs::remove_file(&record)?;
    fs::write(&key, half)?;
    assert!(open_in(folder.path()).is_err());
    assert!(fs::read(&key)? == half);
    assert!(!record.exists());
    Ok(())
}

/// Connecting to Tor can take hours, so the key is read again before and after
/// Arti launches with it.
#[tokio::test]
async fn a_key_that_changed_after_the_start_is_noticed() -> TestResult {
    let (folder, other) = (tempfile::tempdir()?, tempfile::tempdir()?);
    let (tor, onion) = configure(folder.path(), &SETTINGS)?;
    let stored = TorClient::<tor_rtcompat::PreferredRuntime>::create_onion_service(&tor, onion)?;
    let address = open(folder.path(), &stored)?;
    check(stored.onion_address(), &address)?;
    let key = key_file(folder.path());
    let (good_key, record) = (fs::read(&key)?, fs::read(folder.path().join(RECORD))?);

    fs::remove_file(&key)?;
    assert!(check(stored.onion_address(), &address).is_err());
    // As Arti does when it launches without a key.
    stored.generate_identity_key(KeystoreSelector::Primary)?;
    let Err(error) = check_running(stored.onion_address(), &address) else {
        return Err("Arti's new key was accepted".into());
    };
    assert!(error.message.contains("service was stopped"), "{error}");
    assert!(!error.message.contains(".onion"), "{error}");
    assert!(open(folder.path(), &stored).is_err());

    open_in(other.path())?;
    fs::copy(key_file(other.path()), &key)?;
    assert!(check(stored.onion_address(), &address).is_err());

    assert!(fs::read(folder.path().join(RECORD))? == record);
    fs::write(&key, good_key)?;
    check(stored.onion_address(), &address)?;
    assert_eq!(open(folder.path(), &stored)?, address);
    Ok(())
}
