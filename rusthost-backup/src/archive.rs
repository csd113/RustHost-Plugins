//! The archive: an uncompressed tar file in one exact shape. `backup.json`
//! comes first, then regular files in the byte order of their names, and
//! `SHA256SUMS` last. So it can be written and checked in one pass, and
//! `tar` and `sha256sum -c` can read it without this plugin.

use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Seek as _, Write},
    mem::DropGuard,
    path::Path,
    time::{Duration, SystemTime},
};

use rusthost_package::container::sums::Hashing;
use rusthost_plugin::{
    Call,
    protocol::{CallError, code},
};
use tar::{Archive, Entries, Entry, EntryType, Header};

use crate::{
    Result,
    api::{Archives, FORMAT, Kind, Listed, Manifest, Sensitive, Verified},
    database::is_upload,
    failed,
    instance::{DEPLOYMENT, Instance, SETTINGS},
    internal, refuse,
    storage::{MAX_TEXT, Meter, free_name, private_file, remove_file},
    unavailable,
};

pub const MANIFEST: &str = "backup.json";
const SUMS: &str = "SHA256SUMS";
pub const DEV_TLS: &str = "runtime/tls/dev/self-signed.pem";
pub const MANUAL_CERT: &str = "manual-tls/cert.pem";
pub const MANUAL_KEY: &str = "manual-tls/key.pem";

const BUFFER: usize = 256 * 1024;
const RECORD: usize = 512;
const MAX_NAME: u64 = 4096;
const MAX_MANIFEST: u64 = 1024 * 1024;
/// Answers are limited to 1 MiB.
const MAX_LISTED: usize = 1000;

fn damaged(what: &str) -> CallError {
    CallError::new(
        code::UNSUPPORTED_INPUT,
        format!("the archive is damaged: {what}"),
    )
}

fn misplaced() -> CallError {
    damaged("it has a file that does not belong in it")
}

/// The messages of the tar reader can contain names from the archive.
fn unreadable(_error: io::Error) -> CallError {
    damaged("it cannot be read to its end")
}

fn unwritable(error: io::Error) -> CallError {
    failed("The archive could not be written")(error)
}

/// Bytes after an entry up to the next record.
fn padding(size: u64) -> usize {
    let used = usize::try_from(size % 512).unwrap_or_default();
    if used == 0 {
        0
    } else {
        RECORD.saturating_sub(used)
    }
}

pub struct Writer<'a> {
    manifest: &'a Manifest,
    inventory: Inventory,
    out: BufWriter<File>,
    sums: BufWriter<File>,
    buffer: Vec<u8>,
    meter: Meter<'a>,
    pub files: u64,
}

impl<'a> Writer<'a> {
    /// `sums` is an empty file to read and write, for the list of digests.
    pub fn new(out: File, sums: File, manifest: &'a Manifest, meter: Meter<'a>) -> Result<Self> {
        let mut writer = Self {
            manifest,
            inventory: Inventory::default(),
            out: BufWriter::with_capacity(BUFFER, out),
            sums: BufWriter::new(sums),
            buffer: vec![0; BUFFER],
            meter,
            files: 0,
        };
        let text = serde_json::to_string_pretty(manifest)
            .map_err(|_error| internal("the description of the backup could not be written"))?;
        writer.text(MANIFEST, &text)?;
        Ok(writer)
    }

    pub fn text(&mut self, name: &str, text: &str) -> Result<()> {
        let size = u64::try_from(text.len()).unwrap_or(u64::MAX);
        self.add(name, size, 0, &mut text.as_bytes())
    }

