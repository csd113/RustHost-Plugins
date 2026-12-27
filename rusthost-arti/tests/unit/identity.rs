//! The onion address must survive everything except its own deletion. These
//! tests use Arti's real key store, and no network.

use std::path::PathBuf;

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
    open(folder, &tor, onion).map(|(_, address)| address)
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

/// Arti can discard short-term keys when asked to generate a new identity.
/// An incomplete restore must never reach that operation.
#[tokio::test]
async fn surviving_state_prevents_a_replacement_identity() -> TestResult {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    let address = open_in(root)?;
    let key = key_file(root);
    let backup = tempfile::tempdir()?;
    let original = backup.path().join("key");
    let leftover = key.with_file_name("descriptor-key");
    fs::write(&leftover, b"retained")?;
    fs::remove_file(root.join(RECORD))?;
    fs::rename(&key, &original)?;

    let Err(error) = open_in(root) else {
        return Err("the plugin replaced a lost identity".into());
    };
    assert!(error.message.contains("Restore"));
    assert!(!error.message.contains(&address));
    assert!(!key.try_exists()? && !root.join(RECORD).try_exists()?);
    assert_eq!(fs::read(&leftover)?, b"retained");

    // Restoring the private key alone is sufficient to recover the address.
    fs::rename(original, &key)?;
    // A separately restored public key would take precedence in Arti. A
    // partial or mixed restore must not create an address record from it.
    let public = key.with_file_name("kp_hs_id.ed25519_public");
    fs::write(&public, b"unexpected")?;
    assert!(open_in(root).is_err());
    assert_eq!(fs::read(&public)?, b"unexpected");
    assert!(!root.join(RECORD).try_exists()?);
    fs::remove_file(public)?;
    assert_eq!(open_in(root)?, address);
    assert_eq!(open_in(root)?, address);
    Ok(())
}

#[tokio::test]
async fn an_interrupted_record_write_never_clobbers_another_file() -> TestResult {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    let address = open_in(root)?;
    let record = root.join(RECORD);
    let interrupted = root.join("identity.json.new");
    fs::remove_file(&record)?;
    fs::write(&interrupted, b"partial")?;
    assert_eq!(open_in(root)?, address);
    assert_eq!(fs::read(interrupted)?, b"partial");

    // The destination might also appear between the read and the commit.
    fs::write(&record, b"unexpected")?;
    assert!(write_record(root, &address).is_err());
    assert_eq!(fs::read(&record)?, b"unexpected");
    assert!(read_record(root).is_err());
    Ok(())
}

#[tokio::test]
async fn an_oversized_or_nonregular_record_is_refused() -> TestResult {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    open_in(root)?;
    let record = root.join(RECORD);
    let mut padded = fs::read(&record)?;
    padded.resize(64 * 1024, b' ');
    fs::write(&record, &padded)?;
    assert!(open_in(root).is_err());
    assert_eq!(fs::read(&record)?, padded);
    fs::remove_file(&record)?;
    fs::create_dir(&record)?;
    assert!(open_in(root).is_err());
    assert!(record.is_dir());
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn only_a_private_single_link_record_is_read() -> TestResult {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    let folder = tempfile::tempdir()?;
    let root = folder.path();
    // A restored state link must not redirect first use into another folder.
    let parent = tempfile::tempdir()?;
    let redirected = parent.path().join("state");
    symlink(root, &redirected)?;
    assert!(open_in(&redirected).is_err());
    assert!(fs::read_dir(root)?.next().is_none());

    open_in(root)?;
    let record = root.join(RECORD);
    let original = fs::read(&record)?;
    assert_eq!(record.metadata()?.permissions().mode() & 0o777, 0o600);
    fs::set_permissions(&record, fs::Permissions::from_mode(0o640))?;
    assert!(open_in(root).is_err());
    fs::set_permissions(&record, fs::Permissions::from_mode(0o600))?;
    let other = root.join("another");
    fs::hard_link(&record, &other)?;
    assert!(open_in(root).is_err());
    fs::remove_file(&record)?;
    symlink(&other, &record)?;
    assert!(open_in(root).is_err());
    assert_eq!(fs::read_link(&record)?, other);
    assert_eq!(fs::read(&other)?, original);

    fs::remove_file(&record)?;
    fs::rename(other, &record)?;
    let store = root.join("arti/keystore");
    let saved = root.join("saved");
    fs::rename(&store, &saved)?;
    symlink(&saved, &store)?;
    assert!(open_in(root).is_err());
    assert_eq!(fs::read_link(&store)?, saved);
    assert_eq!(fs::read(&record)?, original);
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
    let (stored, address) = open(folder.path(), &tor, onion)?;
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
    assert!(open_in(folder.path()).is_err());

    open_in(other.path())?;
    fs::copy(key_file(other.path()), &key)?;
    assert!(check(stored.onion_address(), &address).is_err());

    assert!(fs::read(folder.path().join(RECORD))? == record);
    fs::write(&key, good_key)?;
    check(stored.onion_address(), &address)?;
    assert_eq!(open_in(folder.path())?, address);
    Ok(())
}
