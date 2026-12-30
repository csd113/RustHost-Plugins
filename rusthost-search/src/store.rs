//! Where indexes are and who may use them at the moment.
//!
//! ```text
//! state/apps/<app-id>/writer          serializes quota checks and mutations
//! state/apps/<app-id>/pending/        unpublished creation or retired index
//! state/apps/<app-id>/lock            held by everybody who has an index open
//! state/apps/<app-id>/index-<name>/   one Tantivy index
//! state/operator/own/                 the same for calls by the operator
//! ```

use std::{
    fs::{self, File, TryLockError},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    time::Duration,
};

use rusthost_plugin::{
    Call,
    protocol::{CallError, code},
};
use tantivy::{Index, IndexReader, ReloadPolicy};

use crate::{
    INDEX_MISSING, Result,
    api::{Settings, Updated, is_index_name, scope},
    engine,
    index::{Fields, builder, layout, use_tokenizers},
    invalid, limit, storage, unusable,
};

const LOCK: &str = "lock";
const PREFIX: &str = "index-";
// Only segment metadata, never documents, belongs in these files.
const MAX_METADATA_BYTES: u64 = 4 * 1024 * 1024;
const RETRY: Duration = Duration::from_millis(20);

/// One index name of one caller, whether it exists or not.
pub struct Place {
    scope: PathBuf,
    folder: PathBuf,
}

pub struct Open {
    pub index: Index,
    pub fields: Fields,
    /// Declared last, so that it is released after the files are closed.
    _in_use: File,
}

impl Open {
    /// A view of the index as it is now.
    pub fn reader(&self) -> Result<IndexReader> {
        self.index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(engine)
    }
}

fn io(error: &io::Error) -> CallError {
    storage(error)
}

/// `None` if there is no such file.
fn found<T>(result: io::Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io(&error)),
    }
}

/// Wait for a lock, but never longer than the caller does.
fn wait_for(
    call: &Call,
    mut attempt: impl FnMut() -> std::result::Result<(), TryLockError>,
) -> Result<()> {
    loop {
        call.check_cancelled()?;
        match attempt() {
            Ok(()) => return Ok(()),
            Err(TryLockError::WouldBlock) => std::thread::sleep(RETRY),
            Err(TryLockError::Error(error)) => return Err(io(&error)),
        }
    }
}

impl Place {
    pub fn of(call: &Call, name: &str) -> Result<Self> {
        if !is_index_name(name) {
            return Err(invalid(
                "an index name has up to 48 lowercase letters, digits and hyphens",
            ));
        }
        let owner = scope(call.caller())
            .ok_or_else(|| CallError::new(code::NOT_APPROVED, "this caller has no indexes"))?;
        let mut scope = call.state_dir().to_owned();
        for part in owner {
            scope.push(part);
            directory_exists(&scope)?;
        }
        let folder = scope.join(format!("{PREFIX}{name}"));
        Ok(Self { scope, folder })
    }

    // The host orders queued jobs. Separate plugin processes can still share
    // this state. Keep readers independent of ordinary updates.
    fn writer(&self, call: &Call) -> Result<File> {
        call.check_cancelled()?;
        private_folder(&self.scope).map_err(|error| io(&error))?;
        let writer = lock_file(&self.scope.join("writer"))?;
        wait_for(call, || writer.try_lock())?;
        // Finish cleanup after a crash or an interrupted first commit.
        self.clear_pending()?;
        Ok(writer)
    }

    fn clear_pending(&self) -> Result<()> {
        let pending = self.scope.join("pending");
        if directory_exists(&pending)? {
            fs::remove_dir_all(pending).map_err(|error| io(&error))?;
        }
        Ok(())
    }

    fn shared(&self, call: &Call) -> Result<File> {
        let lock = lock_file(&self.scope.join(LOCK))?;
        wait_for(call, || lock.try_lock_shared())?;
        Ok(lock)
    }

    fn find(&self, call: &Call) -> Result<Option<Open>> {
        if !directory_exists(&self.scope)? {
            return Ok(None);
        }
        let lock = self.shared(call)?;
        if !directory_exists(&self.folder)? {
            return Ok(None);
        }
        // An existing folder with missing metadata needs a rebuild. Never
        // silently recreate a partial index from an incremental update.
        check_files(call, &self.folder)?;
        let mut index = Index::open_in_dir(&self.folder).map_err(engine)?;
        let (schema, fields) = layout();
        if index.schema() != schema {
            return Err(unusable());
        }
        use_tokenizers(&mut index);
        Ok(Some(Open {
            index,
            fields,
            _in_use: lock,
        }))
    }

    pub fn open(&self, call: &Call) -> Result<Open> {
        self.find(call)?
            .ok_or_else(|| CallError::new(INDEX_MISSING, "there is no index with this name"))
    }

