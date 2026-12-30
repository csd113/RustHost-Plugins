//! Backups and restores of synthetic installations through the real program.

mod support;

use std::{
    fmt::Write as _,
    fs::{self, File},
    path::Path,
};

use rusqlite::Connection;
use rusthost_package::container::sums::sha256;
use serde_json::{Value, json};
use support::{Data, Test, refused, text};

const DEPLOYMENT: &str = "runtime/app/deployment.toml";
const RECORD: &str = "state = \"active\"\n\n[app]\nid = \"guests\"\nversion = \"1.2.0\"\nschema = 1\n\
                      capabilities = []\n\n[app.plugins.thing]\nversion = \"^0.1\"\n\n\
                      [app.declaration]\nhas_handler = false\n";
const UPLOAD: &str = "f_00000000000000000000000000000001";
const ERASED: &str = "f_00000000000000000000000000000002";

#[test]
fn static_site_comes_back_after_confirmation() -> Test {
    let data = Data::new()?;
    let long = format!("site/{}/{}.txt", "d".repeat(90), "n".repeat(90));
    data.write(&long, "long name")?;
    data.write("outside", "private")?;
    fs::hard_link(data.path("outside"), data.path("site/second-name"))?;
    let made = data.call("create", json!({}))??;
    assert_eq!(made.get("skipped"), Some(&json!(1)));
    let archive = text(&made, "archive")?;
    data.write("site/index.html", "changed")?;
    data.write("site/new.html", "new")?;

    let named = json!({ "archive": archive });
    assert_eq!(refused(data.call("restore", named))?, "invalid-arguments");
    let wrong = json!({ "archive": archive, "confirm": "000000000000" });
    assert_eq!(refused(data.call("restore", wrong))?, "invalid-arguments");
    assert_eq!(data.read("site/index.html")?, "changed");

    let restored = data.restore(archive)?;
    assert_eq!(data.read("site/index.html")?, "original");
    assert_eq!(data.read(&long)?, "long name");
    assert!(!data.path("site/new.html").exists());
    assert!(!data.path("site/second-name").exists());
    let aside = text(&restored, "replaced")?;
    assert_eq!(data.read(&format!("{aside}/site/new.html"))?, "new");

    Ok(())
}

/// Every operation has to refuse, or one of them still uses public archives.
#[test]
fn no_operation_uses_a_public_backup_folder() -> Test {
    let data = Data::new()?;
    let archive = data.create(json!({}))?;
    let refuses = |destination: &Path| -> Test {
        for operation in ["status", "list", "create"] {
            let outcome = data.call_to(destination, operation, json!({}));
            assert_eq!(refused(outcome)?, "invalid-arguments", "{operation}");
        }
        for operation in ["inspect", "verify", "preview", "restore"] {
            let outcome = data.call_to(destination, operation, json!({ "archive": archive }));
            assert_eq!(refused(outcome)?, "invalid-arguments", "{operation}");
        }
        Ok(())
    };
    // Where the server or RustHost itself could expose or remove it.
    refuses(&data.path("site"))?;
    // RustHost accepts a site with the name of the backup folder.
    data.write("settings.toml", "[site]\ndirectory = \"backups\"\n")?;
    refuses(Path::new(""))?;
    data.write("settings.toml", "[site]\ndirectory = \"site\"\n")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let shared = tempfile::tempdir()?;
        for folder in [data.path("backups"), shared.path().to_owned()] {
            fs::set_permissions(folder, fs::Permissions::from_mode(0o755))?;
        }
        refuses(Path::new(""))?;
        refuses(shared.path())?;
    }
    assert_eq!(fs::read_dir(data.path("backups"))?.count(), 1);
    assert_eq!(data.read("site/index.html")?, "original");
    Ok(())
}

