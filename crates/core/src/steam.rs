//! M1 Steam Detector: domain types and trait. No I/O here.

use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SteamId64(pub u64);

/// Only these two fields may ever be persisted (spec section 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamUser {
    pub id: SteamId64,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameInstall {
    pub path: PathBuf,
    /// Unknown when the user picks the folder by hand.
    pub build_id: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteamError {
    SteamNotFound,
    GameNotInstalled,
    NoUser,
    InvalidInstall(PathBuf),
    Unreadable(PathBuf),
    Malformed(PathBuf),
}

impl fmt::Display for SteamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SteamNotFound => write!(f, "Steam was not found"),
            Self::GameNotInstalled => write!(f, "Deadlock is not installed"),
            Self::NoUser => write!(f, "no Steam user was found"),
            Self::InvalidInstall(p) => write!(f, "not a Deadlock folder: {}", p.display()),
            Self::Unreadable(p) => write!(f, "could not read {}", p.display()),
            Self::Malformed(p) => write!(f, "unexpected format in {}", p.display()),
        }
    }
}

impl std::error::Error for SteamError {}

pub trait SteamLocator {
    fn find_install(&self) -> Result<GameInstall, SteamError>;
    fn current_user(&self) -> Result<SteamUser, SteamError>;
    /// Manual override.
    fn validate_install(&self, path: &Path) -> Result<GameInstall, SteamError>;
}
