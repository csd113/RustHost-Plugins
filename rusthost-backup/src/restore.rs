//! Restoring an archive: check and unpack all of it next to the live data,
//! check the result, and only then exchange the two.

use std::{
    fs::{self, File},
    io,
    mem::DropGuard,
    path::{Path, PathBuf},
};

use rusthost_package::{container::sums::sha256, id::PackageId};
use rusthost_plugin::{
    Call,
    protocol::{CallError, code},
};

use crate::{
    Result,
    api::{
        Extra, Kind, Manifest, NoArgs, Preview, Recovered, Recovery, Restore, Restored, Secrets,
    },
    archive::{self, Contents, DEV_TLS, Item, MANUAL_CERT, MANUAL_KEY},
    create::check_app,
    database::{self, now, stamp},
    failed,
    instance::{BACKUPS, Config, DEPLOYMENT, Deployment, Instance, SETTINGS, owner},
    internal, refuse,
    storage::{self, free_name, has_content, plain, private_dir, private_file, read_text},
    swap::{self, Journal, Swap},
};

/// Below the plugin's state.
const STAGED: &str = "staged";

fn incompatible(message: impl Into<String>) -> CallError {
    CallError::new(code::INCOMPATIBLE, message)
}

/// Whether the operator wants a part of the archive.
fn is_wanted(unit: &str, include: &[Extra]) -> bool {
    let extra = match unit {
        DEV_TLS | MANUAL_CERT | MANUAL_KEY => Extra::Tls,
        _ if unit == Instance::onion_unit() => Extra::OnionIdentity,
        _ if unit == SETTINGS || unit.starts_with("plugins/") => Extra::Settings,
        _ => return true,
    };
    include.contains(&extra)
}

/// What a restore would do to this installation.
struct Plan {
    /// The part of the archive, and its place in the data folder.
    moves: Vec<(String, String)>,
    replaces: Vec<String>,
    secrets: Secrets,
    missing_plugins: Vec<PackageId>,
}

impl Plan {
    /// `units` are the parts in the archive, if they are known already.
    fn new(
        at: &Instance,
        manifest: &Manifest,
        units: &[&str],
        include: &[Extra],
        config: &Config,
    ) -> Result<Self> {
        let installed = at.plugins()?;
        let is_installed = |id: &str| installed.iter().any(|plugin| plugin.id.as_str() == id);
        let mut moves = Vec::new();
        let mut secrets = Secrets::NotAvailable;
        if let Some(app) = &manifest.app {
            let unit = format!("app-data/{}", app.id);
            if manifest.kind == Kind::AppData
                && at
                    .deployment()?
                    .and_then(|found| found.app)
                    .is_some_and(|current| current.id == app.id)
            {
                return Err(incompatible(
                    "the archive has only data, which may not fit the installed application; \
                     remove the application first",
                ));
            }
            if let Some(current) = at.owner(&app.id)? {
                if current.id != app.id || current.publisher != app.publisher {
                    return Err(incompatible(
                        "the current data of this application belongs to another publisher",
                    ));
                }
                let path = at.data.join(&unit).join("secrets.toml");
                if plain(&path)
                    .map_err(failed("The application's data cannot be used"))?
                    .is_some()
                {
                    secrets = Secrets::KeptCurrent;
                }
            }
            moves.push((unit.clone(), unit));
        }
        if manifest.kind != Kind::AppData {
            moves.push(("site".to_owned(), config.site().to_owned()));
        }
        for unit in units.iter().filter(|unit| is_wanted(unit, include)) {
            let manual = || {
                config.manual_cert()?.ok_or_else(|| {
                    refuse("set [tls.manual_cert] first, or include the settings as well")
                })
            };
            let live = match *unit {
                MANUAL_CERT => {
                    let [cert, _] = manual()?;
                    cert
                }
                MANUAL_KEY => {
                    let [cert, key] = manual()?;
                    if cert == key {
                        // One file, which the certificate already stands for.
                        continue;
                    }
                    key
                }
                _ if *unit == Instance::onion_unit() => {
                    if !is_installed("rusthost-arti") {
                        return Err(refuse("install the Arti plugin before its identity"));
                    }
                    (*unit).to_owned()
                }
                _ if let Some(id) = unit
                    .strip_prefix("plugins/")
                    .and_then(|rest| rest.split('/').next()) =>
                {
                    if !is_installed(id) {
                        continue;
                    }
                    (*unit).to_owned()
                }
                DEV_TLS | SETTINGS => (*unit).to_owned(),
                _ => continue,
            };
            moves.push(((*unit).to_owned(), live));
        }
        let mut replaces = Vec::new();
        for (_, live) in &moves {
            if has_content(&at.data.join(live))
                .map_err(failed("The current data cannot be replaced"))?
            {
                replaces.push(live.clone());
            }
        }
        if manifest.kind != Kind::AppData && at.record()?.is_some() {
            replaces.push(DEPLOYMENT.to_owned());
        }
        Ok(Self {
            moves,
            replaces,
            secrets,
            missing_plugins: manifest.app.as_ref().map_or_else(Vec::new, |app| {
                app.plugins
                    .iter()
                    .filter(|id| !is_installed(id.as_str()))
                    .cloned()
                    .collect()
            }),
        })
    }
}

