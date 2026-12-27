//! A release must reject partial catalogues even when the reader can skip entries.

use std::{error::Error, fs, process::Command};

use rusthost_package::{FORMAT, catalogue::Catalogue};
use serde_json::json;

type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn partially_readable_catalogues_block_publication() -> TestResult {
    let dir = tempfile::tempdir()?;
    let catalogue = dir.path().join("catalogue.json");
    let check = || {
        Command::new(env!("CARGO_BIN_EXE_release-check"))
            .arg("catalogue")
            .arg(dir.path())
            .output()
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
    fs::write(&catalogue, canonical)?;
    assert!(check()?.status.success());

    contents
        .get_mut("plugins")
        .and_then(serde_json::Value::as_array_mut)
        .ok_or("missing plugin list")?
        .push(json!({"id": "invalid"}));
    let incomplete = serde_json::to_vec(&contents)?;
    fs::write(&catalogue, incomplete)?;
    let refused = check()?;
    assert!(!refused.status.success());
    assert_eq!(
        refused.stderr,
        b"release-check: empty or partially invalid catalogue\n"
    );
    Ok(())
}