/// Neither an unrelated settings file nor a directory inferred from it is authoritative.
#[test]
fn resolved_site_and_settings_control_the_exchange() -> Test {
    let mut data = Data::new()?;
    data.site = data.path("managed");
    data.settings = data.path("config/chosen.toml");
    data.write("managed/private/code", "selected")?;
    data.write("settings.toml", "invalid =")?;
    data.write("config/chosen.toml", "[site]\ndirectory = \"managed\"\n")?;
    let archive = data.create(json!({}))?;
    data.write("managed/private/code", "changed")?;
    data.write("config/chosen.toml", "")?;
    data.restore(&archive)?;
    assert_eq!(data.read("managed/private/code")?, "selected");
    assert_eq!(data.read("site/index.html")?, "original");

    let args = json!({ "archive": archive, "include": ["settings"] });
    let preview = data.call("preview", args)??;
    let confirm = text(&preview, "confirmation")?;
    let args = json!({ "archive": archive, "include": ["settings"], "confirm": confirm });
    data.call("restore", args.clone())??;
    assert!(data.read("config/chosen.toml")?.contains("managed"));
    assert_eq!(data.read("settings.toml")?, "invalid =");

    let outside = tempfile::tempdir()?;
    data.settings = outside.path().join("external.toml");
    fs::write(&data.settings, "external = true")?;
    assert_eq!(
        refused(data.call("preview", args.clone()))?,
        "invalid-arguments"
    );
    assert_eq!(refused(data.call("restore", args))?, "invalid-arguments");
    assert_eq!(fs::read_to_string(&data.settings)?, "external = true");

    data.site = outside.path().join("entire-site");
    let private = data.site.join("private");
    fs::create_dir_all(&private)?;
    assert_eq!(
        refused(data.call_to(&private, "status", json!({})))?,
        "invalid-arguments"
    );
    assert_eq!(
        refused(data.call("preview", json!({"archive": archive})))?,
        "invalid-arguments"
    );
    Ok(())
}

