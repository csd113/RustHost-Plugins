//! `RustHost` 1.0 guest boundary. The broker checks the closed schemas, caller
//! grants, slot cardinality and media types before invoking this component.
use crate::{Algorithm, Error, INPUT, OUTPUT, archive, digest, parse, request};
use bindings::{
    exports::rusthost::plugin::operations::Guest,
    rusthost::plugin::{
        host,
        types::{Failure, Input},
    },
};
use rusthost_plugin::component as bindings;
use serde::Deserialize;
use serde_json::{Map, Value, json};

struct General;
bindings::export!(General with_types_in bindings);

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        match error {
            Error::Invalid(_) | Error::UnknownOperation => Self::InvalidArguments,
            Error::Limit => Self::LimitExceeded,
            Error::EntropyUnavailable => Self::Unavailable,
        }
    }
}

impl Guest for General {
    fn check() -> Result<(), Failure> {
        Ok(())
    }

    fn run(operation: String, args: String, inputs: Vec<Input>) -> Result<String, Failure> {
        crate::limit(args.len() <= INPUT)?;
        let result = match operation.as_str() {
            "rusthost-general.archive-create" => create(parse(&args)?, &inputs)?,
            "rusthost-general.archive-extract" => extract(parse(&args)?, &inputs)?,
            "rusthost-general.archive-inspect" => {
                if !parse::<Map<String, Value>>(&args)?.is_empty() {
                    return Err(Failure::InvalidArguments);
                }
                let bytes = read_archive(&inputs)?;
                json!({"entries":archive::inspect(&bytes)?})
            }
            "rusthost-general.hash-file" => {
                let HashFile { algorithm } = parse(&args)?;
                let bytes = read_one(&inputs, "source", 4 * 1024 * 1024)?;
                progress("Hashing", 0.5)?;
                json!({"hex":digest(algorithm, &bytes)?})
            }
            _ if inputs.is_empty() => return immediate(&operation, &args),
            _ => return Err(Failure::InvalidArguments),
        };
        progress("Finishing", 1.0)?;
        encode(&result)
    }
}

fn encode(value: &Value) -> Result<String, Failure> {
    let result = value.to_string();
    crate::limit(result.len() <= OUTPUT)?;
    Ok(result)
}

// Only values whose keys or types depend on user data need an inner JSON
// encoding. Both the wire representation and the library payload are bounded.
fn immediate(operation: &str, args: &str) -> Result<String, Failure> {
    let fields: &[&str] = match operation {
        "rusthost-general.validate" => &["schema", "instance"],
        "rusthost-general.table-write" => &["rows"],
        "rusthost-general.format-write" => &["value"],
        "rusthost-general.table-parse" => return wrap(&request(operation, args)?, "rows"),
        "rusthost-general.format-parse" => return wrap(&request(operation, args)?, "value"),
        _ => return Ok(request(operation, args)?),
    };
    let mut object: Map<String, Value> = parse(args)?;
    for &key in fields {
        let Some(Value::String(inner)) = object.remove(&format!("{key}_json")) else {
            return Err(Failure::InvalidArguments);
        };
        if object.insert(key.to_owned(), parse(&inner)?).is_some() {
            return Err(Failure::InvalidArguments);
        }
    }
    Ok(request(operation, &Value::Object(object).to_string())?)
}

fn wrap(result: &str, key: &str) -> Result<String, Failure> {
    let mut object: Map<String, Value> =
        serde_json::from_str(result).map_err(|_error| Failure::Internal)?;
    let inner = object.remove(key).ok_or(Failure::Internal)?;
    object.insert(format!("{key}_json"), Value::String(inner.to_string()));
    encode(&Value::Object(object))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HashFile {
    algorithm: Algorithm,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    names: Vec<String>,
}

fn checkpoint() -> Result<(), Failure> {
    // Cancellation is a broker outcome, not a WIT failure variant. Stop doing
    // work and let the broker discard staged files and report cancellation.
    if host::cancelled() {
        return Err(Failure::Unavailable);
    }
    Ok(())
}

fn progress(stage: &str, fraction: f64) -> Result<(), Failure> {
    checkpoint()?;
    host::progress(stage, Some(fraction));
    Ok(())
}

fn read_one(inputs: &[Input], slot: &str, maximum: u64) -> Result<Vec<u8>, Failure> {
    let [input] = inputs else {
        return Err(Failure::InvalidArguments);
    };
    if input.slot != slot {
        return Err(Failure::InvalidArguments);
    }
    crate::limit(input.size <= maximum)?;
    progress("Reading", 0.0)?;
    Ok(host::read(input.handle))
}

fn read_archive(inputs: &[Input]) -> Result<Vec<u8>, Failure> {
    let bytes = read_one(
        inputs,
        "archive",
        u64::try_from(archive::ZIP).map_err(|_size| Failure::Internal)?,
    )?;
    progress("Checking ZIP", 0.25)?;
    Ok(bytes)
}

fn create(Selection { names }: Selection, inputs: &[Input]) -> Result<Value, Failure> {
    if names.len() != inputs.len() || inputs.iter().any(|input| input.slot != "source") {
        return Err(Failure::InvalidArguments);
    }
    crate::limit(
        (1..=archive::MAX_FILES).contains(&inputs.len())
            && inputs.iter().all(|input| input.size <= archive::FILE)
            && inputs.iter().map(|input| input.size).sum::<u64>() <= archive::TOTAL,
    )?;
    progress("Reading", 0.0)?;
    let mut buffers = Vec::with_capacity(inputs.len());
    for input in inputs {
        checkpoint()?;
        buffers.push(host::read(input.handle));
    }
    let files: Vec<_> = names
        .iter()
        .map(String::as_str)
        .zip(buffers.iter().map(Vec::as_slice))
        .collect();
    progress("Creating ZIP", 0.5)?;
    let bytes = archive::create(&files)?;
    progress("Writing ZIP", 0.9)?;
    host::write(host::open_output("archive", "application/zip"), &bytes);
    Ok(json!({"names":names}))
}

fn extract(Selection { names }: Selection, inputs: &[Input]) -> Result<Value, Failure> {
    crate::limit((1..=archive::MAX_FILES).contains(&names.len()))?;
    let bytes = read_archive(inputs)?;
    let selected: Vec<_> = names.iter().map(String::as_str).collect();
    let files = archive::extract(&bytes, &selected)?;
    progress("Writing selection", 0.75)?;
    for file in files {
        checkpoint()?;
        host::write(host::open_output("file", "application/octet-stream"), &file);
    }
    Ok(json!({"names":names}))
}
