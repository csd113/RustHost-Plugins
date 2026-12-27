//! Read-only release checks using the same package reader as the installer.
//! Never print parser errors, paths or other content supplied by an archive.

use std::{
    env, fs,
    io::{self, Read},
    path::Path,
    process::ExitCode,
};

use rusthost_package::{
    MAX_MANIFEST_BYTES,
    catalogue::{CATALOGUE, Catalogue, MAX_CATALOGUE_BYTES},
    container::ContainerLimits,
    manifest::PluginManifest,
    plugin::PluginPackage,
};
use serde_json::{Value, json};

type Check<T> = Result<T, &'static str>;

fn main() -> ExitCode {
    let Ok(args) = env::args_os()
        .skip(1)
        .map(std::ffi::OsString::into_string)
        .collect::<Result<Vec<_>, _>>()
    else {
        eprintln!("release-check: expected UTF-8 arguments");
        return ExitCode::FAILURE;
    };
    match check(&args) {
        Ok(result) => {
            println!("{result}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("release-check: {message}");
            ExitCode::FAILURE
        }
    }
}

fn check(args: &[String]) -> Check<Value> {
    match args {
        [command] if command == "toml" => {
            let input = io::read_to_string(io::stdin().take(8 * 1024 * 1024 + 1))
                .map_err(|_error| "cannot read metadata")?;
            if input.len() > 8 * 1024 * 1024 {
                return Err("metadata too large");
            }
            let table = toml::from_str::<toml::Table>(&input).map_err(|_error| "invalid TOML")?;
            serde_json::to_value(table).map_err(|_error| "unsupported TOML")
        }
        [command, file] if command == "schemas" => {
            let path = Path::new(file);
            regular(path, MAX_MANIFEST_BYTES)?;
            let text = fs::read_to_string(path).map_err(|_error| "cannot read manifest")?;
            let source =
                PluginManifest::parse_source(&text).map_err(|_error| "invalid source manifest")?;
            Ok(json!(
                source
                    .schema_files()
                    .into_iter()
                    .map(|(name, _settings)| name)
                    .collect::<Vec<_>>()
            ))
        }
        [command, dir] if command == "catalogue" => catalogue(Path::new(dir)),
        [command, file, dir] if command == "package" => unpack(file, dir),
        _ => Err("expected toml, schemas, catalogue or package"),
    }
}

fn regular(file: &Path, limit: u64) -> Check<()> {
    let meta = file.symlink_metadata().map_err(|_error| "missing input")?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > limit {
        return Err("invalid input type or size");
    }
    Ok(())
}

fn catalogue(dir: &Path) -> Check<Value> {
    let file = dir.join(CATALOGUE);
    regular(&file, MAX_CATALOGUE_BYTES)?;
    let bytes = fs::read(file).map_err(|_error| "cannot read catalogue")?;
    let (catalogue, skipped) = Catalogue::parse(&bytes).map_err(|_error| "invalid catalogue")?;
    if !skipped.is_empty() || catalogue.plugins.is_empty() {
        return Err("empty or partially invalid catalogue");
    }
    serde_json::to_value(catalogue).map_err(|_error| "invalid catalogue")
}

fn unpack(file: &str, dir: &str) -> Check<Value> {
    let file = Path::new(file);
    let limits = ContainerLimits::PLUGIN;
    regular(file, limits.compressed)?;
    let package = PluginPackage::open(file, &limits).map_err(|_error| "invalid package")?;
    if package.is_signed() {
        return Err("expected an unsigned build");
    }
    package
        .unpack(Path::new(dir))
        .map_err(|_error| "cannot unpack verified content")?;
    let manifest = &package.manifest;
    Ok(json!({
        "digest": package.digest(), "id": manifest.id, "version": manifest.version,
        "target": manifest.target, "name": manifest.name, "summary": manifest.description,
        "protocol": manifest.protocol, "host": manifest.host, "plugins": manifest.plugins,
    }))
}
