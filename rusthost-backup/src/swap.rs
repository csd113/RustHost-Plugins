//! Exchanging live data for restored data, so that it happens completely or
//! not at all. A journal says what to undo after an interruption.
//!
//! In between, `RustHost` must not serve a mixture of old and new files. It
//! keeps a site closed whose deployment record it cannot read, so such a
//! record is in place until the exchange is complete. Its replacement is the
//! moment from which the restored data counts.

use std::{fs, io, path::Path};

use serde::{Deserialize, Serialize};

use crate::{
    instance::DEPLOYMENT,
    storage::{plain, private_dir, remove_file, replace, sync_parent},
};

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

fn rename(data: &Path, from: &str, to: &str) -> io::Result<()> {
    let (from, to) = (data.join(from), data.join(to));
    if let Some(folder) = to.parent() {
        private_dir(folder)?;
    }
    fs::rename(&from, &to)?;
    sync_parent(&from)?;
    sync_parent(&to)
}

fn publish(data: &Path, record: Option<&str>) -> io::Result<()> {
    let path = data.join(DEPLOYMENT);
    record.map_or_else(
        || remove_file(&path).and_then(|()| sync_parent(&path)),
        |text| replace(&path, text),
    )
}

impl Journal {
    /// Close the site. From here on, only [`Self::commit`] or [`recover`] opens
    /// it again.
    pub fn begin(&self, data: &Path, journal: &Path) -> io::Result<()> {
        if let Some(folder) = data.join(DEPLOYMENT).parent() {
            private_dir(folder)?;
        }
        replace(journal, &serde_json::to_string(self)?)?;
        publish(data, Some(CLOSED))
    }

    pub fn exchange(&self, data: &Path) -> io::Result<()> {
        for swap in &self.swaps {
            if swap.existed {
                rename(data, &swap.live, &swap.aside)?;
            }
            rename(data, &swap.staged, &swap.live)?;
        }
        Ok(())
    }

    /// Open the site with the restored record.
    pub fn commit(data: &Path, journal: &Path, record: Option<&str>) -> io::Result<()> {
        publish(data, record)?;
        remove_file(journal)?;
        sync_parent(journal)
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
        for swap in &self.swaps {
            // Only what is empty again, and never the folder of all backups.
            for folder in Path::new(&swap.aside)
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

/// End an interrupted restore. Returns whether the old data is back, or `None`
/// if there was nothing to do.
pub fn recover(data: &Path, journal: &Path) -> io::Result<Option<bool>> {
    let text = match fs::read_to_string(journal) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        text => text?,
    };
    let found: Journal = serde_json::from_str(&text)?;
    let record = match fs::read_to_string(data.join(DEPLOYMENT)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        record => Some(record?),
    };
    let was_undone = if record.as_deref() == Some(CLOSED) {
        found.roll_back(data)?;
        true
    } else {
        // Before the site was closed nothing had moved. After the commit
        // everything had, and only the journal is left over.
        let mut moved = 0_usize;
        for swap in &found.swaps {
            moved += usize::from(plain(&data.join(&swap.staged))?.is_none());
        }
        if moved != 0 && moved != found.swaps.len() {
            return Err(io::Error::other(
                "the deployment record was changed during the interruption",
            ));
        }
        moved == 0
    };
    remove_file(journal)?;
    sync_parent(journal)?;
    Ok(Some(was_undone))
}

#[cfg(test)]
#[path = "../tests/unit/swap.rs"]
mod tests;
