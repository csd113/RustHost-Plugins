//! Exchanging live data for restored data, so that it happens completely or
//! not at all. A journal says what to undo after an interruption.
//!
//! In between, `RustHost` must not serve a mixture of old and new files. It
//! keeps a site closed whose deployment record it cannot read, so such a
//! record is in place until the exchange is complete. Its replacement is the
//! moment from which the restored data counts.

use std::{fs, io, io::Write as _, path::Path};

use rusthost_package::id::PackageId;
use serde::{Deserialize, Serialize};

use crate::{
    archive::{DEV_TLS, MANUAL_CERT, MANUAL_KEY},
    failed,
    instance::{BACKUPS, Config, DEPLOYMENT, Instance, SETTINGS},
    refuse,
    storage::{
        inside, overlap, plain, private_dir, private_file, read_text, remove_file, replace,
        sync_parent,
    },
};

pub const STAGED_PREFIX: &str = concat!("plugins/", env!("CARGO_PKG_NAME"), "/state/staged/");

/// Every part is exchanged on its own, so no place may be inside another one,
/// or be something that the exchange itself needs.
pub fn check_places<'a>(data: &Path, moves: impl Iterator<Item = &'a str>) -> crate::Result<()> {
    let own = format!("plugins/{}/state", env!("CARGO_PKG_NAME"));
    let place =
        |name: &str| inside(data, name).map_err(failed("The current data cannot be replaced"));
    let mut taken = Vec::new();
    for name in [BACKUPS, "runtime/app", &own] {
        taken.push((name, place(name)?));
    }
    for live in moves {
        let path = place(live)?;
        if let Some((other, _)) = taken.iter().find(|(_, other)| overlap(other, &path)) {
            return Err(refuse(format!(
                "nothing was changed, because `{live}` and `{other}` in the data folder overlap; \
                 give the site and each file of [tls.manual_cert] a place of its own in \
                 settings.toml, or restore without that part"
            )));
        }
        taken.push((live, path));
    }
    Ok(())
}

const CLOSED: &str = "# A restore was interrupted. Stop RustHost and run:
#   rusthost-engine plugin call rusthost-backup.recover
state = \"restoring\"
";

/// One folder or file. The paths are relative to the data folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Swap {
    pub live: String,
    pub staged: String,
    pub aside: String,
    /// Whether there was anything to set aside.
    pub existed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    /// The text of the deployment record from before. `None` for a static site.
    pub record: Option<String>,
    pub swaps: Vec<Swap>,
}

/// Create the folders that a place is in, so that they last like the place.
fn prepare(data: &Path, place: &str) -> io::Result<()> {
    let folders = || {
        let folders = Path::new(place).ancestors().skip(1);
        folders.take_while(|folder| !folder.as_os_str().is_empty())
    };
    if let Some(folder) = folders().next() {
        private_dir(&data.join(folder))?;
    }
    folders().try_for_each(|folder| sync_parent(&data.join(folder)))
}

fn rename(data: &Path, from: &str, to: &str) -> io::Result<()> {
    prepare(data, to)?;
    let (from, to) = (data.join(from), data.join(to));
    fs::rename(&from, &to)?;
    sync_parent(&from)?;
    sync_parent(&to)
}

pub fn publish(data: &Path, record: Option<&str>) -> io::Result<()> {
    let path = data.join(DEPLOYMENT);
    record.map_or_else(
        || remove_file(&path).and_then(|()| sync_parent(&path)),
        |text| replace(&path, text),
    )
}

fn read_record(data: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(data.join(DEPLOYMENT)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        record => record.map(Some),
    }
}

impl Journal {
    /// Recheck the whole plan before touching a single path. During recovery the
    /// intended settings may still be staged or may already have moved live.
    fn validate(&self, data: &Path) -> io::Result<()> {
        let invalid = || io::Error::other("invalid restore journal paths");
        inside(data, DEPLOYMENT)?;
        check_places(data, self.swaps.iter().map(|swap| swap.live.as_str()))
            .map_err(|error| io::Error::other(error.message))?;
        let first = self.swaps.first().ok_or_else(invalid)?;
        let root = first
            .aside
            .strip_suffix(&first.live)
            .and_then(|s| s.strip_suffix('/'))
            .filter(|s| {
                s.strip_prefix("backups/replaced-").is_some_and(|stamp| {
                    !stamp.is_empty()
                        && stamp
                            .bytes()
                            .all(|b| b.is_ascii_digit() || matches!(b, b'T' | b'Z' | b'-'))
                })
            })
            .ok_or_else(invalid)?;
        inside(data, &format!("{root}/{DEPLOYMENT}"))?;
        let mut settings = data.join(SETTINGS);
        if self.swaps.iter().any(|swap| swap.live == SETTINGS) {
            let staged = inside(data, &format!("{STAGED_PREFIX}{SETTINGS}"))?;
            if plain(&staged)?.is_some() {
                settings = staged;
            }
        }
        let text = read_text(&settings, "The restore settings")
            .map_err(|error| io::Error::other(error.message))?;
        let config = Config::parse(&text.unwrap_or_default())
            .map_err(|error| io::Error::other(error.message))?;
        for swap in &self.swaps {
            inside(data, &swap.staged)?;
            inside(data, &swap.aside)?;
            let unit = swap
                .staged
                .strip_prefix(STAGED_PREFIX)
                .ok_or_else(invalid)?;
            if swap.aside != format!("{root}/{}", swap.live)
                || !valid_destination(&config, unit, &swap.live)
            {
                return Err(invalid());
            }
        }
        Ok(())
    }

