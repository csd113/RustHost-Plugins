//! Bounded General operations and the `RustHost` WASI component.

#[cfg(all(target_arch = "wasm32", target_os = "wasi", not(test)))]
mod component;

pub mod archive;
mod data;
mod dates;
mod format;
mod numbers;
mod qr;
mod schema;
mod table;
mod text;

pub use data::{Algorithm, digest};
use serde::Deserialize;
use serde_json::Value;

#[cfg(test)]
mod tests;

const INPUT: usize = 64 * 1024;
const OUTPUT: usize = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    UnknownOperation,
    Invalid(&'static str),
    Limit,
    EntropyUnavailable,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::UnknownOperation => "unknown operation",
            Self::Invalid(message) => message,
            Self::Limit => "operation limit exceeded",
            Self::EntropyUnavailable => "secure host randomness is unavailable",
        })
    }
}

impl std::error::Error for Error {}

type Result<T> = std::result::Result<T, Error>;
use Error::{Invalid, Limit};

const fn limit(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(Limit) }
}

fn parse<'a, T: Deserialize<'a>>(args: &'a str) -> Result<T> {
    serde_json::from_str(args).map_err(|error| match error.classify() {
        serde_json::error::Category::Data => Invalid("incorrect argument fields or types"),
        _ => Invalid("invalid JSON arguments"),
    })
}

/// Evaluate one immediate operation. Takes the same two values as an app's jobs.call.
/// No transport, file access, permission decisions or host registration occur here.
///
/// # Errors
/// Rejects unknown names, invalid arguments, excessive work and unavailable entropy.
pub fn request(operation: &str, args: &str) -> Result<String> {
    limit(args.len() <= INPUT)?;
    // Serde also accepts positional structs. Only named arguments belong here.
    if !args.trim_start().starts_with('{') {
        return Err(Invalid("arguments must be a JSON object"));
    }
    let result: Value = match operation {
        "rusthost-general.validate" => schema::validate(parse(args)?)?,
        "rusthost-general.table-parse" => table::read(parse(args)?)?,
        "rusthost-general.table-write" => table::write(parse(args)?)?,
        "rusthost-general.qr" => qr::generate(parse(args)?)?,
        "rusthost-general.text-count" => text::count(parse(args)?),
        "rusthost-general.text-case" => text::case(parse(args)?),
        "rusthost-general.text-slug" => text::slug(parse(args)?),
        "rusthost-general.text-normalize" => text::normalize(parse(args)?),
        "rusthost-general.text-replace" => text::replace(parse(args)?)?,
        "rusthost-general.text-clean" => text::clean(parse(args)?),
        "rusthost-general.calculate" => numbers::calculate(parse(args)?)?,
        "rusthost-general.convert-unit" => numbers::convert(parse(args)?)?,
        "rusthost-general.statistics" => numbers::statistics(parse(args)?)?,
        "rusthost-general.format-parse" => format::read(parse(args)?)?,
        "rusthost-general.format-write" => format::write(parse(args)?)?,
        "rusthost-general.date-format" => dates::format(parse(args)?)?,
        "rusthost-general.date-difference" => dates::difference(parse(args)?)?,
        "rusthost-general.hash" => data::hash(parse(args)?)?,
        "rusthost-general.random-bytes" => data::bytes(parse(args)?)?,
        "rusthost-general.random-integer" => data::integer(parse(args)?)?,
        "rusthost-general.random-uuid" => data::uuid(&parse(args)?)?,
        _ => return Err(Error::UnknownOperation),
    };
    let output = result.to_string();
    limit(output.len() <= OUTPUT)?;
    Ok(output)
}

fn check_tree(value: &Value) -> Result<()> {
    fn visit(value: &Value, depth: usize, remaining: &mut usize) -> Result<()> {
        limit(depth <= 16 && *remaining > 0)?;
        *remaining -= 1;
        match value {
            Value::Array(items) => items
                .iter()
                .try_for_each(|v| visit(v, depth + 1, remaining)),
            Value::Object(map) => map
                .values()
                .try_for_each(|v| visit(v, depth + 1, remaining)),
            _ => Ok(()),
        }
    }
    visit(value, 0, &mut 8192)
}
