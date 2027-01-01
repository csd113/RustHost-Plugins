use crate::{Invalid, OUTPUT, Result, limit};
use serde::Deserialize;
use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Text {
    text: String,
}

pub fn count(Text { text }: Text) -> Value {
    json!({"characters":text.chars().count(),"words":text.split_whitespace().count(),"bytes":text.len()})
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Case {
    Upper,
    Lower,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    text: String,
    case: Case,
}

pub fn case(Change { text, case }: Change) -> Value {
    let value = match case {
        Case::Upper => text.to_uppercase(),
        Case::Lower => text.to_lowercase(),
    };
    json!({"text":value})
}

pub fn slug(Text { text }: Text) -> Value {
    let mut slug = String::new();
    let mut separate = false;
    for ch in text.nfkc().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            if separate && !slug.is_empty() {
                slug.push('-');
            }
            slug.push(ch);
            separate = false;
        } else {
            separate = true;
        }
    }
    json!({"text":slug})
}

#[derive(Deserialize)]
#[serde(rename_all = "UPPERCASE")]
enum Form {
    Nfc,
    Nfd,
    Nfkc,
    Nfkd,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Normalize {
    text: String,
    form: Form,
}

pub fn normalize(Normalize { text, form }: Normalize) -> Value {
    let value: String = match form {
        Form::Nfc => text.nfc().collect(),
        Form::Nfd => text.nfd().collect(),
        Form::Nfkc => text.nfkc().collect(),
        Form::Nfkd => text.nfkd().collect(),
    };
    json!({"text":value})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Replace {
    text: String,
    find: String,
    replacement: String,
}

pub fn replace(
    Replace {
        text,
        find,
        replacement,
    }: Replace,
) -> Result<Value> {
    if find.is_empty() {
        return Err(Invalid("empty search string"));
    }
    let growth = replacement.len().saturating_sub(find.len());
    limit(
        text.len()
            .saturating_add(text.matches(&find).count().saturating_mul(growth))
            <= OUTPUT,
    )?;
    Ok(json!({"text":text.replace(&find,&replacement)}))
}

pub fn clean(Text { text }: Text) -> Value {
    json!({"text":text.split_whitespace().collect::<Vec<_>>().join(" ")})
}
