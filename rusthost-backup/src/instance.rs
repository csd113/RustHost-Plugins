//! Paths and instance mode come from the coordinated operator session.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Component, Path, PathBuf},
};

use rusthost_package::{Version, id::PackageId, signature::PublisherKey};
use rusthost_plugin::{Call, protocol::BackupContext};
use serde::Deserialize;

use crate::{
    Result,
    api::Installed,
    failed, internal, refuse,
    storage::{inside, overlap, plain, private_dir, read_text, resolve},
    unavailable,
};

pub const DEPLOYMENT: &str = "runtime/app/deployment.toml";
pub const SETTINGS: &str = "settings.toml";
/// Survives the removal of the plugin together with its state.
pub const BACKUPS: &str = "backups";
const ARTI: &str = "rusthost-arti";

/// The parts of the server's settings that matter here.
#[derive(Default, Deserialize)]
pub struct Config {
    #[serde(default)]
    site: Site,
    #[serde(default)]
    tls: Tls,
}

#[derive(Default, Deserialize)]
struct Site {
    directory: Option<String>,
}

#[derive(Default, Deserialize)]
struct Tls {
    manual_cert: Option<ManualCert>,
}

/// Relative to the data folder.
#[derive(Deserialize)]
struct ManualCert {
    cert_path: String,
    key_path: String,
}

impl Config {
    pub fn parse(text: &str) -> Result<Self> {
        let config: Self = toml::from_str(text)
            .map_err(|_error| refuse("settings.toml of the server is damaged"))?;
        let mut parts = Path::new(config.site()).components();
        let is_name = matches!(parts.next(), Some(Component::Normal(name)) if name == config.site())
            && parts.next().is_none();
        if !is_name
            || ["app-data", BACKUPS, "plugins", "runtime", SETTINGS]
                .iter()
                .any(|name| name.eq_ignore_ascii_case(config.site()))
        {
            return Err(refuse(format!(
                "[site] directory = {:?} in settings.toml cannot be used: it must be one folder \
                 name, and not one that RustHost or the backups need",
                config.site()
            )));
        }
        Ok(config)
    }

    pub fn site(&self) -> &str {
        self.site.directory.as_deref().unwrap_or("site")
    }

    /// A site is copied and replaced as a whole, even without the TLS option.
    pub fn check_site_tls(&self, data: &Path, site: &Path) -> Result<()> {
        if let Some(manual) = &self.tls.manual_cert {
            let unusable = failed("The site and certificate locations cannot be checked");
            let site = resolve(site).map_err(&unusable)?;
            for name in [&manual.cert_path, &manual.key_path] {
                let path = resolve(&data.join(name)).map_err(&unusable)?;
                if overlap(&site, &path) {
                    return Err(refuse(
                        "the site and manual TLS files overlap; move the certificate and key outside the site first",
                    ));
                }
            }
        }
        Ok(())
    }

    /// The operator's own certificate, if it is inside the data folder.
    /// Returns the paths of the certificate and its key, which may be one file.
    pub fn manual_cert(&self) -> Result<Option<[String; 2]>> {
        let inside = |path: &str| {
            let mut parts = Vec::new();
            for part in Path::new(path).components() {
                match part {
                    Component::Normal(name) => parts.push(name.to_str()?),
                    Component::CurDir => {}
                    Component::Prefix(_) | Component::RootDir | Component::ParentDir => {
                        return None;
                    }
                }
            }
            Some(parts.join("/"))
        };
        let Some(cert) = &self.tls.manual_cert else {
            return Ok(None);
        };
        let (Some(cert), Some(key)) = (inside(&cert.cert_path), inside(&cert.key_path)) else {
            return Err(refuse(
                "the configured certificate is outside the data folder; copy it separately",
            ));
        };
        Ok(Some([cert, key]))
    }
}

/// `runtime/app/deployment.toml`. `RustHost` checks the rest when it starts.
#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    Requested,
    Active,
    Unavailable,
}

#[derive(Deserialize)]
pub struct Deployment {
    state: State,
    pub app: Option<Approved>,
}

#[derive(Deserialize)]
pub struct Approved {
    pub id: PackageId,
    pub version: Version,
    pub package: Option<FromPackage>,
    #[serde(default)]
    pub plugins: BTreeMap<PackageId, toml::Value>,
}

#[derive(Deserialize)]
pub struct FromPackage {
    pub digest: String,
    pub publisher: Option<PublisherKey>,
}

impl Deployment {
    pub fn parse(text: &str) -> Result<Self> {
        toml::from_str(text)
            .ok()
            .filter(|found: &Self| found.app.is_some() != (found.state == State::Requested))
            .ok_or_else(|| {
                unavailable("the record of the application cannot be read; repair it first")
            })
    }
}

