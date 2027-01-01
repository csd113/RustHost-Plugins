use crate::{Error, Invalid, Result, limit};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Format {
    Yaml,
    Toml,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parse {
    format: Format,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Write {
    format: Format,
    value: Value,
}

const INCOMPATIBLE: Error = Invalid("invalid or incompatible format");

fn check_toml(value: &toml::Value, depth: usize) -> Result<()> {
    limit(depth <= 16)?;
    match value {
        toml::Value::Datetime(_) => Err(INCOMPATIBLE),
        toml::Value::Float(n) if !n.is_finite() => Err(INCOMPATIBLE),
        toml::Value::Table(map) => map.values().try_for_each(|v| check_toml(v, depth + 1)),
        toml::Value::Array(items) => items.iter().try_for_each(|v| check_toml(v, depth + 1)),
        _ => Ok(()),
    }
}

fn decode(format: Format, text: &str) -> Result<Value> {
    match format {
        Format::Toml => {
            let value: toml::Value = toml::from_str(text).map_err(|_error| INCOMPATIBLE)?;
            check_toml(&value, 0)?;
            serde_json::to_value(value).map_err(|_error| INCOMPATIBLE)
        }
        Format::Yaml => {
            let options = serde_saphyr::options! {
                budget:serde_saphyr::budget!{
                    max_depth:16,max_nodes:8192,max_aliases:0,max_anchors:0,max_documents:1,
                    max_total_scalar_bytes:crate::INPUT,
                },
                merge_keys:serde_saphyr::MergeKeyPolicy::Error,
                duplicate_keys:serde_saphyr::DuplicateKeyPolicy::Error,
                reject_unsupported_tags:true,
                non_finite_float_policy:serde_saphyr::NonFiniteFloatPolicy::RejectAlways,
            };
            serde_saphyr::from_str_with_options(text, options).map_err(|_error| INCOMPATIBLE)
        }
    }
}

pub fn read(Parse { format, text }: Parse) -> Result<Value> {
    let value = decode(format, &text)?;
    crate::check_tree(&value)?;
    Ok(json!({"value":value}))
}

pub fn write(Write { format, value }: Write) -> Result<Value> {
    crate::check_tree(&value)?;
    let text = match format {
        Format::Toml => toml::to_string(&value).map_err(|_error| INCOMPATIBLE)?,
        Format::Yaml => serde_saphyr::to_string(&value).map_err(|_error| INCOMPATIBLE)?,
    };
    limit(text.len() <= crate::INPUT)?;
    // Catch lossy coercion, including omitted TOML nulls and ambiguous YAML scalars.
    if decode(format, &text)? != value {
        return Err(INCOMPATIBLE);
    }
    Ok(json!({"text":text}))
}