/// An archive that was read to its end, and what it would replace here.
struct Checked {
    contents: Contents,
    plan: Plan,
    confirmation: String,
}

/// `staged` has the wanted settings of the server, if there are any.
fn check(at: &Instance, contents: Contents, include: &[Extra], staged: &Path) -> Result<Checked> {
    for (extra, kind) in [
        (Extra::Tls, "TLS keys"),
        (Extra::OnionIdentity, "onion identity"),
    ] {
        if include.contains(&extra)
            && !contents
                .units
                .iter()
                .any(|unit| is_wanted(unit, &[extra]) && !is_wanted(unit, &[]))
        {
            return Err(refuse(format!("the archive has no {kind}")));
        }
    }
    let config = match read_text(&staged.join(SETTINGS), "The restored settings")? {
        Some(text) => Config::parse(&text)?,
        None => at.config()?,
    };
    let units: Vec<_> = contents.units.iter().map(String::as_str).collect();
    let mut plan = Plan::new(at, &contents.manifest, &units, include, &config)?;
    if contents
        .manifest
        .sensitive
        .contains(&crate::api::Sensitive::AppSecrets)
    {
        plan.secrets = Secrets::FromArchive;
    }
    // Names the archive, the parts to restore, the data to replace and the
    // current application, so a code is of no use for anything else.
    let subject =
        serde_json::to_string(&(&contents.digest, &plan.moves, &plan.replaces, at.record()?))
            .map_err(|_error| internal("the confirmation could not be made"))?;
    let confirmation = sha256(subject.as_bytes())
        .get(..12)
        .unwrap_or_default()
        .to_owned();
    Ok(Checked {
        contents,
        plan,
        confirmation,
    })
}

pub fn preview(call: &Call, args: &Restore) -> Result<Preview> {
    let at = Instance::open(call)?;
    let path = at.archive(call, &args.archive)?;
    at.check_settled()?;
    let work = call.work_dir()?;
    let contents = archive::read(call, &path, "Verifying", &mut |item| {
        if item.name == SETTINGS && is_wanted(SETTINGS, &args.include) {
            return unpack(&work, item).map(Some);
        }
        Ok(None)
    })?;
    let found = check(&at, contents, &args.include, &work)?;
    Ok(Preview {
        manifest: found.contents.manifest,
        replaces: found.plan.replaces,
        app_secrets: found.plan.secrets,
        missing_plugins: found.plan.missing_plugins,
        running: at.is_running()?,
        confirmation: found.confirmation,
    })
}

/// Site files get the usual permissions, and everything else is private.
fn unpack(staged: &Path, item: &Item<'_>) -> Result<File> {
    let unwritable = failed("A file could not be restored");
    let path = staged.join(item.name);
    let folder = path.parent().unwrap_or(staged);
    if item.unit == "site" {
        fs::create_dir_all(folder)
            .and_then(|()| File::create_new(&path))
            .map_err(unwritable)
    } else {
        private_dir(folder)
            .and_then(|()| private_file(&path))
            .map_err(unwritable)
    }
}