/// `owner.toml` of application data.
#[derive(Deserialize)]
pub struct Owner {
    pub id: PackageId,
    pub version: Version,
    pub publisher: Option<PublisherKey>,
}

#[derive(Deserialize)]
struct Install {
    version: Version,
    installed: bool,
}

#[derive(Deserialize)]
struct Settings {
    destination: String,
}

pub struct Instance<'a> {
    pub host: &'a BackupContext,
    pub data: &'a Path,
    pub state: &'a Path,
}

impl<'a> Instance<'a> {
    pub fn open(call: &'a Call) -> Result<Self> {
        let host = call.backup()?;
        let data = host.data_dir.as_path();
        let state = call.state_dir();
        for path in [data, &host.site_root, &host.settings_path] {
            if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
                return Err(refuse("RustHost did not supply resolved Backup paths"));
            }
        }
        if inside(data, concat!("plugins/", env!("CARGO_PKG_NAME"), "/state"))
            .map_err(failed("The plugin state is not a private data path"))?
            != state
        {
            return Err(internal(
                "the plugin's state folder is not where it should be",
            ));
        }
        inside(data, "runtime/app").map_err(failed("The runtime folder cannot be used"))?;
        let unusable = failed("The site folder cannot be checked");
        let site = resolve(&host.site_root).map_err(&unusable)?;
        for private in ["runtime", "plugins", "app-data", BACKUPS] {
            if overlap(&site, &resolve(&data.join(private)).map_err(&unusable)?) {
                return Err(refuse("the site and private data folders overlap"));
            }
        }
        if overlap(&site, &resolve(&host.settings_path).map_err(&unusable)?) {
            return Err(refuse("the site and server settings overlap"));
        }
        Ok(Self { host, data, state })
    }

    pub fn settings(&self) -> Result<Option<String>> {
        read_text(&self.host.settings_path, "The server settings")
    }

    /// Exchange paths in the journal are portable, relative and free of links.
    pub fn relative(&self, path: &Path) -> Result<String> {
        let outside = || refuse("cannot replace a path outside the data folder");
        let relative = path.strip_prefix(self.data).map_err(|_prefix| outside())?;
        let name = relative
            .to_str()
            .ok_or_else(outside)?
            .replace(std::path::MAIN_SEPARATOR, "/");
        if inside(self.data, &name).map_err(failed("The current data cannot be replaced"))? != path
        {
            return Err(outside());
        }
        Ok(name)
    }

    /// Unless restoring new settings, the engine's selected site takes precedence.
    pub fn config(&self) -> Result<Config> {
        let mut config = Config::parse(&self.settings()?.unwrap_or_default())?;
        config.site.directory = Some(self.relative(&self.host.site_root)?);
        Ok(config)
    }

    /// `None` for a static site.
    pub fn deployment(&self) -> Result<Option<Deployment>> {
        self.record()?.as_deref().map(Deployment::parse).transpose()
    }

    /// The text of the deployment record.
    pub fn record(&self) -> Result<Option<String>> {
        read_text(&self.data.join(DEPLOYMENT), "The record of the application")
    }

    pub fn owner(&self, id: &PackageId) -> Result<Option<Owner>> {
        owner(
            &inside(self.data, &format!("app-data/{id}"))
                .map_err(failed("The application folder cannot be used"))?,
        )
    }

    /// Refuse while a change of the site, by `RustHost` or by a restore, is not
    /// complete.
    pub fn check_settled(&self) -> Result<()> {
        self.check_unchanged()?;
        if self.needs_recovery() {
            return Err(unavailable(
                "a restore was interrupted; run rusthost-backup.recover first",
            ));
        }
        Ok(())
    }

    /// `RustHost` is changing the site, or was interrupted while it did.
    pub fn check_unchanged(&self) -> Result<()> {
        for name in ["journal.toml", "deletion.toml"] {
            let path = self.data.join("runtime/app").join(name);
            if path
                .try_exists()
                .map_err(failed("The state of the site is unknown"))?
            {
                return Err(unavailable(
                    "an application change is not complete; let RustHost finish it first",
                ));
            }
        }
        Ok(())
    }

    pub fn journal(&self) -> PathBuf {
        self.state.join("journal.json")
    }

    pub fn needs_recovery(&self) -> bool {
        self.journal().exists()
    }

    pub fn require_stopped(&self) -> Result<()> {
        if !self.host.stopped {
            return Err(unavailable("stop RustHost first, then run this again"));
        }
        Ok(())
    }

    pub fn plugins(&self) -> Result<Vec<Installed>> {
        let mut found = Vec::new();
        for id in self.names("plugins")? {
            let path = self.data.join(format!("plugins/{id}/install.toml"));
            let Some(text) = read_text(&path, "The record of a plugin")? else {
                continue;
            };
            let record: Install = toml::from_str(&text)
                .map_err(|_error| internal(format!("the record of {id} is damaged")))?;
            if record.installed {
                found.push(Installed {
                    id,
                    version: record.version,
                });
            }
        }
        Ok(found)
    }

    /// Applications that have data, installed or not.
    pub fn stored_apps(&self) -> Result<Vec<String>> {
        let names = self.names("app-data")?;
        Ok(names.iter().map(PackageId::to_string).collect())
    }

    /// The folders with a valid ID, sorted.
    fn names(&self, folder: &str) -> Result<Vec<PackageId>> {
        let unreadable = failed("A folder of RustHost could not be read");
        let entries = match fs::read_dir(self.data.join(folder)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            entries => entries.map_err(&unreadable)?,
        };
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.map_err(&unreadable)?;
            if entry.file_type().map_err(&unreadable)?.is_dir()
                && let Some(id) = entry
                    .file_name()
                    .to_str()
                    .and_then(|name| name.parse().ok())
            {
                names.push(id);
            }
        }
        names.sort_unstable_by(|a: &PackageId, b| a.as_str().cmp(b.as_str()));
        Ok(names)
    }

    /// Where archives are. Never a place that the server publishes, or that
    /// other accounts can open.
    pub fn destination(&self, call: &Call) -> Result<PathBuf> {
        let chosen = call.settings::<Settings>()?.destination;
        if chosen.is_empty() {
            return self.own_backups();
        }
        let chosen = Path::new(&chosen);
        if !chosen.is_absolute() {
            return Err(refuse("the destination must be an absolute path"));
        }
        let unusable = failed("The destination folder cannot be used");
        let resolved = chosen.canonicalize().map_err(&unusable)?;
        if !resolved.is_dir() {
            return Err(refuse("the destination is not a folder"));
        }
        if overlap(&resolved, &self.data.canonicalize().map_err(&unusable)?) {
            return Err(refuse(
                "the destination must be separate from the data folder of RustHost",
            ));
        }
        self.check_destination(&resolved)?;
        #[cfg(unix)]
        Self::check_private(&resolved)?;
        Ok(resolved)
    }

    /// The backup folder in the data folder, which also gets replaced data.
    pub fn own_backups(&self) -> Result<PathBuf> {
        let own = self.data.join(BACKUPS);
        self.check_destination(&own)?;
        private_dir(&own).map_err(failed("The backup folder could not be created"))?;
        // A link could lead into the site.
        plain(&own).map_err(failed("The backup folder cannot be used"))?;
        #[cfg(unix)]
        Self::check_private(&own)?;
        Ok(own)
    }

    fn check_destination(&self, folder: &Path) -> Result<()> {
        let config = Config::parse(&self.settings()?.unwrap_or_default())?;
        let unusable = failed("The backup folder cannot be used");
        let folder = resolve(folder).map_err(&unusable)?;
        let configured = resolve(&self.data.join(config.site())).map_err(&unusable)?;
        let selected = resolve(&self.host.site_root).map_err(&unusable)?;
        if overlap(&folder, &selected) || overlap(&folder, &configured) {
            return Err(refuse(
                "the backup folder and the site folder overlap, so archives could be public; \
                 change the destination, or [site] directory in settings.toml",
            ));
        }
        Ok(())
    }

    #[cfg(unix)]
    fn check_private(folder: &Path) -> Result<()> {
        use std::os::unix::fs::PermissionsExt as _;
        let unusable = failed("The backup folder cannot be used");
        let found = fs::metadata(folder).map_err(&unusable)?;
        if found.permissions().mode() & 0o077 != 0 {
            return Err(refuse(format!(
                "other accounts can open the backup folder; make it private with \
                     `chmod 700 '{}'`, or choose one on a disk that has permissions",
                folder.display()
            )));
        }
        Ok(())
    }

    /// An archive in the destination. A name cannot lead anywhere else.
    pub fn archive(&self, call: &Call, name: &str) -> Result<PathBuf> {
        let is_name = !name.starts_with('.')
            && !name.contains(['/', '\\', ':'])
            && Path::new(name).extension().is_some_and(|end| end == "tar");
        if !is_name {
            return Err(refuse("name an archive from rusthost-backup.list"));
        }
        let path = self.destination(call)?.join(name);
        if !fs::symlink_metadata(&path).is_ok_and(|found| found.is_file()) {
            return Err(refuse("there is no such archive"));
        }
        Ok(path)
    }

    /// The Arti plugin's state, which holds the address of the onion service.
    pub fn onion_unit() -> String {
        format!("plugins/{ARTI}/state")
    }
}

pub fn owner(folder: &Path) -> Result<Option<Owner>> {
    read_text(&folder.join("owner.toml"), "The owner of the data")?
        .map(|text| Owner::parse(&text))
        .transpose()
}

impl Owner {
    pub fn parse(text: &str) -> Result<Self> {
        toml::from_str(text).map_err(|_error| refuse("owner.toml is damaged"))
    }
}
