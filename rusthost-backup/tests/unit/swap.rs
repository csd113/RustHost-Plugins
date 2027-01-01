//! An interruption at any point must leave the old data or the new data.

use std::{fs, path::Path};

use super::{CLOSED, Journal, STAGED_PREFIX, Swap, recover};
use crate::instance::{DEPLOYMENT, Instance};
use rusthost_plugin::protocol::BackupContext;

type Test = Result<(), Box<dyn std::error::Error>>;

fn read(data: &Path, name: &str) -> Option<String> {
    fs::read_to_string(data.join(name)).ok()
}

/// A kill cannot be timed from outside, so stop after every step in turn.
#[test]
fn interruptions_are_undone_or_completed() -> Test {
    for steps in 0..=5 {
        let temp = tempfile::tempdir()?;
        let data = temp.path();
        let host = BackupContext {
            data_dir: data.to_owned(),
            settings_path: data.join("custom.toml"),
            site_root: data.join("site"),
            stopped: true,
            engine_version: "0.1.0".into(),
        };
        let at = Instance {
            host: &host,
            data,
            state: data,
        };
        for (name, text) in [
            ("site/index.html", "old"),
            (&format!("{STAGED_PREFIX}site/index.html"), "new"),
            (&format!("{STAGED_PREFIX}app-data/notes/owner.toml"), "new"),
            (DEPLOYMENT, "old record"),
        ] {
            let path = data.join(name);
            fs::create_dir_all(path.parent().ok_or("parent")?)?;
            fs::write(path, text)?;
        }
        let swap = |live: &str, existed| Swap {
            live: live.to_owned(),
            staged: format!("{STAGED_PREFIX}{live}"),
            aside: format!("backups/replaced-20260101T000000Z/{live}"),
            existed,
        };
        let swaps = vec![swap("site", true), swap("app-data/notes", false)];
        let journal = Journal {
            record: Some("old record".to_owned()),
            swaps,
        };
        let path = data.join("journal.json");
        if steps >= 1 {
            journal.begin(&at, &path)?;
            assert_eq!(read(data, DEPLOYMENT).as_deref(), Some(CLOSED));
        }
        // Half of the first exchange, then all of it, then the second.
        if steps == 2 {
            fs::create_dir_all(data.join("backups/replaced-20260101T000000Z"))?;
            fs::rename(
                data.join("site"),
                data.join("backups/replaced-20260101T000000Z/site"),
            )?;
        }
        if steps == 3 {
            let first = Journal {
                record: None,
                swaps: journal.swaps.iter().take(1).cloned().collect(),
            };
            first.exchange(data, None)?;
        }
        if steps >= 4 {
            journal.exchange(data, Some("new record"))?;
        }
        if steps == 5 {
            // Complete except for the journal.
            fs::write(data.join(DEPLOYMENT), "new record")?;
        }
        if steps == 4 {
            // Validate every entry before reversing even the last move.
            let mut inconsistent = journal.clone();
            let first = inconsistent.swaps.first_mut().ok_or("missing first swap")?;
            first.aside = "backups/other/site".to_owned();
            fs::write(&path, serde_json::to_vec(&inconsistent)?)?;
            assert!(recover(&at, &path).is_err());
            assert!(data.join("app-data/notes").exists());
            assert_eq!(read(data, DEPLOYMENT).as_deref(), Some(CLOSED));
            fs::write(&path, serde_json::to_vec(&journal)?)?;
        }

        let undone = recover(&at, &path)?;
        let is_new = steps == 5;
        assert_eq!(undone, (steps > 0).then_some(!is_new), "step {steps}");
        let (text, record) = if is_new {
            ("new", "new record")
        } else {
            ("old", "old record")
        };
        assert_eq!(read(data, "site/index.html").as_deref(), Some(text));
        assert_eq!(read(data, DEPLOYMENT).as_deref(), Some(record));
        assert_eq!(data.join("app-data/notes").exists(), is_new);
        // Set aside with the data that it belongs to, or not at all.
        let kept = read(
            data,
            &format!("backups/replaced-20260101T000000Z/{DEPLOYMENT}"),
        );
        assert_eq!(kept.as_deref(), is_new.then_some("old record"));
        assert_eq!(
            data.join("backups/replaced-20260101T000000Z").exists(),
            is_new
        );
        assert_eq!(recover(&at, &path)?, None);
    }
    Ok(())
}