/// Check the unpacked files as `RustHost` will need them. Returns the text of
/// the deployment record.
fn check_staged(staged: &Path, manifest: &Manifest) -> Result<Option<String>> {
    let damaged = |what: &str| {
        CallError::new(
            code::UNSUPPORTED_INPUT,
            format!("the archive is not usable: {what}"),
        )
    };
    let Some(app) = &manifest.app else {
        return Ok(None);
    };
    let folder = staged.join(format!("app-data/{}", app.id));
    if owner(&folder)?.is_none_or(|owner| owner.id != app.id || owner.publisher != app.publisher) {
        return Err(damaged("the data does not belong to the application"));
    }
    let uploads = folder.join("files");
    let unusable = failed("The restored uploads cannot be used");
    let mut stored = if plain(&uploads).map_err(&unusable)?.is_some() {
        fs::read_dir(&uploads).map_err(&unusable)?.count()
    } else {
        0
    };
    let copy = folder.join("database.sqlite");
    if plain(&copy).map_err(&unusable)?.is_some() {
        database::check(&copy, &mut |id, size| {
            let path = uploads.join(id);
            if !fs::symlink_metadata(&path).is_ok_and(|found| found.len() == size) {
                return Err(damaged("an upload is missing"));
            }
            // As RustHost itself stores them.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).map_err(&unusable)?;
            }
            stored = stored.saturating_sub(1);
            Ok(())
        })?;
        File::open(&copy)
            .and_then(|file| file.sync_all())
            .map_err(&unusable)?;
    }
    if stored != 0 {
        return Err(damaged("the database does not know every upload"));
    }
    if manifest.kind == Kind::AppData {
        return Ok(None);
    }
    let record = read_text(&staged.join(DEPLOYMENT), "The restored record")?
        .ok_or_else(|| damaged("the record of the application is missing"))?;
    let approved = Deployment::parse(&record)?
        .app
        .filter(|found| {
            found.id == app.id
                && found.version == app.version
                && found.package.as_ref().and_then(|p| p.publisher.as_ref())
                    == app.publisher.as_ref()
                && found.plugins.keys().eq(&app.plugins)
        })
        .ok_or_else(|| damaged("the record names another application"))?;
    check_app(&staged.join("site"), &app.id, approved.package.as_ref())?;
    Ok(Some(record))
}

pub fn restore(call: &Call, args: &Restore) -> Result<Restored> {
    let at = Instance::open(call)?;
    let _lock = storage::lock(&at.state)?;
    let path = at.archive(call, &args.archive)?;
    at.require_stopped()?;
    at.check_settled()?;
    let unconfirmed = |plan: &Plan| {
        refuse(format!(
            "this replaces {}; run rusthost-backup.preview and pass its confirmation as \"confirm\"",
            plan.replaces.join(", ")
        ))
    };
    if args.confirm.is_none() {
        // Do not unpack everything first only to say this.
        let plan = Plan::new(&at, &archive::manifest(&path)?, &[], &[], &at.config()?)?;
        if !plan.replaces.is_empty() {
            return Err(unconfirmed(&plan));
        }
    }

    let unusable = failed("The files could not be restored");
    let staged = at.state.join(STAGED);
    storage::remove_dir(&staged).map_err(&unusable)?;
    private_dir(&staged).map_err(&unusable)?;
    let size = fs::metadata(&path).map_err(&unusable)?.len();
    storage::require_space(&staged, size)?;
    let staged = DropGuard::new(staged, |path: PathBuf| drop(storage::remove_dir(&path)));
    let contents = archive::read(call, &path, "Unpacking", &mut |item| {
        if is_wanted(item.unit, &args.include) {
            return unpack(&staged, item).map(Some);
        }
        Ok(None)
    })?;
    let found = check(&at, contents, &args.include, &staged)?;
    let is_confirmed = args
        .confirm
        .as_ref()
        .is_some_and(|code| *code == found.confirmation);
    if !is_confirmed && args.confirm.is_some() {
        return Err(refuse(
            "the confirmation is for something else; run rusthost-backup.preview again",
        ));
    }
    if !is_confirmed && !found.plan.replaces.is_empty() {
        return Err(unconfirmed(&found.plan));
    }
    call.progress("Checking the restored files", None);
    let record = check_staged(&staged, &found.contents.manifest)?;
    if found.plan.secrets == Secrets::KeptCurrent
        && let Some(app) = &found.contents.manifest.app
    {
        let name = format!("app-data/{}/secrets.toml", app.id);
        let text = read_text(&at.data.join(&name), "The application's secrets")?;
        storage::replace(&staged.join(name), &text.unwrap_or_default()).map_err(&unusable)?;
    }

    let aside = format!("{BACKUPS}/replaced-{}", stamp(&now()?));
    let aside = free_name(&aside, "", |name| match plain(&at.data.join(name))? {
        Some(_) => Err(io::ErrorKind::AlreadyExists.into()),
        None => Ok(()),
    })
    .map_err(&unusable)?;
    let journal = journal(&at, &found.plan, &staged, &aside)?;
    call.check_cancelled()?;
    // Data alone does not change which application is installed.
    let record = match found.contents.manifest.kind {
        Kind::AppData => journal.record.as_deref(),
        Kind::Static | Kind::App => record.as_deref(),
    };
    exchange(&at, &journal, record)?;
    // The old record is of use only together with what else was set aside.
    if let Some(text) = &journal.record
        && plain(&at.data.join(&aside)).is_ok_and(|found| found.is_some())
    {
        storage::replace(&at.data.join(&aside).join("deployment.toml"), text).map_err(failed(
            "The site is restored, but its old record was not kept",
        ))?;
    }
    Ok(Restored {
        files: found.contents.files,
        replaced: at.data.join(&aside).exists().then_some(aside),
        app_secrets: found.plan.secrets,
        missing_plugins: found.plan.missing_plugins,
    })
}

