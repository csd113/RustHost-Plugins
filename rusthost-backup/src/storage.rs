//! Files and folders.

use std::{
    fs::{self, DirBuilder, File, Metadata, OpenOptions},
    io::{self, Read as _, Write as _},
    path::{Component, Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

use rusthost_plugin::Call;
#[cfg(unix)]
use rusthost_plugin::protocol::{CallError, code};

use crate::{Result, failed, refuse, unavailable};

pub const MAX_TEXT: u64 = 1024 * 1024;
/// Copied between two looks at a cancellation.
const COPIED: usize = 256 * 1024;
/// As deep as `RustHost` looks into a site.
const MAX_DEPTH: u32 = 64;

/// Cancellation and progress of a long step.
pub struct Meter<'a> {
    call: &'a Call,
    stage: &'static str,
    total: u64,
    done: u64,
    shown: Instant,
}

impl<'a> Meter<'a> {
    pub fn new(call: &'a Call, stage: &'static str, total: u64) -> Self {
        call.progress(stage, None);
        Self {
            call,
            stage,
            total,
            done: 0,
            shown: Instant::now(),
        }
    }

    pub fn add(&mut self, bytes: usize) -> Result<()> {
        self.call.check_cancelled()?;
        self.done = self
            .done
            .saturating_add(u64::try_from(bytes).unwrap_or(u64::MAX));
        if self.shown.elapsed() >= Duration::from_millis(500) {
            self.shown = Instant::now();
            let thousandths = self
                .done
                .saturating_mul(1000)
                .checked_div(self.total)
                .and_then(|value| u32::try_from(value).ok());
            self.call.progress(
                self.stage,
                thousandths.map(|value| f64::from(value) / 1000.0),
            );
        }
        Ok(())
    }
}

/// Create a folder that only this account can use, with its parents.
pub fn private_dir(path: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// Create a file that only this account can read. Never replaces one.
pub fn private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

/// Remove a folder of this plugin. A missing one is fine.
pub fn remove_dir(path: &Path) -> io::Result<()> {
    absent_is_fine(fs::remove_dir_all(path))
}

pub fn remove_file(path: &Path) -> io::Result<()> {
    absent_is_fine(fs::remove_file(path))
}

fn absent_is_fine(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Links do not count as existing folders or files, but as something else.
pub fn plain(path: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        #[cfg(windows)]
        Ok(found) if std::os::windows::fs::MetadataExt::file_attributes(&found) & 0x400 != 0 => {
            Err(io::Error::other("a reparse point is in the way"))
        }
        Ok(found) if found.is_dir() || found.is_file() => Ok(Some(found)),
        Ok(_) => Err(io::Error::other("a link or special file is in the way")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Reject links in any component, including the existing part of a new path.
pub fn inside(data: &Path, name: &str) -> io::Result<PathBuf> {
    #[cfg(windows)]
    if !crate::archive::fits_windows(name) {
        return Err(io::Error::other("invalid Windows path in the data folder"));
    }
    let mut path = data.to_owned();
    for part in name.split('/') {
        let mut components = Path::new(part).components();
        if !matches!(components.next(), Some(Component::Normal(piece)) if piece == part)
            || components.next().is_some()
        {
            return Err(io::Error::other("invalid path in the data folder"));
        }
        path.push(part);
        plain(&path)?;
    }
    Ok(path)
}

/// Whether there is something that a replacement would take away.
pub fn has_content(path: &Path) -> io::Result<bool> {
    match plain(path)? {
        Some(found) if found.is_dir() => Ok(fs::read_dir(path)?.next().is_some()),
        found => Ok(found.is_some()),
    }
}

/// A path without links, also if its end does not exist yet.
pub fn resolve(path: &Path) -> io::Result<PathBuf> {
    for ancestor in path.ancestors() {
        match ancestor.canonicalize() {
            Ok(found) => {
                let rest = path.strip_prefix(ancestor).map_err(io::Error::other)?;
                return Ok(found.join(rest));
            }
            // A link that leads nowhere is not a free place.
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    && fs::symlink_metadata(ancestor)
                        .is_err_and(|error| error.kind() == io::ErrorKind::NotFound) => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

/// Whether one of two resolved paths is, or is inside, the other. Names that
/// differ only in case may be the same one.
pub fn overlap(a: &Path, b: &Path) -> bool {
    let folded = |part: Component<'_>| part.as_os_str().to_string_lossy().to_lowercase();
    a.components()
        .zip(b.components())
        .all(|(a, b)| a == b || folded(a) == folded(b))
}

/// Open a regular file without following a link, and count its names.
pub fn open_regular(path: &Path) -> io::Result<Option<(File, Metadata, u64)>> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Ok(None);
    }
    let file = File::open(path)?;
    let opened = file.metadata()?;
    #[cfg(unix)]
    let links = {
        use std::os::unix::fs::MetadataExt as _;
        let named = fs::symlink_metadata(path)?;
        if (named.dev(), named.ino()) != (opened.dev(), opened.ino()) {
            return Ok(None);
        }
        opened.nlink()
    };
    #[cfg(windows)]
    let links = winapi_util::file::information(&file)?.number_of_links();
    Ok(Some((file, opened, links)))
}

/// A small text file, or `None` if there is none.
pub fn read_text(path: &Path, what: &str) -> Result<Option<String>> {
    if plain(path).map_err(failed(what))?.is_none() {
        return Ok(None);
    }
    let mut text = String::new();
    File::open(path)
        .and_then(|file| file.take(MAX_TEXT + 1).read_to_string(&mut text))
        .map_err(failed(what))?;
    if u64::try_from(text.len()).is_ok_and(|size| size > MAX_TEXT) {
        return Err(refuse(format!("{what}: the file is too large")));
    }
    Ok(Some(text))
}

/// Replace a small private file at once, or not at all.
pub fn replace(path: &Path, text: &str) -> io::Result<()> {
    let mut name = path.as_os_str().to_owned();
    name.push(".rusthost-backup.tmp");
    let staged = PathBuf::from(name);
    remove_file(&staged)?;
    let mut file = private_file(&staged)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&staged, path)?;
    sync_parent(path)
}

/// Make a rename in the folder of `path` durable.
pub fn sync_parent(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    if let Some(folder) = path.parent() {
        File::open(folder)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Files were synced on write. Persist nested directory entries bottom up too.
#[cfg(unix)]
pub fn sync_staged(call: &Call, root: &Path) -> Result<()> {
    let failed = failed("The restored folders could not be synchronized");
    let mut pending = vec![(root.to_owned(), fs::read_dir(root).map_err(&failed)?)];
    while let Some((folder, entries)) = pending.last_mut() {
        call.check_cancelled()?;
        if let Some(entry) = entries.next() {
            let entry = entry.map_err(&failed)?;
            if entry.file_type().map_err(&failed)?.is_dir() {
                pending.push((entry.path(), fs::read_dir(entry.path()).map_err(&failed)?));
            }
        } else {
            File::open(folder)
                .and_then(|file| file.sync_all())
                .map_err(&failed)?;
            pending.pop();
        }
    }
    sync_parent(root).map_err(failed)
}

/// Fail early. Elsewhere than on Unix, a full disk is noticed when it is full,
/// which is also before anything live changes.
pub fn require_space(folder: &Path, needed: u64) -> Result<()> {
    #[cfg(unix)]
    {
        let disk = rustix::fs::statvfs(folder)
            .map_err(|error| failed("The free disk space is unknown")(error.into()))?;
        let available = disk.f_bavail.saturating_mul(disk.f_frsize);
        if available < needed {
            return Err(CallError::new(
                code::LIMIT_EXCEEDED,
                format!(
                    "not enough free disk space: {needed} bytes are needed and {available} are free"
                ),
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = (folder, needed);
    Ok(())
}

/// Copy a file of a known size, for a filesystem without second names.
pub fn copy(call: &Call, from: File, to: &Path, size: u64) -> Result<()> {
    let unwritable = failed("A file could not be copied");
    if let Some(folder) = to.parent() {
        require_space(folder, size)?;
    }
    let mut out = private_file(to).map_err(&unwritable)?;
    // One byte too many shows that the file grew.
    let mut from = from.take(size.saturating_add(1));
    let mut buffer = vec![0; COPIED];
    let mut copied = 0_u64;
    loop {
        call.check_cancelled()?;
        let count = from.read(&mut buffer).map_err(&unwritable)?;
        if count == 0 {
            break;
        }
        out.write_all(buffer.get(..count).unwrap_or_default())
            .map_err(&unwritable)?;
        copied = copied.saturating_add(u64::try_from(count).unwrap_or(u64::MAX));
    }
    if copied != size {
        return Err(unavailable("a file changed while it was read; try again"));
    }
    Ok(())
}

/// Whole seconds since 1970.
pub fn modified(metadata: &Metadata) -> u64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_secs())
}

/// Name in the archive, and path on disk.
pub type Visit<'a> = dyn FnMut(&str, &Path) -> Result<()> + 'a;

/// Visit the regular files below a folder in the byte order of their names.
/// Returns how many links and special files there are, which are not followed.
pub fn walk(call: &Call, folder: &Path, name: &str, visit: &mut Visit<'_>) -> Result<u64> {
    walk_in(call, folder, name, MAX_DEPTH, visit)
}

fn walk_in(
    call: &Call,
    folder: &Path,
    name: &str,
    depth: u32,
    visit: &mut Visit<'_>,
) -> Result<u64> {
    call.check_cancelled()?;
    let unreadable = failed("A folder could not be read");
    let Some(depth) = depth.checked_sub(1) else {
        return Err(refuse("the folders are nested too deeply"));
    };
    let mut found = Vec::new();
    let mut skipped = 0_u64;
    for entry in fs::read_dir(folder).map_err(&unreadable)? {
        call.check_cancelled()?;
        let entry = entry.map_err(&unreadable)?;
        let kind = entry.file_type().map_err(&unreadable)?;
        if !kind.is_dir() && !kind.is_file() {
            skipped = skipped.saturating_add(1);
            continue;
        }
        let file = entry.file_name();
        let file = file
            .to_str()
            .filter(|text| !text.contains(char::is_control))
            .ok_or_else(|| refuse("a file name has characters that a backup cannot store"))?;
        let end = if kind.is_dir() { "/" } else { "" };
        found.push((format!("{name}{file}{end}"), entry.path()));
    }
    found.sort_unstable();
    for (name, path) in found {
        if name.ends_with('/') {
            skipped = skipped.saturating_add(walk_in(call, &path, &name, depth, visit)?);
        } else {
            visit(&name, &path)?;
        }
    }
    Ok(skipped)
}

/// Lock a file until it is closed, or return `None` while it is taken.
pub fn try_lock(path: &Path) -> io::Result<Option<File>> {
    plain(path)?;
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(error)) => Err(error),
    }
}

/// Held by everything that writes, so its private work folder has one user.
pub fn lock(state: &Path) -> Result<File> {
    try_lock(&state.join("lock"))
        .map_err(failed("The plugin's folder cannot be used"))?
        .ok_or_else(|| {
            unavailable("another backup or restore is running; try again when it is done")
        })
}

/// Several backups or restores can end within the same second. `reserve` fails
/// for a name that is taken.
pub fn free_name(
    wanted: &str,
    end: &str,
    reserve: impl Fn(&str) -> io::Result<()>,
) -> io::Result<String> {
    let mut name = format!("{wanted}{end}");
    let mut number = 1_u32;
    loop {
        match reserve(&name) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && number < 100 => {
                number += 1;
                name = format!("{wanted}-{number}{end}");
            }
            result => return result.map(|()| name),
        }
    }
}
