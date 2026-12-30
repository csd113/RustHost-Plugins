//! Where indexes are and who may use them at the moment.
//!
//! ```text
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
use tantivy::{Index, IndexReader, ReloadPolicy, directory::MmapDirectory};

use crate::{
    INDEX_MISSING, Result,
    api::{is_index_name, scope},
    engine,
    index::{Fields, builder, layout, use_tokenizers},
    invalid, limit, storage,
};

const LOCK: &str = "lock";
const PREFIX: &str = "index-";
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
        match attempt() {
            Ok(()) => return Ok(()),
            Err(TryLockError::WouldBlock) => {
                call.check_cancelled()?;
                std::thread::sleep(RETRY);
            }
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
        let scope = owner
            .iter()
            .fold(call.state_dir().to_owned(), |path, part| path.join(part));
        let folder = scope.join(format!("{PREFIX}{name}"));
        Ok(Self { scope, folder })
    }

    fn directory(&self) -> Result<MmapDirectory> {
        MmapDirectory::open(&self.folder).map_err(|error| engine(error.into()))
    }

    fn is_filled(&self) -> Result<bool> {
        // A crash can leave a folder without an index.
        fs::exists(self.folder.join("meta.json")).map_err(|error| io(&error))
    }

    /// Open the index, or return `None` if there is none.
    pub fn find(&self, call: &Call) -> Result<Option<Open>> {
        let Some(lock) = found(File::open(self.scope.join(LOCK)))? else {
            return Ok(None);
        };
        wait_for(call, || lock.try_lock_shared())?;
        if !self.is_filled()? {
            return Ok(None);
        }
        let mut index = Index::open(self.directory()?).map_err(engine)?;
        let (schema, fields) = layout();
        if index.schema() != schema {
            return Err(engine(tantivy::TantivyError::SchemaError(
                "another layout".to_owned(),
            )));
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

    /// Open the index and create it if necessary.
    pub fn open_or_create(&self, call: &Call, max_indexes: usize) -> Result<Open> {
        if let Some(open) = self.find(call)? {
            return Ok(open);
        }
        private_folder(&self.scope).map_err(|error| io(&error))?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.scope.join(LOCK))
            .map_err(|error| io(&error))?;
        wait_for(call, || lock.try_lock_shared())?;
        if !fs::exists(&self.folder).map_err(|error| io(&error))? {
            let mut indexes = 0_usize;
            for entry in fs::read_dir(&self.scope).map_err(|error| io(&error))? {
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
            private_folder(&self.folder).map_err(|error| io(&error))?;
        }
        let (schema, fields) = layout();
        let index = builder(schema)
            .open_or_create(self.directory()?)
            .map_err(engine)?;
        Ok(Open {
            index,
            fields,
            _in_use: lock,
        })
    }

    /// Delete the index once nobody has it open.
    pub fn delete(&self, call: &Call) -> Result<bool> {
        let Some(lock) = found(File::open(self.scope.join(LOCK)))? else {
            return Ok(false);
        };
        wait_for(call, || lock.try_lock())?;
        Ok(found(fs::remove_dir_all(&self.folder))?.is_some())
    }

    /// Disk space of all indexes of this caller.
    pub fn used_bytes(&self) -> Result<u64> {
        used_bytes(&self.scope)
    }
}

/// Create a folder, and those above it, that only this account can open.
fn private_folder(path: &Path) -> io::Result<()> {
    let mut folder = fs::DirBuilder::new();
    folder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
    folder.create(path)
}

/// Files that another process deletes in the meantime count as nothing.
fn used_bytes(folder: &Path) -> Result<u64> {
    let mut total = 0_u64;
    let Some(entries) = found(fs::read_dir(folder))? else {
        return Ok(0);
    };
    for entry in entries {
        let entry = entry.map_err(|error| io(&error))?;
        let Some(data) = found(entry.metadata())? else {
            continue;
        };
        total = total.saturating_add(if data.is_dir() {
            used_bytes(&entry.path())?
        } else {
            data.len()
        });
    }
    Ok(total)
}