    /// Add exactly `size` bytes. Anything else means that the file changed.
    pub fn add(&mut self, name: &str, size: u64, modified: u64, from: &mut dyn Read) -> Result<()> {
        header(&mut self.out, name, size, modified)?;
        let mut out = Hashing::new(&mut self.out);
        let mut left = size;
        loop {
            // At the end, look for one byte too many.
            let wanted = usize::try_from(left.max(1)).unwrap_or(BUFFER).min(BUFFER);
            let block = self.buffer.get_mut(..wanted).unwrap_or_default();
            let count = from
                .read(block)
                .map_err(failed("A file could not be read"))?;
            let bytes = u64::try_from(count).unwrap_or(u64::MAX);
            if (count == 0) != (left == 0) || bytes > left {
                return Err(unavailable("a file changed while it was read; try again"));
            }
            if count == 0 {
                break;
            }
            out.write_all(block.get(..count).unwrap_or_default())
                .map_err(unwritable)?;
            left = left.saturating_sub(bytes);
            self.meter.add(count)?;
        }
        let (_, digest, _) = out.finish();
        self.inventory.note(name, &digest);
        pad(&mut self.out, size)?;
        writeln!(self.sums, "{digest}  {name}").map_err(unwritable)?;
        self.files = self.files.saturating_add(1);
        Ok(())
    }

    /// Add the digests and make the file durable. Returns its size.
    pub fn finish(mut self) -> Result<(u64, u64)> {
        self.inventory.check(self.manifest)?;
        let files = self.files;
        let mut sums = self
            .sums
            .into_inner()
            .map_err(|error| unwritable(error.into_error()))?;
        let size = sums.stream_position().map_err(unwritable)?;
        sums.rewind().map_err(unwritable)?;
        header(&mut self.out, SUMS, size, 0)?;
        io::copy(&mut sums, &mut self.out).map_err(unwritable)?;
        pad(&mut self.out, size)?;
        self.out.write_all(&[0; RECORD * 2]).map_err(unwritable)?;
        let mut file = self
            .out
            .into_inner()
            .map_err(|error| unwritable(error.into_error()))?;
        file.sync_all().map_err(unwritable)?;
        Ok((file.stream_position().map_err(unwritable)?, files))
    }
}

fn pad(out: &mut impl Write, size: u64) -> Result<()> {
    let zeros = [0; RECORD];
    out.write_all(zeros.get(..padding(size)).unwrap_or_default())
        .map_err(unwritable)
}

fn header(out: &mut impl Write, name: &str, size: u64, modified: u64) -> Result<()> {
    let length = u64::try_from(name.len()).unwrap_or(u64::MAX);
    if length > MAX_NAME || !is_safe(name) {
        return Err(refuse("a file name cannot be stored in a backup"));
    }
    let mut header = Header::new_gnu();
    header.set_mode(0o600);
    header.set_mtime(modified);
    if name.len() > 100 {
        // The GNU form: an entry with the whole name, then the real one.
        let mut long = header.clone();
        let length = length.saturating_add(1);
        long.set_path("././").map_err(unwritable)?;
        long.set_entry_type(EntryType::GNULongName);
        long.set_size(length);
        long.set_cksum();
        out.write_all(long.as_bytes()).map_err(unwritable)?;
        out.write_all(name.as_bytes()).map_err(unwritable)?;
        out.write_all(&[0]).map_err(unwritable)?;
        pad(out, length)?;
        header.set_path("long-name").map_err(unwritable)?;
    } else {
        header.set_path(name).map_err(unwritable)?;
    }
    header.set_entry_type(EntryType::Regular);
    header.set_size(size);
    header.set_cksum();
    out.write_all(header.as_bytes()).map_err(unwritable)
}

