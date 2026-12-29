//! What the plugin has to know about the data folder around it. The protocol
//! has no service for this yet, so everything is read from `RustHost`'s files.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Component, Path, PathBuf},
};

use rusthost_package::{Version, id::PackageId, signature::PublisherKey};
use rusthost_plugin::Call;
use serde::Deserialize;

use crate::{
    Result,
    api::Installed,
    failed, internal, refuse,
    storage::{plain, private_dir, read_text},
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
        let is_name = matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none();
        if !is_name
            || ["app-data", BACKUPS, "plugins", "runtime", SETTINGS]
                .iter()
                .any(|name| name.eq_ignore_ascii_case(config.site()))
        {
            return Err(refuse(
                "the site folder in settings.toml cannot be backed up",
            ));
        }
        Ok(config)
    }

    pub fn site(&self) -> &str {
        self.site.directory.as_deref().unwrap_or("site")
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
struct Control {
    address: String,
}

#[derive(Deserialize)]
struct Settings {
    destination: String,
}

pub struct Instance {
    pub data: PathBuf,
    pub state: PathBuf,
}

impl Instance {
    pub fn open(call: &Call) -> Result<Self> {
        let state = call.state_dir().to_owned();
        let folders: Vec<_> = state.ancestors().skip(1).take(3).collect();
        let [own, plugins, data] = folders.as_slice() else {
            return Err(internal("the plugin's folder is not where it should be"));
        };
        if !own.ends_with(env!("CARGO_PKG_NAME")) || !plugins.ends_with("plugins") {
            return Err(internal("the plugin's folder is not where it should be"));
        }
        let data = data.to_path_buf();
        Ok(Self { data, state })
    }

    pub fn config(&self) -> Result<Config> {
        let text = read_text(&self.data.join(SETTINGS), "The server settings")?;
        Config::parse(&text.unwrap_or_default())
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
        owner(&self.data.join(format!("app-data/{id}")))
    }

    /// `RustHost` is changing the site, or was interrupted while it did.
    pub fn check_settled(&self) -> Result<()> {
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
        if self.needs_recovery() {
            return Err(unavailable(
                "a restore was interrupted; run rusthost-backup.recover first",
            ));
        }
        Ok(())
    }

    pub fn journal(&self) -> PathBuf {
        self.state.join("journal.json")
    }

    pub fn needs_recovery(&self) -> bool {
        self.journal().exists()
    }

    /// Whether a server uses the data folder. Its control endpoint answers as
    /// long as it runs, and a file of a crashed one leads nowhere.
    pub fn is_running(&self) -> Result<bool> {
        let path = self.data.join("runtime/control/access.json");
        let Some(text) = read_text(&path, "The control address")? else {
            return Ok(false);
        };
        let control: Control = serde_json::from_str(&text)
            .map_err(|_error| internal("the control address of RustHost is damaged"))?;
        Ok(match connect(&control.address) {
            Ok(()) => true,
            // Anything else may come from a server that is busy.
            Err(error) => !matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ),
        })
    }

    pub fn require_stopped(&self) -> Result<()> {
        if self.is_running()? {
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

    /// Where archives are. Never a place that the server publishes.
    pub fn destination(&self, call: &Call) -> Result<PathBuf> {
        let chosen = call.settings::<Settings>()?.destination;
        if chosen.is_empty() {
            let own = self.data.join(BACKUPS);
            private_dir(&own).map_err(failed("The backup folder could not be created"))?;
            // A link could lead into the site.
            plain(&own).map_err(failed("The backup folder cannot be used"))?;
            return Ok(own);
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
        let data = self.data.canonicalize().map_err(&unusable)?;
        if resolved.starts_with(&data) || data.starts_with(&resolved) {
            return Err(refuse(
                "the destination must be separate from the data folder of RustHost",
            ));
        }
        Ok(resolved)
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
        .map(|text| toml::from_str(&text).map_err(|_error| refuse("owner.toml is damaged")))
        .transpose()
}

#[cfg(unix)]
fn connect(address: &str) -> io::Result<()> {
    std::os::unix::net::UnixStream::connect(address).map(drop)
}

#[cfg(windows)]
fn connect(address: &str) -> io::Result<()> {
    fs::File::options()
        .read(true)
        .write(true)
        .open(address)
        .map(drop)
}
