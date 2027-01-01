use crate::{Error, Invalid, Result, limit};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Algorithm {
    Sha256,
    Blake3,
    Crc32,
}

/// Hash an already authorized, bounded byte buffer.
///
/// # Errors
/// Returns a limit error above 4 MiB.
pub fn digest(algorithm: Algorithm, bytes: &[u8]) -> Result<String> {
    limit(bytes.len() <= 4 * 1024 * 1024)?;
    Ok(match algorithm {
        Algorithm::Sha256 => hex::encode(Sha256::digest(bytes)),
        Algorithm::Blake3 => blake3::hash(bytes).to_hex().to_string(),
        Algorithm::Crc32 => format!("{:08x}", crc32fast::hash(bytes)),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Content {
    Text(String),
    Base64(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hash {
    algorithm: Algorithm,
    input: Content,
}

pub fn hash(Hash { algorithm, input }: Hash) -> Result<Value> {
    let bytes = match input {
        Content::Text(text) => text.into_bytes(),
        Content::Base64(encoded) => BASE64_STANDARD
            .decode(encoded)
            .map_err(|_error| Invalid("invalid base64"))?,
    };
    Ok(json!({"hex":digest(algorithm,&bytes)?}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bytes {
    length: usize,
}

// On wasm32-wasip2 getrandom uses only wasi:random/random. Do not accept
// seeds or use another source when the host cannot provide secure bytes.
pub fn bytes(Bytes { length }: Bytes) -> Result<Value> {
    limit((1..=4096).contains(&length))?;
    let mut bytes = vec![0; length];
    getrandom::fill(&mut bytes).map_err(|_error| Error::EntropyUnavailable)?;
    Ok(json!({"base64":BASE64_STANDARD.encode(bytes)}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Range {
    min: i32,
    max: i32,
}

pub fn integer(Range { min, max }: Range) -> Result<Value> {
    if min > max {
        return Err(Invalid("inverted interval"));
    }
    let span = u64::try_from(i64::from(max) - i64::from(min) + 1)
        .map_err(|_error| Invalid("invalid interval"))?;
    // Discard the incomplete block of residues. Never fall back to a biased draw.
    let threshold = span.wrapping_neg() % span;
    for _ in 0..16 {
        let draw = getrandom::u64().map_err(|_error| Error::EntropyUnavailable)?;
        if draw >= threshold {
            let offset = i64::try_from(draw % span).map_err(|_error| Error::Limit)?;
            return Ok(json!({"value":i64::from(min)+offset}));
        }
    }
    Err(Error::EntropyUnavailable)
}

pub fn uuid(args: &serde_json::Map<String, Value>) -> Result<Value> {
    if !args.is_empty() {
        return Err(Invalid("UUID accepts no arguments"));
    }
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_error| Error::EntropyUnavailable)?;
    Ok(json!({"uuid":uuid::Builder::from_random_bytes(bytes).into_uuid().to_string()}))
}