    /// Close the site. From here on, only [`publish`] or [`recover`] opens
    /// it again.
    pub fn begin(&self, data: &Path, journal: &Path) -> io::Result<()> {
        self.validate(data)?;
        prepare(data, DEPLOYMENT)?;
        replace(journal, &serde_json::to_string(self)?)?;
        publish(data, Some(CLOSED))
    }

    /// Where the old record goes: next to everything else that is set aside,
    /// and laid out like it.
    fn kept_record(&self) -> Option<String> {
        let first = self.swaps.first()?;
        let aside = first.aside.strip_suffix(&first.live)?;
        Some(format!("{aside}{DEPLOYMENT}"))
    }

    /// Set the old data aside and put the restored data in its place. `record`
    /// is the one that [`publish`] will install.
    pub fn exchange(&self, data: &Path, record: Option<&str>) -> io::Result<()> {
        let sets_aside =
            self.record.as_deref() != record || self.swaps.iter().any(|swap| swap.existed);
        // First, so there is no commit without it.
        if sets_aside && let Some((text, place)) = self.record.as_ref().zip(self.kept_record()) {
            prepare(data, &place)?;
            let path = data.join(place);
            let mut file = private_file(&path)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            sync_parent(&path)?;
        }
        for swap in &self.swaps {
            if swap.existed {
                rename(data, &swap.live, &swap.aside)?;
            }
            rename(data, &swap.staged, &swap.live)?;
        }
        Ok(())
    }

    /// Whether the restored data counts.
    pub fn is_complete(&self, data: &Path) -> io::Result<bool> {
        if read_record(data)?.as_deref() == Some(CLOSED) {
            return Ok(false);
        }
        // Before the site was closed nothing had moved. After the commit
        // everything had, and only the journal is left over.
        let mut moved = 0_usize;
        for swap in &self.swaps {
            moved += usize::from(plain(&data.join(&swap.staged))?.is_none());
        }
        if moved != 0 && moved != self.swaps.len() {
            return Err(io::Error::other(
                "the deployment record was changed during the interruption",
            ));
        }
        Ok(moved != 0)
    }

    /// Every step looks at what is there, so this can itself be interrupted.
    fn roll_back(&self, data: &Path) -> io::Result<()> {
        for swap in self.swaps.iter().rev() {
            let is_there = |path: &str| plain(&data.join(path)).map(|found| found.is_some());
            if swap.existed && !is_there(&swap.aside)? {
                // Not reached, or already undone.
                continue;
            }
            if is_there(&swap.live)? && !is_there(&swap.staged)? {
                rename(data, &swap.live, &swap.staged)?;
            }
            if swap.existed {
                rename(data, &swap.aside, &swap.live)?;
            }
        }
        let kept = self.record.as_ref().and_then(|_| self.kept_record());
        if let Some(place) = &kept {
            remove_file(&data.join(place))?;
        }
        for place in self.swaps.iter().map(|swap| &swap.aside).chain(&kept) {
            // Only what is empty again, and never the folder of all backups.
            for folder in Path::new(place)
                .ancestors()
                .skip(1)
                .take_while(|folder| folder.components().count() > 1)
            {
                if fs::remove_dir(data.join(folder)).is_err() {
                    break;
                }
            }
        }
        publish(data, self.record.as_deref())
    }
}

fn valid_destination(config: &Config, unit: &str, live: &str) -> bool {
    match unit {
        "site" => live == config.site(),
        MANUAL_CERT | MANUAL_KEY => config.manual_cert().is_ok_and(|paths| {
            paths.is_some_and(|[cert, key]| live == if unit == MANUAL_CERT { cert } else { key })
        }),
        _ if unit != live => false,
        SETTINGS | DEV_TLS => true,
        _ if unit == Instance::onion_unit() => true,
        _ => unit
            .strip_prefix("app-data/")
            .or_else(|| {
                unit.strip_prefix("plugins/")?
                    .strip_suffix("/settings.toml")
            })
            .is_some_and(|id| id.parse::<PackageId>().is_ok()),
    }
}

pub fn finish(journal: &Path) -> io::Result<()> {
    remove_file(journal)?;
    sync_parent(journal)
}

/// End an interrupted restore. Returns whether the old data is back, or `None`
/// if there was nothing to do.
pub fn recover(data: &Path, journal: &Path) -> io::Result<Option<bool>> {
    plain(journal)?;
    let text = match fs::read_to_string(journal) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        text => text?,
    };
    let found: Journal = serde_json::from_str(&text)?;
    found.validate(data)?;
    let was_undone = !found.is_complete(data)?;
    // Otherwise the site was not closed yet, or is open again.
    if read_record(data)?.as_deref() == Some(CLOSED) {
        found.roll_back(data)?;
    } else {
        // Retry a possibly interrupted deployment-directory sync before cleanup.
        sync_parent(&data.join(DEPLOYMENT))?;
    }
    finish(journal)?;
    Ok(Some(was_undone))
}

#[cfg(test)]
#[path = "../tests/unit/swap.rs"]
mod tests;
