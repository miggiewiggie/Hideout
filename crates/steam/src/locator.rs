//! Finds Deadlock by reading Steam's files. Read-only.

use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use hub_core::steam::{GameInstall, SteamError, SteamLocator, SteamUser};

use crate::{current_user, find_library, parse_manifest, registry};

const APP_ID: u32 = 1422450;
const MAX_FILE_BYTES: u64 = 1024 * 1024;

pub struct FsLocator {
    roots: Vec<PathBuf>,
}

impl FsLocator {
    /// `roots` are Steam folders to try, in order.
    pub fn new(roots: Vec<PathBuf>) -> Self {
        Self { roots }
    }

    /// The registry's Steam folders first, then the usual install folders.
    pub fn with_default_roots() -> Self {
        let mut roots = registry::steam_roots();
        roots.extend(
            ["ProgramFiles(x86)", "ProgramFiles"]
                .iter()
                .filter_map(std::env::var_os)
                .map(|dir| PathBuf::from(dir).join("Steam")),
        );
        Self {
            roots: registry::clean(roots),
        }
    }

    /// The Steam folders this locator tries, in order.
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }
}

/// `Ok(None)` means the file does not exist.
fn read_capped(path: &Path) -> Result<Option<String>, SteamError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(SteamError::Unreadable(path.to_path_buf())),
    };
    let mut text = String::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|e| match e.kind() {
            ErrorKind::InvalidData => SteamError::Malformed(path.to_path_buf()),
            _ => SteamError::Unreadable(path.to_path_buf()),
        })?;
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err(SteamError::Malformed(path.to_path_buf()));
    }
    Ok(Some(text))
}

impl SteamLocator for FsLocator {
    fn find_install(&self) -> Result<GameInstall, SteamError> {
        let mut steam_seen = false;
        for root in &self.roots {
            let list_path = root.join("steamapps").join("libraryfolders.vdf");
            let Some(list) = read_capped(&list_path)? else {
                continue;
            };
            steam_seen = true;

            let library = match find_library(&list, APP_ID) {
                Ok(library) => library,
                Err(SteamError::GameNotInstalled) => continue,
                Err(e) => return Err(e),
            };
            if !library.is_absolute() {
                return Err(SteamError::Malformed(list_path));
            }

            let steamapps = library.join("steamapps");
            let manifest_path = steamapps.join(format!("appmanifest_{APP_ID}.acf"));
            let text = read_capped(&manifest_path)?.ok_or(SteamError::GameNotInstalled)?;
            let manifest = parse_manifest(&text)?;

            let game = steamapps.join("common").join(&manifest.install_dir);
            let mut install = self.validate_install(&game)?;
            install.build_id = manifest.build_id;
            return Ok(install);
        }
        Err(if steam_seen {
            SteamError::GameNotInstalled
        } else {
            SteamError::SteamNotFound
        })
    }

    fn current_user(&self) -> Result<SteamUser, SteamError> {
        for root in &self.roots {
            let path = root.join("config").join("loginusers.vdf");
            if let Some(text) = read_capped(&path)? {
                return current_user(&text);
            }
        }
        Err(SteamError::SteamNotFound)
    }

    fn validate_install(&self, path: &Path) -> Result<GameInstall, SteamError> {
        let marker = path.join("game").join("citadel").join("gameinfo.gi");
        if path.is_absolute() && marker.is_file() {
            Ok(GameInstall {
                path: path.to_path_buf(),
                build_id: None,
            })
        } else {
            Err(SteamError::InvalidInstall(path.to_path_buf()))
        }
    }
}