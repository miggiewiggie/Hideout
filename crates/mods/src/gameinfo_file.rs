//! Changes `gameinfo.gi` on disk, safely.
//!
//! Every change: check the game is closed, back up, write a temp file next to
//! the original, sync it, check again, rename it over the original, then verify.

use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use hub_core::lifecycle::WriteGate;
use hub_core::mods::{ConfigPatcher, ModError, PatchStatus};
use sha2::{Digest, Sha256};

use crate::config_patcher;

const MAX_BYTES: u64 = 4 * 1024 * 1024;

pub struct GameInfoPatcher<G> {
    path: PathBuf,
    backup_dir: PathBuf,
    gate: G,
}

impl<G: WriteGate> GameInfoPatcher<G> {
    /// `path` is `gameinfo.gi`. Backups go in `backup_dir`, outside the game folder.
    pub fn new(path: PathBuf, backup_dir: PathBuf, gate: G) -> Self {
        Self {
            path,
            backup_dir,
            gate,
        }
    }

    fn io(&self) -> ModError {
        ModError::Io(self.path.clone())
    }

    fn read(&self) -> Result<String, ModError> {
        let file = File::open(&self.path).map_err(|e| match e.kind() {
            ErrorKind::NotFound => ModError::GameInfoMissing,
            _ => self.io(),
        })?;
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| self.io())?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(ModError::GameInfoMalformed);
        }
        String::from_utf8(bytes).map_err(|_| ModError::GameInfoMalformed)
    }

    fn change(&self, transform: fn(&str) -> Result<String, ModError>) -> Result<(), ModError> {
        self.gate.ensure_writable()?;
        let original = self.read()?;
        let updated = transform(&original)?;
        if updated == original {
            return Ok(());
        }

        self.back_up(&original)?;
        self.replace(&updated)?;

        if self.read()? != updated {
            // Put the original back. Nothing more we can safely do.
            let _ = self.replace(&original);
            return Err(self.io());
        }
        Ok(())
    }

    /// Saves `text` as `gameinfo.gi.<unix time>.<sha256>.bak`, unless a backup
    /// with the same content already exists. Verifies what it wrote.
    fn back_up(&self, text: &str) -> Result<(), ModError> {
        let hash = sha256_hex(text.as_bytes());
        let suffix = format!(".{hash}.bak");
        let err = || ModError::Io(self.backup_dir.clone());

        fs::create_dir_all(&self.backup_dir).map_err(|_| err())?;
        let exists = fs::read_dir(&self.backup_dir)
            .map_err(|_| err())?
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().ends_with(&suffix));
        if exists {
            return Ok(());
        }

        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let path = self
            .backup_dir
            .join(format!("gameinfo.gi.{seconds}{suffix}"));
        let mut file = File::create_new(&path).map_err(|_| err())?;
        file.write_all(text.as_bytes()).map_err(|_| err())?;
        file.sync_all().map_err(|_| err())?;

        let saved = fs::read(&path).map_err(|_| err())?;
        if sha256_hex(&saved) != hash {
            let _ = fs::remove_file(&path);
            return Err(err());
        }
        Ok(())
    }

    /// Temp file on the same volume, sync, check the gate again, then rename.
    fn replace(&self, text: &str) -> Result<(), ModError> {
        let temp = temp_path(&self.path);
        let result = self.write_and_rename(&temp, text);
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }

    fn write_and_rename(&self, temp: &Path, text: &str) -> Result<(), ModError> {
        let mut file = File::create(temp).map_err(|_| self.io())?;
        file.write_all(text.as_bytes()).map_err(|_| self.io())?;
        file.sync_all().map_err(|_| self.io())?;
        drop(file);

        self.gate.ensure_writable()?;
        fs::rename(temp, &self.path).map_err(|_| self.io())
    }
}

impl<G: WriteGate> ConfigPatcher for GameInfoPatcher<G> {
    fn status(&self) -> Result<PatchStatus, ModError> {
        config_patcher::status(&self.read()?)
    }

    fn apply(&self) -> Result<(), ModError> {
        self.change(config_patcher::apply)
    }

    fn remove(&self) -> Result<(), ModError> {
        self.change(config_patcher::remove)
    }
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".hideout.tmp");
    path.with_file_name(name)
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
