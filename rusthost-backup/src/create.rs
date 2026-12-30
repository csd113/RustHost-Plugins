//! Creating an archive.

use std::{
    fs::{self, File},
    io,
    mem::DropGuard,
    path::{Path, PathBuf},
};

use rusthost_package::{app::AppFolder, container::ContainerLimits, id::PackageId};
use rusthost_plugin::Call;

use crate::{
    Result,
    api::{App, Create, Created, FORMAT, Kind, Manifest, Sensitive},
    archive::{self, DEV_TLS, MANUAL_CERT, MANUAL_KEY, Writer},
    database::{self, now, stamp},
    failed,
    instance::{Config, DEPLOYMENT, Deployment, FromPackage, Instance, Owner, SETTINGS},
    refuse,
    storage::{self, Meter, modified, open_regular, plain, private_dir, walk},
    unavailable,
};

/// The server enforces the operator's limits when it starts the application.
const NO_LIMITS: ContainerLimits = ContainerLimits {
    compressed: u64::MAX,
    expanded: u64::MAX,
    files: u64::MAX,
    ratio: u64::MAX,
};

/// How often to start again if uploads are deleted during the database copy.
const ATTEMPTS: u32 = 3;

/// Entries of the archive.
enum Source {
    Text(String),
    File(PathBuf),
    /// Everything below a folder, except one name.
    Folder(PathBuf, Option<&'static str>),
}

struct Plan {
    manifest: Manifest,
    label: String,
    /// By name in the archive. Folders end with a slash.
    sources: Vec<(String, Source)>,
}

impl Plan {
    fn optional(&mut self, name: impl Into<String>, path: PathBuf) -> Result<()> {
        if plain(&path)
            .map_err(failed("A file cannot be used"))?
            .is_some()
        {
            self.add(name, Source::File(path));
        }
        Ok(())
    }