/// Whether a name stays inside the folder where it is unpacked. The same on
/// every system, so no archive is damaged on one and fine on another. Whether
/// a system can store the name is for [`fits_windows`] and the disk to say.
fn is_safe(name: &str) -> bool {
    !name.contains(char::is_control) && name.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

/// Whether Windows can store a file with a safe name, as this name.
pub fn fits_windows(name: &str) -> bool {
    name.split('/').all(|part| {
        let stem = part.split('.').next().unwrap_or_default().trim_end();
        let is_device = ["CON", "PRN", "AUX", "NUL"]
            .iter()
            .any(|device| stem.eq_ignore_ascii_case(device))
            || stem.split_at_checked(3).is_some_and(|(port, number)| {
                (port.eq_ignore_ascii_case("COM") || port.eq_ignore_ascii_case("LPT"))
                    && matches!(number, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
            });
        !is_device
            && !part.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
            && !part.ends_with(['.', ' '])
    })
}

impl Manifest {
    /// The part of an installation that an entry belongs to, if a backup like
    /// this one can have it. Nothing else is ever unpacked.
    pub fn unit(&self, name: &str) -> Option<String> {
        let whole = |known: &str| (name == known).then(|| known.to_owned());
        let has = |kind| self.sensitive.contains(&kind);
        if name.starts_with("site/") {
            return (self.kind != Kind::AppData).then(|| "site".to_owned());
        }
        if let Some(rest) = name.strip_prefix("app-data/") {
            let (id, file) = rest.split_once('/')?;
            let is_known = match file {
                "database.sqlite" | "owner.toml" | SETTINGS => true,
                "secrets.toml" => has(Sensitive::AppSecrets),
                _ => file.strip_prefix("files/").is_some_and(is_upload),
            };
            return (is_known && self.app.as_ref()?.id.as_str() == id)
                .then(|| format!("app-data/{id}"));
        }
        if name == DEPLOYMENT {
            return whole(DEPLOYMENT).filter(|_| self.kind == Kind::App);
        }
        if has(Sensitive::Tls) && [DEV_TLS, MANUAL_CERT, MANUAL_KEY].contains(&name) {
            return whole(name);
        }
        let onion = Instance::onion_unit();
        if has(Sensitive::OnionIdentity)
            && name
                .strip_prefix(&onion)
                .is_some_and(|rest| rest.starts_with('/'))
        {
            return Some(onion);
        }
        if let Some(rest) = name.strip_prefix("plugins/") {
            let id = rest.strip_suffix("/settings.toml")?;
            return self
                .plugins
                .iter()
                .any(|plugin| plugin.id.as_str() == id)
                .then(|| name.to_owned());
        }
        whole(SETTINGS)
    }

    fn parse(entry: &mut Entry<'_, impl Read>) -> Result<(Self, Vec<u8>)> {
        let size = entry.size();
        if size > MAX_MANIFEST {
            return Err(damaged("its description is too large"));
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(unreadable)?;
        // Ask for the version first. Later formats may have other fields.
        let value: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|_error| damaged("its description is not valid"))?;
        if value.get("format").and_then(serde_json::Value::as_u64) != Some(u64::from(FORMAT)) {
            return Err(CallError::new(
                code::INCOMPATIBLE,
                "the archive has a format that this version of the plugin does not know",
            ));
        }
        let manifest: Self = serde_json::from_value(value)
            .map_err(|_error| damaged("its description is not valid"))?;
        if manifest.app.is_some() == (manifest.kind == Kind::Static) {
            return Err(damaged("its description is contradictory"));
        }
        Ok((manifest, bytes))
    }
}

/// Only entries needed to prove the manifest's promises, independent of site size.
#[derive(Default)]
struct Inventory {
    present: BTreeSet<&'static str>,
    cert: Option<String>,
    key: Option<String>,
}

impl Inventory {
    fn note(&mut self, name: &str, digest: &str) {
        let part = match name {
            MANUAL_CERT => {
                self.cert = Some(digest.to_owned());
                return;
            }
            MANUAL_KEY => {
                self.key = Some(digest.to_owned());
                return;
            }
            DEPLOYMENT => DEPLOYMENT,
            DEV_TLS => DEV_TLS,
            _ if name.starts_with("site/") => "site",
            _ if name.starts_with("plugins/rusthost-arti/state/") => "onion-identity",
            _ if name.starts_with("app-data/") && name.ends_with("/owner.toml") => "owner",
            _ if name.starts_with("app-data/") && name.ends_with("/secrets.toml") => "app-secrets",
            _ => return,
        };
        self.present.insert(part);
    }

    fn check(&self, manifest: &Manifest) -> Result<()> {
        if manifest.app.is_some() && !self.present.contains("owner") {
            return Err(damaged("the application owner is missing"));
        }
        if manifest.kind == Kind::App
            && !(self.present.contains(DEPLOYMENT) && self.present.contains("site"))
        {
            return Err(damaged("the application record or files are missing"));
        }
        if self.cert.is_some() != self.key.is_some() {
            return Err(damaged("the manual certificate and key must be together"));
        }
        for extra in &manifest.sensitive {
            let present = match extra {
                Sensitive::AppSecrets => self.present.contains("app-secrets"),
                Sensitive::OnionIdentity => self.present.contains("onion-identity"),
                Sensitive::Tls => self.cert.is_some() || self.present.contains(DEV_TLS),
            };
            if !present {
                return Err(damaged("declared secrets or identity files are missing"));
            }
        }
        Ok(())
    }
}

/// What a complete and undamaged archive holds.
pub struct Contents {
    pub separate_tls: bool,
    pub manifest: Manifest,
    /// Identifies the archive: the digest of its list of digests.
    pub digest: String,
    pub files: u64,
    pub bytes: u64,
    pub units: BTreeSet<String>,
}

impl Contents {
    pub fn verified(self) -> Verified {
        Verified {
            manifest: self.manifest,
            files: self.files,
            bytes: self.bytes,
        }
    }
}

pub struct Item<'a> {
    pub name: &'a str,
    pub unit: &'a str,
}

/// Where to unpack an entry, or `None` to check it only.
pub type Sink<'a> = dyn FnMut(&Item<'_>) -> Result<Option<File>> + 'a;