/// The second of two overlapping parts would replace the first one, and what
/// was set aside for it.
#[test]
fn overlapping_places_are_refused_before_unpacking() -> Test {
    let dev = "runtime/tls/dev/self-signed.pem";
    for place in [
        "site/own.pem",
        dev,
        "runtime/backup.lock",
        "runtime/instance.lock",
        "runtime/app/restore.toml",
    ] {
        let data = Data::new()?;
        data.write(dev, "development")?;
        data.write(place, "current")?;
        let tls = format!("[tls.manual_cert]\ncert_path = \"{place}\"\nkey_path = \"{place}\"\n");
        data.write("certs/safe.pem", "synthetic")?;
        data.write(
            "settings.toml",
            "[tls.manual_cert]\ncert_path = \"certs/safe.pem\"\nkey_path = \"certs/safe.pem\"\n",
        )?;
        let archive = data.create(json!({ "include": ["tls"] }))?;
        data.write("settings.toml", tls)?;
        if place.starts_with("site/") {
            assert_eq!(
                refused(data.call("create", json!({})))?,
                "invalid-arguments"
            );
            assert_eq!(
                refused(data.call("preview", json!({"archive": archive})))?,
                "invalid-arguments"
            );
        }
        // Refused for the places, before anyone looks at the confirmation.
        let args = json!({ "archive": archive, "include": ["tls"], "confirm": "000000000000" });
        let Err(error) = data.call("restore", args)? else {
            return Err("this should have failed".into());
        };
        assert!(error.message.contains("overlap"), "{}", error.message);
        assert_eq!(data.read(place)?, "current");
        assert!(!data.path("plugins/rusthost-backup/state/staged").exists());
        // A site containing a key cannot be exchanged even without TLS.
        if place.starts_with("site/") {
            data.write("settings.toml", "")?;
        }
        data.restore(&archive)?;
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn restore_refuses_a_relocated_parent_before_writing() -> Test {
    let data = Data::new()?;
    data.write(
        "settings.toml",
        "[tls.manual_cert]\ncert_path = \"certs/a.pem\"\nkey_path = \"certs/a.pem\"\n",
    )?;
    data.write("certs/a.pem", "archived")?;
    let archive = data.create(json!({"include": ["tls"]}))?;
    let elsewhere = tempfile::tempdir()?;
    fs::rename(data.path("certs"), elsewhere.path().join("certs"))?;
    std::os::unix::fs::symlink(elsewhere.path().join("certs"), data.path("certs"))?;
    let args = json!({"archive": archive, "include": ["tls"]});
    assert_eq!(refused(data.call("preview", args))?, "internal");
    Ok(())
}

/// An application with a committed row that is still in the write-ahead log.
fn application(data: &Data) -> Test<Connection> {
    data.write(
        "site/app.toml",
        "format = 1\nid = \"guests\"\nname = \"Guests\"\nversion = \"1.2.0\"\n\
         description = \"Synthetic\"\nlicense = \"MIT\"\n",
    )?;
    fs::remove_file(data.path("site/index.html"))?;
    data.write("site/public/index.html", "guests")?;
    data.write(DEPLOYMENT, RECORD)?;
    data.write(
        "app-data/guests/owner.toml",
        "id = \"guests\"\nversion = \"1.2.0\"\n",
    )?;
    data.write("app-data/guests/secrets.toml", "key = \"synthetic\"\n")?;
    data.write(&format!("app-data/guests/files/{UPLOAD}"), "upload")?;
    let database = Connection::open(data.path("app-data/guests/database.sqlite"))?;
    database.execute_batch(&format!(
        "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
         CREATE TABLE _rusthost_files (id TEXT PRIMARY KEY, size INTEGER NOT NULL,
             media TEXT NOT NULL, created INTEGER NOT NULL, deleted INTEGER NOT NULL DEFAULT 0);
         INSERT INTO _rusthost_files VALUES ('{UPLOAD}', 6, 'text/plain', 0, 0);
         INSERT INTO _rusthost_files VALUES ('{ERASED}', 6, 'text/plain', 0, 1);
         CREATE TABLE guests (name TEXT);
         INSERT INTO guests VALUES ('committed');"
    ))?;
    Ok(database)
}

fn guests(data: &Data) -> Test<String> {
    let database = Connection::open(data.path("app-data/guests/database.sqlite"))?;
    Ok(
        database.query_row("SELECT group_concat(name) FROM guests", [], |row| {
            row.get(0)
        })?,
    )
}

#[test]
fn application_moves_with_consistent_data() -> Test {
    let data = Data::new()?;
    let database = application(&data)?;
    // A writer in the middle of a transaction.
    database.execute_batch("BEGIN IMMEDIATE; INSERT INTO guests VALUES ('uncommitted');")?;
    let archive = data.create(json!({}))?;
    let secret = data.create(json!({ "target": "guests", "include": ["app-secrets"] }))?;
    database.execute_batch("COMMIT;")?;
    drop(database);

    let mut other = Data::new()?;
    // Creates the private backup folder.
    other.call("status", json!({}))??;
    for name in [&archive, &secret] {
        let name = format!("backups/{name}");
        fs::copy(data.path(&name), other.path(&name))?;
    }
    let restored = other.restore(&archive)?;
    assert_eq!(restored.get("missing_plugins"), Some(&json!(["thing"])));
    assert_eq!(text(&restored, "app_secrets")?, "not-available");
    assert_eq!(other.read(DEPLOYMENT)?, RECORD);
    assert_eq!(other.read("site/public/index.html")?, "guests");
    assert_eq!(guests(&other)?, "committed");
    let uploads = other.path("app-data/guests/files");
    assert_eq!(fs::read_to_string(uploads.join(UPLOAD))?, "upload");
    assert_eq!(fs::read_dir(uploads)?.count(), 1);
    assert!(!other.path("app-data/guests/secrets.toml").exists());

    // Data alone must not go under an installed application.
    let only_data = json!({ "archive": secret });
    assert_eq!(refused(other.call("preview", only_data))?, "incompatible");
    // Without one it can, and the site stays as it is.
    fs::remove_file(other.path(DEPLOYMENT))?;
    other.write("settings.toml", "[site]\ndirectory = \"other\"\n")?;
    other.site = other.path("other");
    let redirected = json!({"archive": secret, "include": ["settings"]});
    assert_eq!(refused(other.call("preview", redirected))?, "incompatible");
    other.restore(&secret)?;
    assert!(other.read("settings.toml")?.contains("other"));
    other.write("settings.toml", "")?;
    other.site = other.path("site");
    assert_eq!(
        other.read("app-data/guests/secrets.toml")?,
        "key = \"synthetic\"\n"
    );
    assert!(!other.path(DEPLOYMENT).exists());
    // A later archive without secrets keeps the current ones.
    let kept = other.restore(&archive)?;
    assert_eq!(text(&kept, "app_secrets")?, "kept-current");
    assert_eq!(
        other.read("app-data/guests/secrets.toml")?,
        "key = \"synthetic\"\n"
    );

    // Someone else's data is not replaced by an application with the same ID.
    let key = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    let owner = format!("id = \"guests\"\nversion = \"1.2.0\"\npublisher = \"{key}\"\n");
    other.write("app-data/guests/owner.toml", owner)?;
    let named = json!({ "archive": archive });
    assert_eq!(refused(other.call("preview", named))?, "incompatible");
    Ok(())
}

/// An archive with valid digests and any entries.
fn forge(format: u32, entries: &[(&str, tar::EntryType)]) -> Test<Vec<u8>> {
    forge_manifest(
        &json!({
            "format": format, "created": "", "kind": "static", "plugins": [], "sensitive": [],
        }),
        entries,
    )
}

fn forge_manifest(manifest: &Value, entries: &[(&str, tar::EntryType)]) -> Test<Vec<u8>> {
    let manifest = manifest.to_string();
    let mut out = tar::Builder::new(Vec::new());
    let mut sums = format!("{}  backup.json\n", sha256(manifest.as_bytes()));
    let mut add = |name: &str, kind, content: &str| -> Test {
        let mut header = tar::Header::new_gnu();
        // Written directly, because the library refuses unsafe names.
        let field = &mut header.as_old_mut().name;
        for (to, from) in field.iter_mut().zip(name.bytes()) {
            *to = from;
        }
        header.set_entry_type(kind);
        if kind == tar::EntryType::Symlink {
            header.set_link_name("/")?;
        }
        header.set_size(content.len().try_into()?);
        header.set_cksum();
        Ok(out.append(&header, content.as_bytes())?)
    };
    add("backup.json", tar::EntryType::Regular, &manifest)?;
    for (name, kind) in entries {
        add(name, *kind, "")?;
        writeln!(sums, "{}  {name}", sha256(b""))?;
    }
    add("SHA256SUMS", tar::EntryType::Regular, &sums)?;
    Ok(out.into_inner()?)
}

#[test]
fn required_files_are_checked_before_publication_and_verification() -> Test {
    let data = Data::new()?;
    drop(application(&data)?);
    fs::remove_file(data.path("app-data/guests/owner.toml"))?;
    assert_eq!(
        refused(data.call("create", json!({})))?,
        "invalid-arguments"
    );
    assert_eq!(fs::read_dir(data.path("backups"))?.count(), 0);

    let manifest = json!({
        "format": 1, "created": "", "kind": "app-data", "plugins": [], "sensitive": [],
        "app": {"id": "guests", "version": "1.2.0", "plugins": []}
    });
    data.write("backups/incomplete.tar", forge_manifest(&manifest, &[])?)?;
    let args = json!({"archive": "incomplete.tar"});
    assert_eq!(
        refused(data.call("verify", args.clone()))?,
        "unsupported-input"
    );
    for extra in ["app-secrets", "onion-identity", "tls"] {
        let manifest = json!({
            "format": 1, "created": "", "kind": "app-data", "plugins": [], "sensitive": [extra],
            "app": {"id": "guests", "version": "1.2.0", "plugins": []}
        });
        data.write(
            "backups/incomplete.tar",
            forge_manifest(
                &manifest,
                &[("app-data/guests/owner.toml", tar::EntryType::Regular)],
            )?,
        )?;
        assert_eq!(
            refused(data.call("verify", args.clone()))?,
            "unsupported-input"
        );
    }
    Ok(())
}

#[test]
fn unusable_archives_change_nothing() -> Test {
    use tar::EntryType::{Regular, Symlink};

    let data = Data::new()?;
    let good = fs::read(data.path("backups").join(data.create(json!({}))?))?;
    let at = good
        .windows(8)
        .position(|found| found == b"original")
        .ok_or("content")?;
    let mut flipped = good.clone();
    *flipped.get_mut(at).ok_or("content")? ^= 1;
    let cut = good.get(..at + 100).ok_or("cut")?.to_vec();
    let bad = "unsupported-input";
    let cases = [
        ("flipped", flipped, bad),
        ("cut", cut, bad),
        ("later-format", forge(2, &[])?, "incompatible"),
        ("escape", forge(1, &[("site/../../escaped", Regular)])?, bad),
        ("absolute", forge(1, &[("/site/a", Regular)])?, bad),
        ("link", forge(1, &[("site/a", Symlink)])?, bad),
        (
            "twice",
            forge(1, &[("site/a", Regular), ("site/a", Regular)])?,
            bad,
        ),
        (
            "program",
            forge(1, &[("plugins/thing/package/bin/thing", Regular)])?,
            bad,
        ),
        (
            "undeclared",
            forge(1, &[("runtime/tls/dev/self-signed.pem", Regular)])?,
            bad,
        ),
    ];
    // The forged form itself is fine, so each case fails for its own reason.
    data.write("backups/fine.tar", forge(1, &[("site/a", Regular)])?)?;
    data.call("verify", json!({ "archive": "fine.tar" }))??;
    for (name, bytes, code) in cases {
        data.write(&format!("backups/{name}.tar"), bytes)?;
        let args = json!({ "archive": format!("{name}.tar"), "confirm": "000000000000" });
        assert_eq!(refused(data.call("restore", args))?, code, "{name}");
        assert_eq!(data.read("site/index.html")?, "original");
        assert!(!data.path("plugins/rusthost-backup/state/staged").exists());
    }
    let listed = data.call("list", json!({}))??;
    let count = listed
        .get("archives")
        .and_then(Value::as_array)
        .map(Vec::len);
    assert_eq!(count, Some(11));
    Ok(())
}

#[test]
fn cancelled_work_leaves_nothing_behind() -> Test {
    let data = Data::new()?;
    // Large enough that the message arrives in the middle.
    File::create(data.path("site/large"))?.set_len(256 << 20)?;
    let outcome = data.cancel_at("Writing the archive", "create", json!({}));
    assert_eq!(refused(outcome)?, "cancelled");
    assert_eq!(fs::read_dir(data.path("backups"))?.count(), 0);

    let archive = data.create(json!({}))?;
    data.write("site/index.html", "changed")?;
    let preview = data.call("preview", json!({ "archive": archive }))??;
    let args = json!({ "archive": archive, "confirm": text(&preview, "confirmation")? });
    let outcome = data.cancel_at("Unpacking", "restore", args);
    assert_eq!(refused(outcome)?, "cancelled");
    assert_eq!(data.read("site/index.html")?, "changed");
    assert!(!data.path("plugins/rusthost-backup/state/staged").exists());
    assert_eq!(fs::read_dir(data.path("backups"))?.count(), 1);
    Ok(())
}

#[cfg(unix)]
#[test]
fn failed_or_untimely_restore_keeps_the_site() -> Test {
    use std::os::unix::fs::PermissionsExt as _;

    let mut data = Data::new()?;
    drop(application(&data)?);
    let archive = data.create(json!({}))?;
    data.write("site/public/index.html", "changed")?;
    data.write("app-data/guests/settings.toml", "changed = true\n")?;
    let preview = data.call("preview", json!({ "archive": archive }))??;
    let args = json!({ "archive": archive, "confirm": text(&preview, "confirmation")? });

    // The application's data can be exchanged, and the site then cannot.
    let root = data.path("");
    fs::set_permissions(&root, fs::Permissions::from_mode(0o500))?;
    let outcome = data.call("restore", args.clone());
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
    assert_eq!(refused(outcome)?, "internal");

    data.stopped = false;
    assert_eq!(refused(data.call("restore", args))?, "unavailable");

    assert_eq!(data.read("site/public/index.html")?, "changed");
    assert_eq!(
        data.read("app-data/guests/settings.toml")?,
        "changed = true\n"
    );
    assert_eq!(data.read(DEPLOYMENT)?, RECORD);
    assert_eq!(guests(&data)?, "committed");
    assert_eq!(fs::read_dir(data.path("backups"))?.count(), 1);
    Ok(())
}

/// The SDK owns the exclusion lock. A package probe grants no access.
#[test]
fn backup_requires_a_coordinated_session_and_respects_running_mode() -> Test {
    let mut data = Data::new()?;
    data.coordinated = false;
    assert_eq!(refused(data.call("status", json!({})))?, "not-approved");
    assert!(!data.path("backups").exists());
    data.coordinated = true;
    data.stopped = false;
    let archive = data.create(json!({}))?;
    let preview = data.call("preview", json!({ "archive": archive }))??;
    assert_eq!(preview.get("running"), Some(&json!(true)));
    assert_eq!(refused(data.call("recover", json!({})))?, "unavailable");
    let identity = json!({ "include": ["onion-identity"] });
    assert_eq!(refused(data.call("create", identity))?, "unavailable");
    assert_eq!(fs::read_dir(data.path("backups"))?.count(), 1);
    Ok(())
}

/// Leaving a key in an archive that nobody expects it in cannot be undone.
#[test]
fn identity_is_included_and_restored_only_on_request() -> Test {
    let data = Data::new()?;
    let settings = "[tls.manual_cert]\ncert_path = \"./certs/a.key\"\nkey_path = \"certs/a.key\"\n";
    data.write("settings.toml", settings)?;
    data.write("certs/a.key", "marker key")?;
    let arti = "plugins/rusthost-arti";
    let install = "version = \"0.1.2\"\ninstalled = true\n";
    data.write(&format!("{arti}/install.toml"), install)?;
    data.write(&format!("{arti}/state/arti/key"), "marker onion")?;
    data.write(&format!("{arti}/state/cache/large"), "marker cache")?;
    data.write(&format!("{arti}/secrets.toml"), "marker = \"plugin\"\n")?;

    let markers = |archive: &str| -> Test<usize> {
        let bytes = fs::read(data.path("backups").join(archive))?;
        Ok(bytes.windows(7).filter(|found| found == b"marker ").count())
    };
    assert_eq!(markers(&data.create(json!({}))?)?, 0);
    let include = json!(["tls", "onion-identity"]);
    let archive = data.create(json!({ "target": "site", "include": include }))?;
    assert_eq!(markers(&archive)?, 3);

    data.write("certs/a.key", "current key")?;
    data.write(&format!("{arti}/state/arti/key"), "current onion")?;
    data.restore(&archive)?;
    assert_eq!(data.read("certs/a.key")?, "current key");
    assert_eq!(
        data.read(&format!("{arti}/state/arti/key"))?,
        "current onion"
    );

    let args = json!({ "archive": archive, "include": include });
    let preview = data.call("preview", args)??;
    let confirm = text(&preview, "confirmation")?;
    let args = json!({ "archive": archive, "include": include, "confirm": confirm });
    let restored = data.call("restore", args)??;
    let aside = text(&restored, "replaced")?;
    // Certificate and key are one file here, which must not replace itself.
    assert_eq!(data.read(&format!("{aside}/certs/a.key"))?, "current key");
    assert_eq!(data.read("certs/a.key")?, "marker key");
    assert_eq!(
        data.read(&format!("{arti}/state/arti/key"))?,
        "marker onion"
    );
    Ok(())
}

#[test]
fn separate_tls_files_cannot_be_collapsed_into_one() -> Test {
    let data = Data::new()?;
    let separate = "[tls.manual_cert]\ncert_path = \"certs/a.pem\"\nkey_path = \"certs/b.pem\"\n";
    data.write("settings.toml", separate)?;
    data.write("certs/a.pem", "certificate")?;
    data.write("certs/b.pem", "key")?;
    let archive = data.create(json!({"include": ["tls"]}))?;
    data.write("settings.toml", separate.replace("b.pem", "a.pem"))?;
    let args = json!({"archive": archive, "include": ["tls"]});
    assert_eq!(refused(data.call("preview", args))?, "incompatible");
    let combined = data.create(json!({"include": ["tls"]}))?;
    data.write("settings.toml", separate)?;
    let args = json!({"archive": combined, "include": ["tls"]});
    let preview = data.call("preview", args)??;
    let args = json!({"archive": combined, "include": ["tls"], "confirm": text(&preview, "confirmation")?});
    data.call("restore", args)??;
    assert_eq!(data.read("certs/b.pem")?, "certificate");
    Ok(())
}
