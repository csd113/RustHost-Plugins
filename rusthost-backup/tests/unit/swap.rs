//! An interruption at any point must leave the old data or the new data.

use std::{fs, path::Path};

use super::{CLOSED, Journal, Swap, recover};
use crate::instance::DEPLOYMENT;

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
        for (name, text) in [
            ("site/index.html", "old"),
            ("staged/site/index.html", "new"),
            ("staged/app-data/notes/owner.toml", "new"),
            (DEPLOYMENT, "old record"),
        ] {
            let path = data.join(name);
            fs::create_dir_all(path.parent().ok_or("parent")?)?;
            fs::write(path, text)?;
        }
        let swap = |live: &str, existed| Swap {
            live: live.to_owned(),
            staged: format!("staged/{live}"),
            aside: format!("backups/replaced/{live}"),
            existed,
        };
        let swaps = vec![swap("site", true), swap("app-data/notes", false)];
        let journal = Journal {
            record: Some("old record".to_owned()),
            swaps,
        };
        let path = data.join("journal.json");
        if steps >= 1 {
            journal.begin(data, &path)?;
            assert_eq!(read(data, DEPLOYMENT).as_deref(), Some(CLOSED));
        }
        // Half of the first exchange, then all of it, then the second.
        if steps == 2 {
            fs::create_dir_all(data.join("backups/replaced"))?;
            fs::rename(data.join("site"), data.join("backups/replaced/site"))?;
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

        let undone = recover(data, &path)?;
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
        let kept = read(data, &format!("backups/replaced/{DEPLOYMENT}"));
        assert_eq!(kept.as_deref(), is_new.then_some("old record"));
        assert_eq!(data.join("backups/replaced").exists(), is_new);
        assert_eq!(recover(data, &path)?, None);
    }
    Ok(())
}