type Source = BufReader<File>;

fn open(path: &Path) -> Result<Archive<Source>> {
    let file = File::open(path).map_err(failed("The archive could not be opened"))?;
    Ok(Archive::new(BufReader::new(file)))
}

/// The next file. Names above 100 bytes are in an entry of their own, which
/// is read here because the tar crate would not limit its size.
fn next<'a>(entries: &mut Entries<'a, Source>) -> Result<Option<(String, Entry<'a, Source>)>> {
    let mut long = None;
    for entry in entries {
        let mut entry = entry.map_err(unreadable)?;
        match entry.header().entry_type() {
            EntryType::Regular => {
                let name = long.unwrap_or_else(|| entry.header().path_bytes().into_owned());
                let name = String::from_utf8(name)
                    .ok()
                    .filter(|name| is_safe(name))
                    .ok_or_else(|| damaged("it has an unsafe file name"))?;
                return Ok(Some((name, entry)));
            }
            EntryType::GNULongName if long.is_none() && entry.size() <= MAX_NAME + 1 => {
                let mut name = Vec::new();
                entry.read_to_end(&mut name).map_err(unreadable)?;
                if name.pop() != Some(0) {
                    return Err(damaged("it has an unsafe file name"));
                }
                long = Some(name);
            }
            _ => return Err(damaged("it has something other than files")),
        }
    }
    Ok(None)
}

fn first(entries: &mut Entries<'_, Source>) -> Result<Manifest> {
    match next(entries)? {
        Some((name, mut entry)) if name == MANIFEST => {
            Manifest::parse(&mut entry).map(|(manifest, _)| manifest)
        }
        _ => Err(damaged("it does not start with a description")),
    }
}

/// Only the description. Nothing is verified.
pub fn manifest(path: &Path) -> Result<Manifest> {
    let mut archive = open(path)?;
    first(&mut archive.entries().map_err(unreadable)?.raw(true))
}

/// What an archive says that it holds.
pub struct Outline {
    pub manifest: Manifest,
    pub units: BTreeSet<String>,
    /// The settings of the server.
    pub settings: Option<String>,
}

