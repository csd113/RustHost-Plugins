//! Arguments and results of the operations.

use rusthost_package::{Version, id::PackageId, signature::PublisherKey};
use serde::{Deserialize, Serialize};

/// The version of the archive format.
pub const FORMAT: u32 = 1;

/// The host has checked the arguments against the schemas.
#[derive(Deserialize)]
pub struct NoArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Named {
    pub archive: String,
}

/// Identity material that a backup has only if the operator asks for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Sensitive {
    AppSecrets,
    Tls,
    OnionIdentity,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Create {
    /// `site`, or the ID of an application for its data alone.
    #[serde(default = "site")]
    pub target: String,
    #[serde(default)]
    pub include: Vec<Sensitive>,
}

fn site() -> String {
    "site".to_owned()
}

/// Parts of an archive that a restore leaves out unless asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Extra {
    Settings,
    Tls,
    OnionIdentity,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Restore {
    pub archive: String,
    #[serde(default)]
    pub include: Vec<Extra>,
    #[serde(default)]
    pub confirm: Option<String>,
}

#[derive(Serialize)]
pub struct Status {
    pub running: bool,
    pub recovery_needed: bool,
    pub destination: String,
    pub site: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    pub app_data: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Static,
    App,
    /// The data of an application without its code.
    AppData,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct App {
    pub id: PackageId,
    pub version: Version,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<PublisherKey>,
    /// Plugins that the operator let it use.
    pub plugins: Vec<PackageId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Installed {
    pub id: PackageId,
    pub version: Version,
}

/// `backup.json`, the first entry of every archive.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: u32,
    pub created: String,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<App>,
    /// What was installed. Archives hold no programs.
    pub plugins: Vec<Installed>,
    pub sensitive: Vec<Sensitive>,
}

#[derive(Serialize)]
pub struct Created {
    pub archive: String,
    pub bytes: u64,
    pub files: u64,
    /// Links and special files in the site folder, which are never served.
    pub skipped: u64,
}

#[derive(Serialize)]
pub struct Verified {
    #[serde(flatten)]
    pub manifest: Manifest,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Serialize)]
pub struct Archives {
    /// Newest first.
    pub archives: Vec<Listed>,
    /// Older ones that did not fit in the answer.
    pub omitted: u64,
}

#[derive(Serialize)]
pub struct Listed {
    pub archive: String,
    pub bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// What happens to the secrets of the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Secrets {
    FromArchive,
    KeptCurrent,
    NotAvailable,
}

#[derive(Serialize)]
pub struct Preview {
    #[serde(flatten)]
    pub manifest: Manifest,
    /// Current data that would be set aside, relative to the data folder.
    pub replaces: Vec<String>,
    pub app_secrets: Secrets,
    /// Plugins that the application may use and that are not installed.
    pub missing_plugins: Vec<PackageId>,
    /// Whether `RustHost` has to be stopped first.
    pub running: bool,
    pub confirmation: String,
}

#[derive(Serialize)]
pub struct Restored {
    pub files: u64,
    /// Where the replaced data is, relative to the data folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaced: Option<String>,
    pub app_secrets: Secrets,
    pub missing_plugins: Vec<PackageId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Recovery {
    NothingToDo,
    RolledBack,
    Completed,
}

#[derive(Serialize)]
pub struct Recovered {
    pub outcome: Recovery,
}
