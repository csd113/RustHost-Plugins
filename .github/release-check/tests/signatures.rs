//! The installer may skip a bad catalogue entry. An official release must
//! reject the whole file, even when a valid publisher signed those bytes.

use std::{env, error::Error, fs, path::Path, process::Command};

use minisign::{KeyAlgorithm, KeyPair, SecretKey};
use rusthost_package::{FORMAT, catalogue::Catalogue};
use serde_json::json;

type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn only_complete_authentic_catalogues_are_accepted() -> TestResult {
    let dir = tempfile::tempdir()?;
    let public = dir.path().join("test.pub");
    let secret = tempfile::NamedTempFile::new_in(dir.path())?;
    let password = "synthetic rehearsal";
    let pair = KeyPair::generate_and_write_encrypted_keypair(
        KeyAlgorithm::Ed25519,
        fs::File::create_new(&public)?,
        secret.as_file(),
        Some("disposable test key"),
        Some(password.into()),
    )?;
    let key = SecretKey::from_file(secret.path(), Some(password.into()))?;
    let catalogue = dir.path().join("catalogue.json");
    let signature = dir.path().join("catalogue.json.minisig");
    let check = || {
        Command::new(env!("CARGO_BIN_EXE_release-check"))
            .arg("catalogue")
            .arg(dir.path())
            .arg(&public)
            .output()
    };
    let sign = |bytes: &[u8]| -> TestResult {
        let signed = minisign::sign(
            Some(&pair.pk),
            &key,
            bytes,
            Some("file:catalogue.json"),
            None,
        )?;
        fs::write(&catalogue, bytes)?;
        fs::write(&signature, signed.into_string())?;
        Ok(())
    };
    let mut contents = json!({
        "format": FORMAT, "serial": 1, "generated": "2026-12-25T00:00:00Z",
        "publisher": {"name": "Fixture"},
        "plugins": [{"id": "rusthost-test", "name": "Test", "summary": "Test fixture",
            "releases": [{"version": "0.1.0", "protocol": [1], "artifacts": [{
                "target": "aarch64-apple-darwin", "url": "https://example.invalid/test.rhp",
                "size": 10, "sha256": "1".repeat(64)
            }]}]}]
    });
    let parsed: Catalogue = serde_json::from_value(contents.clone())?;
    let canonical = format!("{}\n", serde_json::to_string_pretty(&parsed)?);
    sign(canonical.as_bytes())?;
    assert!(check()?.status.success());
    fs::write(&catalogue, canonical.replace("Test fixture", "Tampered"))?;
    assert!(!check()?.status.success());

    contents
        .get_mut("plugins")
        .and_then(serde_json::Value::as_array_mut)
        .ok_or("missing plugin list")?
        .push(json!({"id": "invalid"}));
    let incomplete = serde_json::to_vec(&contents)?;
    sign(&incomplete)?;
    let refused = check()?;
    assert!(!refused.status.success());
    assert_eq!(
        refused.stderr,
        b"release-check: empty or partially invalid catalogue\n"
    );

    // The CI policy job also builds the pinned external CLI. Reuse this
    // disposable identity there without printing it or storing it in Git.
    if env::var_os("RUSTHOST_RELEASE_REHEARSAL").is_some() {
        let other = KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519)?;
        let wrong = dir.path().join("other.pub");
        fs::write(&wrong, other.pk.to_box()?.to_bytes())?;
        let status = Command::new("node")
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .arg(".github/scripts/tests/rehearse.mjs")
            .arg(&public)
            .arg(secret.path())
            .arg(wrong)
            .status()?;
        assert!(status.success());
    }
    Ok(())
}