    fn add(&mut self, name: impl Into<String>, source: Source) {
        self.sources.push((name.into(), source));
    }
}

/// Refuse application files that `RustHost` would not start.
pub fn check_app(root: &Path, id: &PackageId, package: Option<&FromPackage>) -> Result<()> {
    let found = package.map_or_else(
        || AppFolder::open(root, &NO_LIMITS),
        |package| {
            let publisher = package.publisher.as_ref();
            AppFolder::open_reviewed(root, &NO_LIMITS, &package.digest, publisher)
        },
    );
    match found {
        Ok(folder) if folder.manifest.id == *id => Ok(()),
        _ => Err(refuse(
            "the application's files are damaged or do not match what the operator approved",
        )),
    }
}

/// What the operator asks for by name must not be left out silently.
fn require(path: &Path, missing: &str) -> Result<()> {
    plain(path)
        .map_err(failed("Identity material cannot be used"))?
        .map(drop)
        .ok_or_else(|| refuse(missing))
}

fn plan(at: &Instance, args: &Create) -> Result<Plan> {
    let settings = storage::read_text(&at.data.join(SETTINGS), "The server settings")?;
    let config = Config::parse(settings.as_deref().unwrap_or_default())?;
    let mut sensitive = args.include.clone();
    sensitive.sort_unstable();
    sensitive.dedup();
    let mut plan = Plan {
        manifest: Manifest {
            format: FORMAT,
            created: now()?,
            kind: Kind::Static,
            app: None,
            plugins: at.plugins()?,
            sensitive,
        },
        label: args.target.clone(),
        sources: Vec::new(),
    };
    if args.target == "site" {
        config.check_site_tls(&at.data, config.site())?;
        let site = at.data.join(config.site());
        if !plain(&site)
            .map_err(failed("The site folder cannot be used"))?
            .is_some_and(|found| found.is_dir())
        {
            return Err(refuse("the site folder is missing"));
        }
        if let Some(record) = at.record()? {
            let app = Deployment::parse(&record)?.app.ok_or_else(|| {
                unavailable("the application in the site folder waits for approval")
            })?;
            check_app(&site, &app.id, app.package.as_ref())?;
            plan.manifest.kind = Kind::App;
            plan.label = app.id.to_string();
            plan.manifest.app = Some(App {
                publisher: app.package.and_then(|package| package.publisher),
                plugins: app.plugins.into_keys().collect(),
                id: app.id,
                version: app.version,
            });
            plan.add(DEPLOYMENT, Source::Text(record));
        }
        plan.add("site/", Source::Folder(site, None));
    } else {
        let id: PackageId = args
            .target
            .parse()
            .map_err(|_error| refuse("the target must be `site` or the ID of an application"))?;
        let owner = at
            .owner(&id)?
            .filter(|owner| owner.id == id)
            .ok_or_else(|| refuse("there is no data of this application"))?;
        plan.manifest.kind = Kind::AppData;
        plan.label = format!("{id}-data");
        plan.manifest.app = Some(App {
            id,
            version: owner.version,
            publisher: owner.publisher,
            plugins: Vec::new(),
        });
    }
    if let Some(app) = &plan.manifest.app {
        let folder = at.data.join(format!("app-data/{}", app.id));
        plain(&folder).map_err(failed("The application's data cannot be used"))?;
        let prefix = format!("app-data/{}", app.id);
        let text = storage::read_text(&folder.join("owner.toml"), "The owner of the data")?
            .ok_or_else(|| refuse("the application owner is missing"))?;
        let owner = Owner::parse(&text)?;
        if owner.id != app.id || owner.publisher != app.publisher {
            return Err(refuse("the data does not belong to the application"));
        }
        plan.add(format!("{prefix}/owner.toml"), Source::Text(text));
        plan.optional(format!("{prefix}/{SETTINGS}"), folder.join(SETTINGS))?;
        if args.include.contains(&Sensitive::AppSecrets) {
            let secrets = folder.join("secrets.toml");
            require(&secrets, "the application has no secrets")?;
            plan.add(format!("{prefix}/secrets.toml"), Source::File(secrets));
        }
    } else if args.include.contains(&Sensitive::AppSecrets) {
        return Err(refuse("a static site has no application secrets"));
    }
    if let Some(text) = settings {
        plan.add(SETTINGS, Source::Text(text));
    }
    // The destination of archives belongs to this computer, not to the site.
    for plugin in at
        .plugins()?
        .iter()
        .filter(|plugin| plugin.id.as_str() != env!("CARGO_PKG_NAME"))
    {
        let name = format!("plugins/{}/{SETTINGS}", plugin.id);
        let path = at.data.join(&name);
        plan.optional(name, path)?;
    }
    add_identity(&mut plan, at, &config, &args.include)?;
    Ok(plan)
}

fn add_identity(
    plan: &mut Plan,
    at: &Instance,
    config: &Config,
    include: &[Sensitive],
) -> Result<()> {
    if include.contains(&Sensitive::Tls) {
        let own = at.data.join(DEV_TLS);
        if let Some([cert, key]) = config.manual_cert()? {
            let (cert, key) = (at.data.join(cert), at.data.join(key));
            require(&cert, "the configured certificate is missing")?;
            require(&key, "the key of the configured certificate is missing")?;
            plan.add(MANUAL_CERT, Source::File(cert));
            plan.add(MANUAL_KEY, Source::File(key));
        } else {
            require(&own, "there is no TLS certificate to back up")?;
        }
        plan.optional(DEV_TLS, own)?;
    }
    if include.contains(&Sensitive::OnionIdentity) {
        let unit = Instance::onion_unit();
        let state = at.data.join(&unit);
        require(&state, "there is no onion identity")?;
        plan.add(format!("{unit}/"), Source::Folder(state, Some("cache")));
    }
    Ok(())
}

/// Copy the database and keep the uploads that it names. `RustHost` never changes
/// an upload, but it can delete one, so each gets a second name at once.
fn snapshot(call: &Call, folder: &Path, work: &Path) -> Result<bool> {
    let live = folder.join("database.sqlite");
    if plain(&live)
        .map_err(failed("The application's database cannot be used"))?
        .is_none()
    {
        return Ok(false);
    }
    let (copy, uploads) = (work.join("database.sqlite"), work.join("files"));
    for _ in 0..ATTEMPTS {
        storage::remove_file(&copy).map_err(failed("The database copy"))?;
        storage::remove_dir(&uploads).map_err(failed("The copies of uploads"))?;
        private_dir(&uploads).map_err(failed("The copies of uploads"))?;
        database::snapshot(call, &live, &copy)?;
        let mut is_complete = true;
        database::check(call, &copy, &mut |id, size| {
            is_complete = is_complete && keep_upload(call, folder, id, size, &uploads.join(id))?;
            Ok(())
        })?;
        if is_complete {
            return Ok(true);
        }
    }
    Err(unavailable(
        "uploads are missing or are being deleted; try again when the site is less busy",
    ))
}

fn keep_upload(call: &Call, folder: &Path, id: &str, size: u64, to: &Path) -> Result<bool> {
    let stored = folder.join("files").join(id);
    let incoming = folder.join("files/incoming").join(id);
    // It may move from one place to the other between two looks.
    for path in [&stored, &incoming, &stored] {
        let unusable = failed("An upload could not be read");
        let Some(found) = plain(path).map_err(&unusable)? else {
            continue;
        };
        if !found.is_file() || found.len() != size {
            return Err(refuse("an upload is damaged"));
        }
        match fs::hard_link(path, to) {
            Ok(()) => return Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            // Not every filesystem has second names.
            Err(_) => {}
        }
        match File::open(path) {
            Ok(from) => return storage::copy(call, from, to, size).map(|()| true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(unusable(error)),
        }
    }
    Ok(false)
}

enum Found<'a> {
    Text(&'a str),
    File(&'a Path),
}

/// Visit every entry of the archive in order, and count what is not followed.
fn files(
    call: &Call,
    plan: &Plan,
    visit: &mut dyn FnMut(&str, Found<'_>) -> Result<()>,
) -> Result<u64> {
    let mut skipped = 0_u64;
    for (name, source) in &plan.sources {
        match source {
            Source::Text(text) => visit(name, Found::Text(text))?,
            Source::File(path) => visit(name, Found::File(path))?,
            Source::Folder(path, except) => {
                let left_out = except.map(|except| format!("{name}{except}/"));
                let found = walk(call, path, name, &mut |name, path| {
                    if left_out
                        .as_ref()
                        .is_some_and(|folder| name.starts_with(folder))
                    {
                        return Ok(());
                    }
                    visit(name, Found::File(path))
                })?;
                skipped = skipped.saturating_add(found);
            }
        }
    }
    Ok(skipped)
}

fn measure(call: &Call, plan: &Plan) -> Result<u64> {
    call.progress("Measuring the files", None);
    let mut total = 0_u64;
    files(call, plan, &mut |_, found| {
        call.check_cancelled()?;
        let size = match found {
            Found::Text(text) => u64::try_from(text.len()).unwrap_or(u64::MAX),
            Found::File(path) => fs::symlink_metadata(path)
                .map_err(failed("A file cannot be measured"))?
                .len(),
        };
        // Every entry has a header and is padded.
        total = total.saturating_add(size).saturating_add(1024);
        Ok(())
    })?;
    Ok(total)
}

pub fn create(call: &Call, args: &Create) -> Result<Created> {
    let at = Instance::open(call)?;
    let _lock = storage::lock(&at.state)?;
    at.check_settled()?;
    let destination = at.destination(call)?;
    let has_identity = args.include.contains(&Sensitive::OnionIdentity);
    let _stopped = has_identity.then(|| at.require_stopped()).transpose()?;
    let mut plan = plan(&at, args)?;

    let work = at.state.join("work");
    storage::remove_dir(&work).map_err(failed("The work folder"))?;
    private_dir(&work).map_err(failed("The work folder"))?;
    let work = DropGuard::new(work, |path| drop(storage::remove_dir(&path)));
    if let Some(app) = &plan.manifest.app {
        let prefix = format!("app-data/{}", app.id);
        let folder = at.data.join(&prefix);
        let size = fs::metadata(folder.join("database.sqlite")).map_or(0, |found| found.len());
        storage::require_space(&work, size)?;
        if snapshot(call, &folder, &work)? {
            plan.add(
                format!("{prefix}/database.sqlite"),
                Source::File(work.join("database.sqlite")),
            );
            plan.add(
                format!("{prefix}/files/"),
                Source::Folder(work.join("files"), None),
            );
        }
    }
    plan.sources.sort_unstable_by(|a, b| a.0.cmp(&b.0));

    let total = measure(call, &plan)?;
    storage::require_space(&destination, total)?;

    let (out, partial) =
        archive::partial(&destination).map_err(failed("The archive could not be created"))?;
    let sums = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(work.join("sums"))
        .map_err(failed("The work folder"))?;
    let meter = Meter::new(call, "Writing the archive", total);
    let mut writer = Writer::new(out, sums, &plan.manifest, meter)?;
    let mut skipped = 0_u64;
    let identity = format!("{}/", Instance::onion_unit());
    let links = files(call, &plan, &mut |name, found| {
        call.check_cancelled()?;
        if name.starts_with(&identity) {
            // The Arti plugin changes its state while it runs.
            at.require_stopped()?;
        }
        let path = match found {
            Found::Text(text) => return writer.text(name, text),
            Found::File(path) => path,
        };
        let opened = open_regular(path).map_err(failed("A file could not be read"))?;
        // RustHost does not serve a site file with a second name, which may
        // lead to something private. A restored copy would be served.
        let Some((mut file, metadata, _)) =
            opened.filter(|(_, _, links)| *links == 1 || !name.starts_with("site/"))
        else {
            if !name.starts_with("site/") {
                return Err(unavailable(
                    "a backup file changed while it was read; try again",
                ));
            }
            skipped = skipped.saturating_add(1);
            return Ok(());
        };
        writer.add(name, metadata.len(), modified(&metadata), &mut file)
    })?;
    let skipped = skipped.saturating_add(links);
    if skipped > 0 && plan.manifest.kind == Kind::App {
        return Err(refuse(
            "the application has linked files, which RustHost does not use",
        ));
    }
    let (bytes, files) = writer.finish()?;
    call.check_cancelled()?;
    // The code in the site may have been replaced in the meantime.
    at.check_settled()?;
    let _still_stopped = has_identity.then(|| at.require_stopped()).transpose()?;
    let settings = storage::read_text(&at.data.join(SETTINGS), "The server settings")?;
    if settings.as_deref() != planned_text(&plan, SETTINGS)
        || (plan.manifest.kind != Kind::AppData
            && at.record()?.as_deref() != planned_text(&plan, DEPLOYMENT))
    {
        return Err(unavailable("the site changed during the backup; try again"));
    }
    let name = format!("{}-{}", plan.label, stamp(&plan.manifest.created));
    let name = archive::publish(&partial, &destination, &name)?;
    storage::sync_parent(&partial).map_err(failed(
        "The archive is complete, but it may not survive a power failure",
    ))?;
    Ok(Created {
        archive: name,
        bytes,
        files,
        skipped,
    })
}

fn planned_text<'a>(plan: &'a Plan, wanted: &str) -> Option<&'a str> {
    plan.sources.iter().find_map(|(name, source)| match source {
        Source::Text(text) if name == wanted => Some(text.as_str()),
        _ => None,
    })
}