fn journal(at: &Instance, plan: &Plan, staged: &Path, aside: &str) -> Result<Journal> {
    let unusable = failed("The files could not be restored");
    let mut swaps = Vec::new();
    for (unit, live) in &plan.moves {
        let from = staged.join(unit);
        if plain(&from).map_err(&unusable)?.is_none() {
            // A site or an application without files.
            fs::create_dir_all(&from).map_err(&unusable)?;
        }
        swaps.push(Swap {
            live: live.clone(),
            staged: format!("plugins/{}/state/{STAGED}/{unit}", env!("CARGO_PKG_NAME")),
            aside: format!("{aside}/{live}"),
            existed: plain(&at.data.join(live)).map_err(&unusable)?.is_some(),
        });
    }
    Ok(Journal {
        record: at.record()?,
        swaps,
    })
}

/// From the first change to the last. Not interrupted by a cancellation.
fn exchange(at: &Instance, journal: &Journal, record: Option<&str>) -> Result<()> {
    let path = at.journal();
    let result = journal
        .begin(&at.data, &path)
        .and_then(|()| journal.exchange(&at.data))
        .and_then(|()| Journal::commit(&at.data, &path, record));
    let Err(error) = result else {
        return Ok(());
    };
    match swap::recover(&at.data, &path) {
        // Only the journal could not be removed at first.
        Ok(Some(false)) => Ok(()),
        Ok(_) => Err(failed("Nothing was changed, because the restore failed")(
            error,
        )),
        Err(_second) => Err(failed(
            "The restore failed and could not be undone; correct the cause and run \
             rusthost-backup.recover",
        )(error)),
    }
}

pub fn recover(call: &Call, _args: &NoArgs) -> Result<Recovered> {
    let at = Instance::open(call)?;
    let _lock = storage::lock(&at.state)?;
    if at.needs_recovery() {
        at.require_stopped()?;
    }
    let outcome = match swap::recover(&at.data, &at.journal())
        .map_err(failed("The interrupted restore could not be undone"))?
    {
        None => Recovery::NothingToDo,
        Some(true) => Recovery::RolledBack,
        Some(false) => Recovery::Completed,
    };
    // Also what a crash during other work left.
    for name in [STAGED, "work"] {
        storage::remove_dir(&at.state.join(name)).map_err(failed("The unfinished files"))?;
    }
    Ok(Recovered { outcome })
}
