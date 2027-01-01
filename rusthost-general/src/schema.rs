use crate::{Invalid, Result, check_tree, limit};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Validation {
    schema: Value,
    instance: Value,
}

// Only descend at schema positions. User property names are data, not keywords.
fn supported(schema: &Value) -> Result<()> {
    let invalid = Invalid("invalid or unsupported JSON Schema");
    if schema.is_boolean() {
        return Ok(());
    }
    for (key, value) in schema.as_object().ok_or(invalid)? {
        match key.as_str() {
            "type" | "enum" | "const" | "minimum" | "maximum" | "exclusiveMinimum"
            | "exclusiveMaximum" | "minLength" | "maxLength" | "minItems" | "maxItems"
            | "minProperties" | "maxProperties" | "required" => (),
            "properties" => {
                for sub in value.as_object().ok_or(invalid)?.values() {
                    supported(sub)?;
                }
            }
            "additionalProperties" | "items" => supported(value)?,
            _ => return Err(invalid),
        }
    }
    Ok(())
}

pub fn validate(Validation { schema, instance }: Validation) -> Result<Value> {
    check_tree(&schema)?;
    check_tree(&instance)?;
    limit(schema.to_string().len() <= 8192)?;
    supported(&schema)?;
    let validator =
        jsonschema::draft202012::new(&schema).map_err(|_error| Invalid("invalid JSON Schema"))?;
    let mut failures = validator.iter_errors(&instance);
    let errors: Vec<_> = failures
        .by_ref()
        .take(16)
        .map(|error| {
            json!({
                "path":error.instance_path().as_str(),
                "schema_path":error.schema_path().as_str(),
                "keyword":error.kind().keyword(),
                "message":error.masked().to_string(),
            })
        })
        .collect();
    Ok(json!({"valid":errors.is_empty(),"errors":errors,"truncated":failures.next().is_some()}))
}
