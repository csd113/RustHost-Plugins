//! Exercise the native package builder and installer together.

use std::{error::Error, path::Path};

use rusthost_package::{
    container::ContainerLimits,
    pack::{PluginBuild, build_plugin},
    plugin::PluginPackage,
};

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
