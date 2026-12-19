//! M2 Mods: domain types and traits. No I/O here.

use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};

use crate::cache::StorageError;
use crate::lifecycle::LifecycleError;

/// `pak01_dir.vpk` to `pak99_dir.vpk`. The game reads no more than this per folder.
pub const MAX_ENABLED_MODS: usize = 99;

// ---------------------------------------------------------------- remote

/// Unix seconds throughout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteMod {
    pub id: u64,
    pub name: String,
    pub author: String,
    pub category: String,
    pub description: String,
    pub thumbnail_url: Option<String>,
    pub date_modified: i64,
    pub version: Option<String>,
    /// Filled by `details`. May be empty in list results.
    pub files: Vec<RemoteFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFile {
    pub id: u64,
    pub file_name: String,
    pub size_bytes: u64,
    pub download_url: String,
    pub date_added: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteCategory {
    pub id: u64,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Default,
    Newest,
    RecentlyUpdated,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListQuery {
    /// Starts at 1.
    pub page: u32,
    pub per_page: u32,
    pub search: Option<String>,
    pub category_id: Option<u64>,
    pub sort: SortOrder,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub page: u32,
    pub total: u64,
}

/// A staged download. It stays in the app's cache folder, never the game folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedArchive {
    pub path: PathBuf,
    pub size_bytes: u64,
}

pub trait ModSource {
    fn list(
        &self,
        query: &ListQuery,
    ) -> impl Future<Output = Result<Page<RemoteMod>, ModError>> + Send;

    fn details(&self, id: u64) -> impl Future<Output = Result<RemoteMod, ModError>> + Send;

    fn categories(&self) -> impl Future<Output = Result<Vec<RemoteCategory>, ModError>> + Send;
}

pub trait Downloader {
    /// Saves into `staging_dir`. Enforces the size cap and HTTPS-only rule.
    fn download(
        &self,
        file: &RemoteFile,
        staging_dir: &Path,
    ) -> impl Future<Output = Result<StagedArchive, ModError>> + Send;
}

// ----------------------------------------------------------------- local

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ModId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProfileId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModOrigin {
    GameBanana { mod_id: u64, file_id: u64 },
    Local,
}

/// One mod is one VPK set: a `_dir.vpk` and its `_NNN.vpk` chunks.
/// Names are relative to that mod's folder in the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VpkFiles {
    pub dir: String,
    pub chunks: Vec<String>,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModRecord {
    pub name: String,
    pub origin: ModOrigin,
    /// The remote `date_modified` at install time. Compared when checking for updates.
    pub remote_stamp: Option<i64>,
    pub files: VpkFiles,
    pub installed_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledMod {
    pub id: ModId,
    pub record: ModRecord,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileEntry {
    pub mod_id: ModId,
    pub enabled: bool,
}

/// `entries` are in load order. The first enabled entry gets `pak01` and wins conflicts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub id: ProfileId,
    pub name: String,
    pub entries: Vec<ProfileEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameMode {
    Vanilla,
    Modded(ProfileId),
}

/// The same asset path in two or more enabled mods. `mods` is in load order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collision {
    pub path: String,
    pub mods: Vec<ModId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModUpdate {
    pub mod_id: ModId,
    pub remote_id: u64,
    pub installed_stamp: i64,
    pub remote_stamp: i64,
}

/// What `gameinfo.gi` looks like to us right now.
/// Both can be true: we can sit alongside another manager and warn about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatchStatus {
    /// Our marked lines are present.
    pub ours: bool,
    /// Another manager's markers are present. We warn and leave its lines alone.
    pub other_manager: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepairOutcome {
    NothingToDo,
    /// A game update replaced `gameinfo.gi`, and we patched the new file.
    Repatched,
}

// ----------------------------------------------------------------- traits

/// Persistence. Implemented by the `storage` crate.
pub trait CatalogRepository {
    fn list_mods(&self) -> Result<Vec<InstalledMod>, StorageError>;
    fn get_mod(&self, id: ModId) -> Result<Option<InstalledMod>, StorageError>;
    fn insert_mod(&self, record: &ModRecord) -> Result<ModId, StorageError>;
    fn update_mod(&self, id: ModId, record: &ModRecord) -> Result<(), StorageError>;
    fn remove_mod(&self, id: ModId) -> Result<(), StorageError>;

    /// Asset paths inside a mod's VPK, saved at import for collision checks.
    fn asset_paths(&self, id: ModId) -> Result<Vec<String>, StorageError>;
    fn save_asset_paths(&self, id: ModId, paths: &[String]) -> Result<(), StorageError>;

    fn list_profiles(&self) -> Result<Vec<Profile>, StorageError>;
    fn get_profile(&self, id: ProfileId) -> Result<Option<Profile>, StorageError>;
    fn create_profile(&self, name: &str) -> Result<ProfileId, StorageError>;
    fn save_profile(&self, profile: &Profile) -> Result<(), StorageError>;
    fn delete_profile(&self, id: ProfileId) -> Result<(), StorageError>;

    fn game_mode(&self) -> Result<GameMode, StorageError>;
    fn set_game_mode(&self, mode: GameMode) -> Result<(), StorageError>;
}

/// Edits only the `SearchPaths` block of `gameinfo.gi`.
/// Every write checks the `WriteGate` first.
pub trait ConfigPatcher {
    fn status(&self) -> Result<PatchStatus, ModError>;
    /// Adds our marked line above `Game citadel`. Safe to call twice.
    fn apply(&self) -> Result<(), ModError>;
    /// Removes only what sits between our markers.
    fn remove(&self) -> Result<(), ModError>;
}

/// What the UI calls. Implemented in the `mods` crate.
pub trait ModDeployer {
    /// Warnings only. Writes nothing.
    fn collisions(&self, profile: &Profile) -> Result<Vec<Collision>, ModError>;
    /// Copies the enabled mods into our addons folder as `pakNN_dir.vpk`, then patches.
    fn apply(&self, profile: &Profile) -> Result<(), ModError>;
    /// Vanilla Mode. Removes our line. The library and deployed files stay.
    fn go_vanilla(&self) -> Result<(), ModError>;
    /// Re-patches after a game update replaced `gameinfo.gi`.
    fn repair(&self) -> Result<RepairOutcome, ModError>;
}

// ----------------------------------------------------------------- errors

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModError {
    Network,
    RateLimited,
    /// The API answered, but not in the shape we expect.
    UnexpectedResponse,
    NotFound,
    UnsupportedArchive,
    /// A path inside the archive tried to escape, or a limit was exceeded.
    UnsafeArchive,
    NoVpkInArchive,
    InvalidVpk,
    TooManyMods,
    /// A file we did not create is where one of ours needs to go.
    ForeignFile(PathBuf),
    GameInfoMissing,
    GameInfoMalformed,
    Lifecycle(LifecycleError),
    Storage(StorageError),
    Io(PathBuf),
}

impl fmt::Display for ModError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network => write!(f, "could not reach GameBanana"),
            Self::RateLimited => write!(f, "GameBanana asked us to slow down"),
            Self::UnexpectedResponse => write!(f, "GameBanana sent an unexpected answer"),
            Self::NotFound => write!(f, "not found"),
            Self::UnsupportedArchive => write!(f, "only .zip and .vpk files are supported"),
            Self::UnsafeArchive => write!(f, "the archive was rejected as unsafe"),
            Self::NoVpkInArchive => write!(f, "no .vpk file was found in the archive"),
            Self::InvalidVpk => write!(f, "the .vpk file is not valid"),
            Self::TooManyMods => write!(f, "at most {MAX_ENABLED_MODS} mods can be enabled"),
            Self::ForeignFile(p) => write!(f, "another file is in the way: {}", p.display()),
            Self::GameInfoMissing => write!(f, "gameinfo.gi was not found"),
            Self::GameInfoMalformed => write!(f, "could not find SearchPaths in gameinfo.gi"),
            Self::Lifecycle(e) => write!(f, "{e}"),
            Self::Storage(e) => write!(f, "{e}"),
            Self::Io(p) => write!(f, "file error at {}", p.display()),
        }
    }
}

impl std::error::Error for ModError {}

impl From<LifecycleError> for ModError {
    fn from(e: LifecycleError) -> Self {
        Self::Lifecycle(e)
    }
}

impl From<StorageError> for ModError {
    fn from(e: StorageError) -> Self {
        Self::Storage(e)
    }
}
