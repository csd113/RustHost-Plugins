//! What only other systems and disks reach through the program itself.

use std::{fs, io};

use super::{fits_windows, move_new, partial, publish};

#[test]
fn names_that_windows_changes_or_refuses_are_found() {
    for name in [
        "site/index.html",
        "site/console/com10.txt",
        "site/.well-known/a b",
    ] {
        assert!(fits_windows(name), "{name}");
    }
    for name in [
        "site/12:30.html",
        r"site/a\b",
        "site/aux.css",
        "site/COM1/a",
        "site/a./b",
    ] {
        assert!(!fits_windows(name), "{name}");
    }
}

/// On a disk without second names, a rename would replace another archive.
#[test]
fn an_archive_is_never_moved_over_another() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let [partial, target, claim] =
        ["partial", "a.tar", ".a.tar.claim"].map(|n| temp.path().join(n));
    fs::write(&partial, "new")?;
    fs::write(&target, "earlier")?;
    let refused = move_new(&partial, &target, &claim).map_err(|error| error.kind());
    assert_eq!(refused, Err(io::ErrorKind::AlreadyExists));
    assert_eq!(fs::read_to_string(&target)?, "earlier");
    fs::remove_file(&target)?;
    move_new(&partial, &target, &claim)?;
    assert_eq!(fs::read_to_string(&target)?, "new");
    assert_eq!(fs::read_dir(temp.path())?.count(), 1);
    Ok(())
}

#[test]
fn shared_destination_isolates_concurrent_writers() -> io::Result<()> {
    use std::io::Write as _;
    let disk = tempfile::tempdir()?;
    let (mut first, one) = partial(disk.path())?;
    first.write_all(b"first")?;
    let (mut second, two) = partial(disk.path())?;
    second.write_all(b"second")?;
    drop((first, second));
    let name =
        publish(&two, disk.path(), "site").map_err(|error| io::Error::other(error.message))?;
    drop(two);
    assert_eq!(fs::read(&one)?, b"first");
    drop(one);
    assert_eq!(fs::read(disk.path().join(name))?, b"second");
    assert_eq!(fs::read_dir(disk.path())?.count(), 1);
    Ok(())
}
