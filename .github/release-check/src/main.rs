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
    signature::PublisherKey,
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
        [command, key] if command == "key" => publisher(key).map(|_| Value::Null),
        [command, dir, key] if command == "catalogue" => {
            catalogue(Path::new(dir), &publisher(key)?)
        }
        [command, file, dir] if command == "unsigned" => unpack(file, dir, None),
        [command, file, dir, key] if command == "signed" => {
            unpack(file, dir, Some(&publisher(key)?))
        }
        _ => Err("expected toml, schemas, key, catalogue, unsigned or signed"),
    }
}

fn regular(file: &Path, limit: u64) -> Check<()> {
    let meta = file.symlink_metadata().map_err(|_error| "missing input")?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > limit {
        return Err("invalid input type or size");
    }
    Ok(())
}

fn small_text(file: &Path) -> Check<String> {
    regular(file, 4096)?;
    fs::read_to_string(file).map_err(|_error| "invalid signature or key file")
}

fn publisher(key: &str) -> Check<PublisherKey> {
    let text = small_text(Path::new(key))?;
    let mut lines = text.lines();
    if lines.clone().count() == 2
        && !lines
            .next()
            .is_some_and(|line| line.starts_with("untrusted comment: "))
    {
        return Err("invalid public key header");
    }
    if lines.count() != 1 {
        return Err("expected exactly one public key");
    }
    text.parse().map_err(|_error| "invalid publisher key")
}

fn catalogue(dir: &Path, key: &PublisherKey) -> Check<Value> {
    let file = dir.join(CATALOGUE);
    regular(&file, MAX_CATALOGUE_BYTES)?;
    let bytes = fs::read(file).map_err(|_error| "cannot read catalogue")?;
    let signature = small_text(&dir.join("catalogue.json.minisig"))?;
    let (catalogue, skipped) = Catalogue::verify(&bytes, &signature, key)
        .map_err(|_error| "invalid catalogue or signature")?;
    if !skipped.is_empty() || catalogue.plugins.is_empty() {
        return Err("empty or partially invalid catalogue");
    }
    let mut canonical =
        serde_json::to_vec_pretty(&catalogue).map_err(|_error| "invalid catalogue")?;
    canonical.push(b'\n');
    if bytes != canonical {
        return Err("expected the exact catalogue emitted by rusthost-pack");
    }
    serde_json::to_value(catalogue).map_err(|_error| "invalid catalogue")
}

fn unpack(file: &str, dir: &str, key: Option<&PublisherKey>) -> Check<Value> {
    let file = Path::new(file);
    let limits = ContainerLimits::PLUGIN;
    regular(file, limits.compressed)?;
    let package = PluginPackage::open(file, &limits).map_err(|_error| "invalid package")?;
    if let Some(key) = key {
        package
            .verify_signature(key)
            .map_err(|_error| "invalid package signature")?;
    } else if package.is_signed() {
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