    /// Publish the first batch by rename, only after all handles are closed.
    pub fn update(
        &self,
        call: &Call,
        settings: &Settings,
        remove_only: bool,
        apply: impl FnOnce(Open) -> Result<Updated>,
    ) -> Result<Updated> {
        let _writer = self.writer(call)?;
        if !remove_only && used_bytes(call, &self.scope, true)? >= settings.storage_bytes {
            return Err(limit(
                "the application's indexes are full; remove documents, drop an index or ask the operator to raise max_storage_bytes",
            ));
        }
        if let Some(open) = self.find(call)? {
            return apply(open);
        }
        if remove_only {
            return Ok(Updated::default());
        }
        self.check_capacity(call, settings.indexes)?;
        let pending = self.scope.join("pending");
        private_folder(&pending).map_err(|error| io(&error))?;
        let (schema, fields) = layout();
        let index = builder(schema).create_in_dir(&pending).map_err(engine)?;
        let result = apply(Open {
            index,
            fields,
            _in_use: self.shared(call)?,
        })?;
        call.check_cancelled()?;
        fs::rename(pending, &self.folder).map_err(|error| io(&error))?;
        Ok(result)
    }

    fn check_capacity(&self, call: &Call, max_indexes: usize) -> Result<()> {
        let mut indexes = 0_usize;
        for entry in fs::read_dir(&self.scope).map_err(|error| io(&error))? {
            call.check_cancelled()?;
            let entry = entry.map_err(|error| io(&error))?;
            if entry.file_name().to_string_lossy().starts_with(PREFIX) {
                indexes = indexes.saturating_add(1);
            }
        }
        if indexes >= max_indexes {
            return Err(limit(format!(
                "the application already has {indexes} indexes; drop one or ask the operator to raise max_indexes"
            )));
        }
        Ok(())
    }

    /// Retire the whole index before deleting files. A cleanup failure must
    /// never expose a half-deleted index to queries or incremental writes.
    pub fn delete(&self, call: &Call) -> Result<bool> {
        if !directory_exists(&self.scope)? {
            return Ok(false);
        }
        let _writer = self.writer(call)?;
        let lock = lock_file(&self.scope.join(LOCK))?;
        wait_for(call, || lock.try_lock())?;
        if !directory_exists(&self.folder)? {
            return Ok(false);
        }
        call.check_cancelled()?;
        fs::rename(&self.folder, self.scope.join("pending")).map_err(|error| io(&error))?;
        drop(lock);
        self.clear_pending()?;
        Ok(true)
    }
}

fn directory_exists(path: &Path) -> Result<bool> {
    match found(fs::symlink_metadata(path))? {
        None => Ok(false),
        Some(data) if data.is_dir() => Ok(true),
        Some(_) => Err(storage(&"expected a private directory")),
    }
}

fn lock_file(path: &Path) -> Result<File> {
    if found(fs::symlink_metadata(path))?.is_some_and(|data| !data.is_file()) {
        return Err(storage(&"expected a regular lock file"));
    }
    File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|error| io(&error))
}

/// Create a folder, and those above it, that only this account can open.
fn private_folder(path: &Path) -> io::Result<()> {
    let mut folder = fs::DirBuilder::new();
    folder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
    folder.create(path)
}

/// Restored state must contain only regular files. Tantivy also uses its
/// managed file list for garbage collection, so check those names before
/// opening a writer. Index files are always direct children.
fn check_files(call: &Call, folder: &Path) -> Result<()> {
    for entry in fs::read_dir(folder).map_err(|error| io(&error))? {
        call.check_cancelled()?;
        let entry = entry.map_err(|error| io(&error))?;
        let Some(data) = found(entry.metadata())? else {
            continue;
        };
        if !data.is_file()
            || (entry.path().extension().is_some_and(|ext| ext == "json")
                && data.len() > MAX_METADATA_BYTES)
        {
            return Err(unusable());
        }
    }
    let path = folder.join(".managed.json");
    let bytes = found(fs::read(path))?.ok_or_else(unusable)?;
    let names: Vec<String> = serde_json::from_slice(&bytes).map_err(|_error| unusable())?;
    if names
        .iter()
        .any(|name| Path::new(name).file_name() != Some(name.as_ref()))
    {
        return Err(unusable());
    }
    Ok(())
}

/// Files that another process deletes in the meantime count as nothing.
fn used_bytes(call: &Call, folder: &Path, scope: bool) -> Result<u64> {
    let mut total = 0_u64;
    let Some(entries) = found(fs::read_dir(folder))? else {
        return Ok(0);
    };
    for entry in entries {
        call.check_cancelled()?;
        let entry = entry.map_err(|error| io(&error))?;
        let Some(data) = found(entry.metadata())? else {
            continue;
        };
        total = total.saturating_add(if data.is_dir() {
            if !scope {
                return Err(unusable());
            }
            used_bytes(call, &entry.path(), false)?
        } else {
            data.len()
        });
    }
    Ok(total)
}
