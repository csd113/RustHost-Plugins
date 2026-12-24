//! The compiled program and its package, as `RustHost` uses them. Nothing here
//! needs the network.

use std::{
    collections::BTreeMap,
    error::Error,
    fs,
    io::Read as _,
    path::Path,
    process::{Command, Stdio},
};

use rusthost_package::{
    container::ContainerLimits,
    pack::{PluginBuild, build_plugin},
    plugin::PluginPackage,
};
use rusthost_plugin::{
    framing,
    protocol::{Hello, HostMessage, Identity, PROTOCOL, PluginMessage, ServiceState, StreamAccess},
};
use serde_json::{Map, Value, json};

type TestResult = Result<(), Box<dyn Error>>;

const PROGRAM: &str = env!("CARGO_BIN_EXE_rusthost-arti");
const VERSION: &str = env!("CARGO_PKG_VERSION");

fn target() -> String {
    let system = match std::env::consts::OS {
        "macos" => "apple-darwin",
        "windows" => "pc-windows-msvc",
        _ => "unknown-linux-gnu",
    };
    format!("{}-{system}", std::env::consts::ARCH)
}

/// Catches a manifest, schema or program that `RustHost` would refuse, and a
/// version that was changed in only one of its two places.
#[test]
fn the_package_is_installable_on_this_platform() -> TestResult {
    let out = tempfile::tempdir()?;
    let (path, digest) = build_plugin(&PluginBuild {
        manifest: &Path::new(env!("CARGO_MANIFEST_DIR")).join("plugin.toml"),
        binary: Path::new(PROGRAM),
        target: &target(),
        out: out.path(),
    })?;
    let package = PluginPackage::open(&path, &ContainerLimits::PLUGIN)?;
    assert_eq!(package.digest(), digest);
    assert_eq!(package.manifest.version.to_string(), VERSION);
    Ok(())
}

/// The default settings, read from the schema like `RustHost` does.
fn default_settings() -> Result<Map<String, Value>, Box<dyn Error>> {
    let schema: Value = serde_json::from_str(include_str!("../schemas/settings.json"))?;
    let properties = schema
        .pointer("/properties")
        .and_then(Value::as_object)
        .ok_or("the settings schema has no properties")?;
    Ok(properties
        .iter()
        .filter_map(|(name, schema)| Some((name.clone(), schema.get("default")?.clone())))
        .collect())
}

/// Covers the way from damaged state to the operator: a clear status, an exit
/// that `RustHost` notices, and nothing private in the message or the log.
#[test]
fn incompatible_state_stops_the_program_with_a_clear_status() -> TestResult {
    let state = tempfile::tempdir()?;
    let record = state.path().join("identity.json");
    fs::write(&record, r#"{"format":2}"#)?;
    let state_dir = state.path().to_str().ok_or("not a text path")?;

    let mut child = Command::new(PROGRAM)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().ok_or("no input")?;
    let hello = HostMessage::Hello(Hello {
        protocols: vec![PROTOCOL],
        plugin: Identity {
            id: "rusthost-arti".to_owned(),
            version: VERSION.parse()?,
        },
        state_dir: state_dir.to_owned(),
        limits: Map::from_iter([("worker_threads".to_owned(), json!(1))]),
        settings: default_settings()?,
        secrets: BTreeMap::new(),
        streams: Some(StreamAccess {
            address: "unused".to_owned(),
            tokens: BTreeMap::from([("site-ingress".to_owned(), "secret-token".to_owned())]),
        }),
    });
    std::io::Write::write_all(&mut input, &framing::encode(&hello)?)?;

    let mut output = child.stdout.take().ok_or("no output")?;
    let mut ready = false;
    let mut last = None;
    // Anything but protocol messages on standard output is an error here.
    while let Some(message) = framing::read(&mut output)? {
        match message {
            PluginMessage::Ready(_) => ready = true,
            PluginMessage::Status(status) => last = Some(status),
            _ => return Err("an unexpected message".into()),
        }
    }
    let mut log = String::new();
    child
        .stderr
        .take()
        .ok_or("no log")?
        .read_to_string(&mut log)?;

    assert!(ready);
    let status = last.ok_or("no status")?;
    assert_eq!(status.state, ServiceState::Failed);
    let message = status.message.ok_or("no message")?;
    assert!(message.contains("incompatible version"), "{message}");
    assert!(!child.wait()?.success());
    for text in [&message, &log] {
        assert!(
            !text.contains(state_dir) && !text.contains("secret-token"),
            "{text}"
        );
    }
    assert_eq!(fs::read_to_string(record)?, r#"{"format":2}"#);
    Ok(())
}
