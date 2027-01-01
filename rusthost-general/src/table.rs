use crate::{Invalid, Result, limit};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Format {
    Csv,
    Tsv,
}

impl Format {
    const fn delimiter(&self) -> u8 {
        match self {
            Self::Csv => b',',
            Self::Tsv => b'\t',
        }
    }
}

type Row = BTreeMap<String, String>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Read {
    format: Format,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Write {
    format: Format,
    columns: Vec<String>,
    rows: Vec<Row>,
}

const COLUMNS: crate::Error = Invalid("missing, duplicate or incorrect columns");
const QUOTES: crate::Error = Invalid("invalid field quoting");

fn headers(columns: &[String]) -> Result<()> {
    limit(columns.len() <= 64)?;
    let mut seen = BTreeSet::new();
    if columns.is_empty()
        || columns
            .iter()
            .any(|c| c.trim().is_empty() || !seen.insert(c))
    {
        return Err(COLUMNS);
    }
    limit(columns.iter().all(|c| c.len() <= 128))
}

// The csv reader deliberately recovers from bad quotes. Require balanced fields first.
fn check_quotes(text: &str, delimiter: u8) -> Result<()> {
    enum State {
        Start,
        Plain,
        Quoted,
        Close,
    }
    let mut state = State::Start;
    for byte in text.bytes() {
        state = match (state, byte) {
            (State::Quoted, b'"') => State::Close,
            (State::Start | State::Close, b'"') | (State::Quoted, _) => State::Quoted,
            (_, b'\n' | b'\r') => State::Start,
            (_, b) if b == delimiter => State::Start,
            (State::Close, _) | (_, b'"') => return Err(QUOTES),
            _ => State::Plain,
        };
    }
    if matches!(state, State::Quoted) {
        return Err(QUOTES);
    }
    Ok(())
}

pub fn read(Read { format, text }: Read) -> Result<Value> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    check_quotes(text, format.delimiter())?;
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(format.delimiter())
        .from_reader(text.as_bytes());
    let columns: Vec<_> = reader
        .headers()
        .map_err(|_error| COLUMNS)?
        .iter()
        .map(str::to_owned)
        .collect();
    headers(&columns)?;
    let mut rows = Vec::new();
    let width: usize = columns.iter().map(String::len).sum();
    for record in reader.records() {
        let record = record.map_err(|_error| COLUMNS)?;
        let count = rows.len() + 1;
        limit(count <= 1024 && count * columns.len() <= 8192 && count * width <= crate::OUTPUT)?;
        let row: Row = columns
            .iter()
            .cloned()
            .zip(record.iter().map(str::to_owned))
            .collect();
        rows.push(row);
    }
    Ok(json!({"columns":columns,"rows":rows}))
}

pub fn write(
    Write {
        format,
        columns,
        rows,
    }: Write,
) -> Result<Value> {
    headers(&columns)?;
    limit(rows.len() <= 1024 && rows.len() * columns.len() <= 8192)?;
    let mut writer = csv::WriterBuilder::new()
        .delimiter(format.delimiter())
        .from_writer(Vec::new());
    writer.write_record(&columns).map_err(|_error| COLUMNS)?;
    for row in rows {
        if row.len() != columns.len() {
            return Err(COLUMNS);
        }
        let fields = columns
            .iter()
            .map(|column| row.get(column).ok_or(COLUMNS))
            .collect::<Result<Vec<_>>>()?;
        writer.write_record(fields).map_err(|_error| COLUMNS)?;
    }
    let bytes = writer
        .into_inner()
        .map_err(|_error| Invalid("cannot encode table"))?;
    let text = String::from_utf8(bytes).map_err(|_error| Invalid("invalid UTF-8"))?;
    Ok(json!({"text":text}))
}
