//! M1 Steam Detector.

mod locator;
mod registry;
mod vdf;

use std::path::PathBuf;

pub use locator::FsLocator;

use hub_core::steam::{SteamError, SteamId64, SteamUser};

fn malformed(file: &str) -> SteamError {
    SteamError::Malformed(PathBuf::from(file))
}

/// Picks the current user from the text of `loginusers.vdf`.
pub fn current_user(text: &str) -> Result<SteamUser, SteamError> {
    let bad = || malformed("loginusers.vdf");
    let root = vdf::parse(text).ok_or_else(bad)?;
    let users = root.block("users").ok_or_else(bad)?;

    // AutoLogin first, then MostRecent, then the newest timestamp.
    let (id, user) = users
        .blocks()
        .max_by_key(|(_, u)| {
            let flag = |key| u.text(key) == Some("1");
            let time: u64 = u
                .text("timestamp")
                .and_then(|t| t.parse().ok())
                .unwrap_or(0);
            (flag("AutoLogin"), flag("MostRecent"), time)
        })
        .ok_or(SteamError::NoUser)?;

    if id.len() != 17 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    Ok(SteamUser {
        id: SteamId64(id.parse().map_err(|_| bad())?),
        display_name: user.text("PersonaName").ok_or_else(bad)?.to_owned(),
    })
}

/// Finds the library that lists `app_id` in `libraryfolders.vdf`.
pub fn find_library(text: &str, app_id: u32) -> Result<PathBuf, SteamError> {
    let bad = || malformed("libraryfolders.vdf");
    let root = vdf::parse(text).ok_or_else(bad)?;
    let libraries = root.block("libraryfolders").ok_or_else(bad)?;
    let app_id = app_id.to_string();

    let (_, library) = libraries
        .blocks()
        .find(|(_, l)| l.block("apps").is_some_and(|a| a.text(&app_id).is_some()))
        .ok_or(SteamError::GameNotInstalled)?;
    library.text("path").map(PathBuf::from).ok_or_else(bad)
}

#[derive(Debug, PartialEq, Eq)]
pub struct Manifest {
    pub install_dir: String,
    pub build_id: Option<u64>,
}

/// Reads the fields we need from `appmanifest_1422450.acf`.
pub fn parse_manifest(text: &str) -> Result<Manifest, SteamError> {
    let bad = || malformed("appmanifest_1422450.acf");
    let root = vdf::parse(text).ok_or_else(bad)?;
    let app = root.block("AppState").ok_or_else(bad)?;
    let install_dir = app.text("installdir").ok_or_else(bad)?;

    // Must be one plain folder name, so it can't escape the library.
    if matches!(install_dir, "" | "." | "..") || install_dir.contains(['/', '\\', ':']) {
        return Err(bad());
    }
    Ok(Manifest {
        install_dir: install_dir.to_owned(),
        build_id: app.text("buildid").and_then(|b| b.parse().ok()),
    })
}