/// Skip from name to name, to plan before anything is unpacked. Only [`read`]
/// verifies the archive.
pub fn outline(call: &Call, path: &Path) -> Result<Outline> {
    let mut archive = open(path)?;
    let mut entries = archive.entries_with_seek().map_err(unreadable)?.raw(true);
    let mut outline = Outline {
        manifest: first(&mut entries)?,
        units: BTreeSet::new(),
        settings: None,
    };
    while let Some((name, entry)) = next(&mut entries)?.filter(|(name, _)| name != SUMS) {
        call.check_cancelled()?;
        let unit = outline.manifest.unit(&name).ok_or_else(misplaced)?;
        if name == SETTINGS {
            let mut text = String::new();
            entry
                .take(MAX_TEXT)
                .read_to_string(&mut text)
                .map_err(unreadable)?;
            outline.settings = Some(text);
        }
        outline.units.insert(unit);
    }
    Ok(outline)
}

/// Read the whole archive, compare every digest and unpack what `sink` wants.
pub fn read(
    call: &Call,
    path: &Path,
    stage: &'static str,
    sink: &mut Sink<'_>,
) -> Result<Contents> {
    let mut archive = open(path)?;
    let total = path.metadata().map_or(0, |found| found.len());
    let mut meter = Meter::new(call, stage, total);
    let mut entries = archive.entries().map_err(unreadable)?.raw(true);
    let Some((name, mut entry)) = next(&mut entries)? else {
        return Err(damaged("it is empty"));
    };
    if name != MANIFEST {
        return Err(damaged("it does not start with a description"));
    }
    let (manifest, bytes) = Manifest::parse(&mut entry)?;
    let mut lines = Hashing::new(io::sink());
    let digest = rusthost_package::container::sums::sha256(&bytes);
    writeln!(lines, "{digest}  {name}").map_err(unreadable)?;
    let mut contents = Contents {
        separate_tls: false,
        manifest,
        digest: String::new(),
        files: 1,
        bytes: entry.size(),
        units: BTreeSet::new(),
    };
    let mut buffer = vec![0; BUFFER];
    let mut previous = String::new();
    let mut inventory = Inventory::default();
    loop {
        call.check_cancelled()?;
        let Some((name, mut entry)) = next(&mut entries)? else {
            return Err(damaged("its end is missing"));
        };
        if name == SUMS {
            let listed = copy(&mut entry, io::sink(), &mut buffer, &mut meter)?;
            let (_, computed, _) = lines.finish();
            if listed != computed {
                return Err(damaged("its files do not match their SHA-256 digests"));
            }
            contents.digest = computed;
            break;
        }
        // Increasing order also rules out a second entry with the same name.
        if name <= previous {
            return Err(damaged("its files are not in order"));
        }
        let unit = contents.manifest.unit(&name).ok_or_else(misplaced)?;
        let target = sink(&Item {
            name: &name,
            unit: &unit,
        })?;
        let digest = if let Some(file) = target {
            let digest = copy(&mut entry, &file, &mut buffer, &mut meter)?;
            let modified = entry.header().mtime().map_err(unreadable)?;
            if let Some(time) = SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(modified)) {
                file.set_modified(time)
                    .map_err(failed("A file could not be written"))?;
            }
            // Persist the host's read-only upload mode with the contents.
            #[cfg(unix)]
            if unit.starts_with("app-data/") && name.contains("/files/") {
                use std::os::unix::fs::PermissionsExt as _;
                file.set_permissions(fs::Permissions::from_mode(0o400))
                    .map_err(failed("The restored upload cannot be protected"))?;
            }
            file.sync_all()
                .map_err(failed("A restored file could not be synchronized"))?;
            digest
        } else {
            copy(&mut entry, io::sink(), &mut buffer, &mut meter)?
        };
        inventory.note(&name, &digest);
        writeln!(lines, "{digest}  {name}").map_err(unreadable)?;
        contents.files = contents.files.saturating_add(1);
        contents.bytes = contents.bytes.saturating_add(entry.size());
        contents.units.insert(unit);
        previous = name;
    }
    if next(&mut entries)?.is_some() {
        return Err(damaged("it goes on after its end"));
    }
    inventory.check(&contents.manifest)?;
    contents.separate_tls = inventory.cert != inventory.key;
    Ok(contents)
}

