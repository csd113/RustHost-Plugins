//! Arguments, results and settings. `RustHost` has checked the arguments
//! against the schemas, which also bound every length that is not checked here.

use rusthost_plugin::protocol::Caller;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub struct Settings {
    #[serde(rename = "max_indexes")]
    pub indexes: usize,
    #[serde(rename = "max_documents")]
    pub documents: u64,
    #[serde(rename = "max_storage_bytes")]
    pub storage_bytes: u64,
    #[serde(rename = "max_batch_documents")]
    pub batch_documents: usize,
    #[serde(rename = "max_document_bytes")]
    pub document_bytes: usize,
    #[serde(rename = "max_results")]
    pub results: usize,
    #[serde(rename = "max_result_depth")]
    pub result_depth: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    pub index: String,
    #[serde(default)]
    pub documents: Vec<Document>,
    #[serde(default)]
    pub remove: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    pub id: String,
    #[serde(default)]
    pub title: String,
    pub body: String,
    pub access: Vec<String>,
    #[serde(default)]
    pub fields: Vec<Field>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub name: String,
    pub value: String,
}

#[derive(Default, Serialize)]
pub struct Updated {
    pub added: u64,
    pub replaced: u64,
    pub removed: u64,
    pub documents: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DropIndex {
    pub index: String,
}

#[derive(Serialize)]
pub struct Dropped {
    pub dropped: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Search {
    pub index: String,
    pub query: String,
    pub access: Vec<String>,
    #[serde(default)]
    pub filters: Vec<Filter>,
    #[serde(default)]
    pub offset: usize,
    #[serde(default = "ten")]
    pub limit: usize,
}

const fn ten() -> usize {
    10
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    pub name: String,
    pub values: Vec<String>,
}

#[derive(Default, Serialize)]
pub struct Found {
    pub total: usize,
    pub hits: Vec<Hit>,
}

#[derive(Serialize)]
pub struct Hit {
    pub id: String,
    pub title: Vec<Piece>,
    pub snippet: Vec<Piece>,
}

/// Part of a text, so that an application can mark matches without parsing or
/// trusting any markup.
#[derive(Serialize)]
pub struct Piece {
    pub text: String,
    #[serde(rename = "match")]
    pub matched: bool,
}

fn is_name(name: &str, longest: usize) -> bool {
    (1..=longest).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// Whether `name` can be an index. It becomes part of a folder name.
pub fn is_index_name(name: &str) -> bool {
    is_name(name, 48)
}

/// The folder of everything this caller owns, below the plugin's state.
/// `RustHost` vouches for the identity, and the caller cannot choose it.
pub fn scope(caller: &Caller) -> Option<[&str; 2]> {
    match (caller.kind.as_str(), caller.id.as_deref()) {
        ("app", Some(id)) if is_name(id, 64) => Some(["apps", id]),
        ("operator", _) => Some(["operator", "own"]),
        _ => None,
    }
}
