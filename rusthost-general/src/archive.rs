//! In-memory ZIP operations. Names identify members only, never host paths.

use crate::{Error, Invalid, Result, limit};
use std::{
    collections::BTreeSet,
    io::{Cursor, Read, Write},
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

pub(super) const MAX_FILES: usize = 64;
pub(super) const FILE: u64 = 1024 * 1024;
pub(super) const TOTAL: u64 = 2 * FILE;
pub(super) const ZIP: usize = 2 * 1024 * 1024 + 65536;
const BAD: Error = Invalid("malformed or unsupported ZIP");
const PATH: Error = Invalid("unsafe or conflicting archive name");

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub struct Entry {
    pub name: String,
    pub size: u64,
    pub directory: bool,
}

fn safe_part(part: &str) -> bool {
    let stem = part
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    !part.is_empty()
        && part.len() <= 64
        && !part.ends_with([' ', '.'])
        && !part.starts_with(' ')
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_. ".contains(&b))
        && !matches!(stem.trim_end(), "con" | "prn" | "aux" | "nul")
        && !stem
            .trim_end()
            .strip_prefix("com")
            .or_else(|| stem.trim_end().strip_prefix("lpt"))
            .is_some_and(|s| s.len() == 1 && s.bytes().all(|b| b.is_ascii_digit()))
}

#[derive(Default)]
struct Inventory {
    names: BTreeSet<String>,
    files: BTreeSet<String>,
    total: u64,
}

impl Inventory {
    fn add(&mut self, name: &str, size: u64, directory: bool) -> Result<()> {
        let path = if directory {
            name.strip_suffix('/').ok_or(PATH)?
        } else {
            name
        };
        if path.len() > 200 || path.split('/').count() > 8 || !path.split('/').all(safe_part) {
            return Err(PATH);
        }
        limit(size <= FILE && self.total + size <= TOTAL)?;
        self.total += size;
        let key = path.to_ascii_lowercase();
        if !self.names.insert(key.clone())
            || key.match_indices('/').any(|(end, _)| {
                key.get(..end)
                    .is_some_and(|parent| self.files.contains(parent))
            })
        {
            return Err(PATH);
        }
        if !directory {
            let prefix = format!("{key}/");
            if self.names.iter().any(|other| other.starts_with(&prefix)) {
                return Err(PATH);
            }
            self.files.insert(key);
        }
        Ok(())
    }
}

type Reader<'a> = ZipArchive<Cursor<&'a [u8]>>;

// Restrict to single-disk classic ZIP with a terminal, comment-free EOCD.
// Check the allocation hints before asking the library to load the directory.
fn count(bytes: &[u8]) -> Result<usize> {
    limit(bytes.len() <= ZIP)?;
    let start = bytes.len().checked_sub(22).ok_or(BAD)?;
    let footer = bytes.get(start..).ok_or(BAD)?;
    if !footer.starts_with(b"PK\x05\x06\0\0\0\0") || !footer.ends_with(&[0, 0]) {
        return Err(BAD);
    }
    let field = |range| footer.get(range).ok_or(BAD);
    let count = u16::from_le_bytes(field(10..12)?.try_into().map_err(|_width| BAD)?);
    let size = u32::from_le_bytes(field(12..16)?.try_into().map_err(|_width| BAD)?);
    let offset = u32::from_le_bytes(field(16..20)?.try_into().map_err(|_width| BAD)?);
    if field(8..10)? != field(10..12)? || offset.checked_add(size) != u32::try_from(start).ok() {
        return Err(BAD);
    }
    limit(usize::from(count) <= MAX_FILES && size <= 65536)?;
    Ok(usize::from(count))
}

fn open(bytes: &[u8]) -> Result<(Reader<'_>, Vec<Entry>)> {
    let expected = count(bytes)?;
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_error| BAD)?;
    if zip.len() != expected || zip.offset() != 0 {
        return Err(BAD);
    }
    zip.validate_header_consistency().map_err(|_error| BAD)?;
    let mut inventory = Inventory::default();
    let mut entries = Vec::with_capacity(expected);
    for index in 0..expected {
        let file = zip.by_index_data(index).map_err(|_error| BAD)?;
        let name = file.name().map_err(|_error| PATH)?;
        let size = file.size();
        let directory = file.is_dir();
        let kind = file.unix_mode().unwrap_or_default() & 0o170_000;
        let expected_kind = if directory { 0o040_000 } else { 0o100_000 };
        if file.encrypted()
            || file.is_symlink()
            || (kind != 0 && kind != expected_kind)
            || name.as_bytes() != file.name_raw()
            || (directory && size != 0)
            || !matches!(
                file.compression(),
                CompressionMethod::Stored | CompressionMethod::Deflated
            )
        {
            return Err(BAD);
        }
        limit(size <= file.compressed_size().saturating_mul(100))?;
        inventory.add(&name, size, directory)?;
        entries.push(Entry {
            name: name.into_owned(),
            size,
            directory,
        });
    }
    Ok((zip, entries))
}

/// Inspect metadata without decompressing any member.
///
/// # Errors
/// Rejects ambiguous, unsupported, unsafe or excessive archives.
pub fn inspect(bytes: &[u8]) -> Result<Vec<Entry>> {
    open(bytes).map(|(_, entries)| entries)
}

/// Extract exactly the requested regular files in selection order.
///
/// # Errors
/// Fails the whole selection on invalid metadata, missing or repeated names,
/// size discrepancies, decompression failures or bad checksums.
pub fn extract(bytes: &[u8], selected: &[&str]) -> Result<Vec<Vec<u8>>> {
    limit((1..=MAX_FILES).contains(&selected.len()))?;
    let (mut zip, entries) = open(bytes)?;
    let mut seen = BTreeSet::new();
    let mut result = Vec::with_capacity(selected.len());
    for &name in selected {
        if name.len() > 200 || !seen.insert(name) {
            return Err(PATH);
        }
        let index = entries
            .iter()
            .position(|e| !e.directory && e.name == name)
            .ok_or(Invalid("missing file"))?;
        let file = zip.by_index(index).map_err(|_error| BAD)?;
        let size = file.size();
        let crc = file.crc32();
        let mut data = Vec::new();
        file.take(size + 1)
            .read_to_end(&mut data)
            .map_err(|_error| BAD)?;
        if data.len() != usize::try_from(size).map_err(|_error| BAD)?
            || crc32fast::hash(&data) != crc
        {
            return Err(BAD);
        }
        result.push(data);
    }
    Ok(result)
}

/// Create a stored ZIP from already authorized file contents.
///
/// # Errors
/// Rejects invalid names, conflicts, excessive input or encoding failures.
pub fn create(files: &[(&str, &[u8])]) -> Result<Vec<u8>> {
    limit((1..=MAX_FILES).contains(&files.len()))?;
    let mut inventory = Inventory::default();
    for &(name, data) in files {
        inventory.add(
            name,
            u64::try_from(data.len()).map_err(|_error| Error::Limit)?,
            false,
        )?;
    }
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for &(name, data) in files {
        writer.start_file(name, options).map_err(|_error| BAD)?;
        writer.write_all(data).map_err(|_error| BAD)?;
    }
    let bytes = writer.finish().map_err(|_error| BAD)?.into_inner();
    limit(bytes.len() <= ZIP)?;
    Ok(bytes)
}