fn copy(
    entry: &mut Entry<'_, Source>,
    to: impl Write,
    buffer: &mut [u8],
    meter: &mut Meter<'_>,
) -> Result<String> {
    let mut out = Hashing::new(to);
    loop {
        let count = entry.read(buffer).map_err(unreadable)?;
        if count == 0 {
            break;
        }
        out.write_all(buffer.get(..count).unwrap_or_default())
            .map_err(failed("A file could not be written"))?;
        meter.add(count)?;
    }
    let (_, digest, size) = out.finish();
    if size != entry.size() {
        return Err(damaged("it was cut off"));
    }
    Ok(digest)
}

pub fn list(folder: &Path) -> Result<Archives> {
    let unreadable = failed("The backup folder could not be read");
    let mut found = Vec::new();
    for entry in folder.read_dir().map_err(&unreadable)? {
        let entry = entry.map_err(&unreadable)?;
        if let Ok(name) = entry.file_name().into_string()
            && !name.starts_with('.')
            && Path::new(&name).extension().is_some_and(|end| end == "tar")
            && let Ok(metadata) = entry.metadata()
            && metadata.is_file()
        {
            found.push((metadata.modified().ok(), name, metadata.len()));
        }
    }
    found.sort_unstable_by(|a, b| b.cmp(a));
    let omitted = u64::try_from(found.len().saturating_sub(MAX_LISTED)).unwrap_or(u64::MAX);
    let archives = found
        .into_iter()
        .take(MAX_LISTED)
        .map(|(_, archive, bytes)| {
            let (manifest, problem) = match manifest(&folder.join(&archive)) {
                Ok(manifest) => (Some(manifest), None),
                Err(error) => (None, Some(error.message)),
            };
            let app = manifest.as_ref().and_then(|found| found.app.as_ref());
            Listed {
                bytes,
                app: app.map(|app| app.id.to_string()),
                version: app.map(|app| app.version.to_string()),
                kind: manifest.as_ref().map(|found| found.kind),
                created: manifest.map(|found| found.created),
                problem,
                archive,
            }
        })
        .collect();
    Ok(Archives { archives, omitted })
}

/// Hosts sharing a disk may have identical data paths. Reserve and clean up
/// only this call's own file, never a partial belonging to another writer.
pub fn partial(folder: &Path) -> io::Result<(File, tempfile::TempPath)> {
    tempfile::Builder::new()
        .prefix(".rusthost-backup-")
        .suffix(".partial")
        .tempfile_in(folder)
        .map(tempfile::NamedTempFile::into_parts)
}

/// Give a finished archive a name that is free, and return it. The name leads
/// to the whole archive from the start, also if this is interrupted. The
/// unfinished name may still exist afterwards.
pub fn publish(partial: &Path, folder: &Path, wanted: &str) -> Result<String> {
    let place = |name: &str| {
        let target = folder.join(name);
        match fs::hard_link(partial, &target) {
            // Not every filesystem has second names.
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                move_new(partial, &target, &folder.join(format!(".{name}.claim")))
            }
            result => result,
        }
    };
    free_name(wanted, ".tar", place).map_err(unwritable)
}

/// Rename, but not over another file. The claim keeps out other backups that
/// use the same folder; it is hidden, so it never looks like an archive.
fn move_new(from: &Path, to: &Path, claim: &Path) -> io::Result<()> {
    drop(private_file(claim)?);
    let _claim = DropGuard::new(claim, |path| drop(remove_file(path)));
    match fs::symlink_metadata(to) {
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => fs::rename(from, to),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
#[path = "../tests/unit/archive.rs"]
mod tests;
