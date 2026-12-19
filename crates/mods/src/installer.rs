//! Turns a downloaded archive into mods in the library. Archives are untrusted.
//!
//! Nothing here touches the game folder. Deploying mods to the game comes later.
//!
//! Rules: only `.vpk` entries are extracted, stored folder paths are ignored,
//! names must be plain, and entry count, entry size and total size are capped.

use std::fs::{self, File};
use std::io::{BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use hub_core::mods::{
    CatalogRepository, InstalledMod, ModError, ModId, ModOrigin, ModRecord, VpkFiles,
};
use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::vpk;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_entries: usize,
    pub max_entry_bytes: u64,
    pub max_total_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_entries: 2_000,
            max_entry_bytes: 2 * 1024 * 1024 * 1024,
            max_total_bytes: 4 * 1024 * 1024 * 1024,
        }
    }
}

pub struct Installer<R> {
    repo: R,
    library_dir: PathBuf,
    staging_dir: PathBuf,
    limits: Limits,
}

impl<R: CatalogRepository> Installer<R> {
    pub fn new(repo: R, library_dir: PathBuf, staging_dir: PathBuf) -> Self {
        Self {
            repo,
            library_dir,
            staging_dir,
            limits: Limits::default(),
        }
    }

    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Installs a `.zip` or a loose `.vpk`. Each VPK set found becomes one mod.
    /// If anything fails, nothing is left behind.
    pub fn install_archive(
        &self,
        archive: &Path,
        origin: ModOrigin,
        name: &str,
        remote_stamp: Option<i64>,
        installed_at: i64,
    ) -> Result<Vec<InstalledMod>, ModError> {
        let work = StagingDir::create(&self.staging_dir)?;
        let groups = match extension(archive).as_str() {
            "zip" => extract_zip(archive, work.path(), &self.limits)?,
            "vpk" => copy_loose_vpk(archive, work.path(), &self.limits)?,
            _ => return Err(ModError::UnsupportedArchive),
        };

        let sets = find_sets(&groups);
        if sets.is_empty() {
            return Err(ModError::NoVpkInArchive);
        }

        // Check everything before saving anything.
        let mut prepared = Vec::new();
        for set in sets {
            let paths = vpk::read_asset_paths_from_file(&set.dir)?;
            let sha256 = hash_set(&set)?;
            prepared.push((set, paths, sha256));
        }

        let many = prepared.len() > 1;
        let mut installed: Vec<InstalledMod> = Vec::new();
        for (set, paths, sha256) in prepared {
            let dir_name = file_name(&set.dir);
            let mod_name = if many {
                format!("{name} ({})", dir_name.trim_end_matches(".vpk"))
            } else {
                name.to_owned()
            };
            let record = ModRecord {
                name: mod_name,
                origin: origin.clone(),
                remote_stamp,
                files: VpkFiles {
                    dir: dir_name,
                    chunks: set.chunks.iter().map(|c| file_name(c)).collect(),
                    sha256,
                },
                installed_at,
            };
            match self.save(&set, &record, &paths) {
                Ok(id) => installed.push(InstalledMod { id, record }),
                Err(e) => {
                    for done in &installed {
                        self.discard(done.id);
                    }
                    return Err(e);
                }
            }
        }
        Ok(installed)
    }

    /// Removes a mod from the library and the catalog. It does not touch the game folder.
    pub fn remove(&self, id: ModId) -> Result<(), ModError> {
        self.repo.get_mod(id)?.ok_or(ModError::NotFound)?;
        self.repo.remove_mod(id)?;
        let _ = fs::remove_dir_all(self.mod_dir(id));
        Ok(())
    }

    fn mod_dir(&self, id: ModId) -> PathBuf {
        self.library_dir.join(id.0.to_string())
    }

    fn save(
        &self,
        set: &StagedSet,
        record: &ModRecord,
        paths: &[String],
    ) -> Result<ModId, ModError> {
        let id = self.repo.insert_mod(record)?;
        let result = self.place(id, set).and_then(|()| {
            self.repo.save_asset_paths(id, paths)?;
            Ok(())
        });
        match result {
            Ok(()) => Ok(id),
            Err(e) => {
                self.discard(id);
                Err(e)
            }
        }
    }

    fn place(&self, id: ModId, set: &StagedSet) -> Result<(), ModError> {
        let dir = self.mod_dir(id);
        fs::create_dir_all(&dir).map_err(|_| ModError::Io(dir.clone()))?;
        for file in std::iter::once(&set.dir).chain(&set.chunks) {
            let target = dir.join(file_name(file));
            move_file(file, &target)?;
        }
        Ok(())
    }

    fn discard(&self, id: ModId) {
        let _ = self.repo.remove_mod(id);
        let _ = fs::remove_dir_all(self.mod_dir(id));
    }
}

// ------------------------------------------------------------- extraction

struct StagedSet {
    dir: PathBuf,
    chunks: Vec<PathBuf>,
}

/// A scratch folder that is deleted when dropped.
struct StagingDir(PathBuf);

impl StagingDir {
    fn create(parent: &Path) -> Result<Self, ModError> {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "extract-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::SeqCst)
        );
        let path = parent.join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).map_err(|_| ModError::Io(path.clone()))?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Returns the files extracted, one list per folder the archive stored them in.
fn extract_zip(
    archive: &Path,
    work: &Path,
    limits: &Limits,
) -> Result<Vec<Vec<PathBuf>>, ModError> {
    let file = File::open(archive).map_err(|_| ModError::Io(archive.to_path_buf()))?;
    let mut zip =
        ZipArchive::new(BufReader::new(file)).map_err(|_| ModError::UnsupportedArchive)?;
    if zip.len() > limits.max_entries {
        return Err(ModError::UnsafeArchive);
    }

    let mut folders: Vec<String> = Vec::new();
    let mut groups: Vec<Vec<PathBuf>> = Vec::new();
    let mut total = 0u64;

    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|_| ModError::UnsupportedArchive)?;
        if entry.is_dir() {
            continue;
        }
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170_000 == 0o120_000)
        {
            return Err(ModError::UnsafeArchive);
        }

        // Keep only the last part of the stored path.
        let stored = entry
            .name()
            .map_err(|_| ModError::UnsafeArchive)?
            .replace('\\', "/");
        let (folder, base) = stored.rsplit_once('/').unwrap_or(("", &stored));
        if !base.to_ascii_lowercase().ends_with(".vpk") {
            continue;
        }
        let base = safe_file_name(base)?;
        if entry.size() > limits.max_entry_bytes {
            return Err(ModError::UnsafeArchive);
        }

        let key = folder.to_ascii_lowercase();
        let index = match folders.iter().position(|f| *f == key) {
            Some(index) => index,
            None => {
                folders.push(key);
                groups.push(Vec::new());
                folders.len() - 1
            }
        };
        let group_dir = work.join(index.to_string());
        fs::create_dir_all(&group_dir).map_err(|_| ModError::Io(group_dir.clone()))?;

        // Windows ignores case in file names, so the check must too.
        let lowered = base.to_ascii_lowercase();
        if groups[index]
            .iter()
            .any(|p| file_name(p).to_ascii_lowercase() == lowered)
        {
            return Err(ModError::UnsafeArchive);
        }

        let dest = group_dir.join(&base);
        let mut out = File::create_new(&dest).map_err(|e| match e.kind() {
            ErrorKind::AlreadyExists => ModError::UnsafeArchive,
            _ => ModError::Io(dest.clone()),
        })?;
        let written = copy_capped(&mut entry, &mut out, limits.max_entry_bytes, &dest)?;
        total = total.saturating_add(written);
        if total > limits.max_total_bytes {
            return Err(ModError::UnsafeArchive);
        }
        groups[index].push(dest);
    }
    Ok(groups)
}

fn copy_loose_vpk(
    source: &Path,
    work: &Path,
    limits: &Limits,
) -> Result<Vec<Vec<PathBuf>>, ModError> {
    let base = safe_file_name(&file_name(source))?;
    let group_dir = work.join("0");
    fs::create_dir_all(&group_dir).map_err(|_| ModError::Io(group_dir.clone()))?;
    let dest = group_dir.join(base);

    let mut input = File::open(source).map_err(|_| ModError::Io(source.to_path_buf()))?;
    let mut out = File::create_new(&dest).map_err(|_| ModError::Io(dest.clone()))?;
    copy_capped(&mut input, &mut out, limits.max_entry_bytes, &dest)?;
    Ok(vec![vec![dest]])
}

/// Copies at most `cap` bytes. Going over is an error, whatever the archive claimed.
fn copy_capped<R: Read>(
    input: &mut R,
    out: &mut File,
    cap: u64,
    dest: &Path,
) -> Result<u64, ModError> {
    let io = || ModError::Io(dest.to_path_buf());
    let mut buffer = vec![0u8; 64 * 1024];
    let mut written = 0u64;
    loop {
        let read = input
            .read(&mut buffer)
            .map_err(|_| ModError::UnsafeArchive)?;
        if read == 0 {
            return Ok(written);
        }
        written += read as u64;
        if written > cap {
            return Err(ModError::UnsafeArchive);
        }
        out.write_all(&buffer[..read]).map_err(|_| io())?;
    }
}

/// Plain file names only. Rejects anything odd instead of cleaning it up.
fn safe_file_name(name: &str) -> Result<String, ModError> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || " ._()+-".contains(c);
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    let numbered = |prefix: &str| {
        stem.len() == 4 && stem.starts_with(prefix) && stem.ends_with(|c: char| c.is_ascii_digit())
    };
    // Windows treats these as devices, not files.
    let reserved =
        ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) || numbered("COM") || numbered("LPT");
    let bad = name.is_empty()
        || name.len() > 100
        || name.starts_with('.')
        || name.ends_with([' ', '.'])
        || !name.chars().all(allowed)
        || reserved;
    if bad {
        return Err(ModError::UnsafeArchive);
    }
    Ok(name.to_owned())
}

// ------------------------------------------------------------- VPK sets

/// `pak01_000.vpk` style: ends with an underscore and three digits.
fn chunk_prefix(file: &str) -> Option<&str> {
    let stem = file.strip_suffix(".vpk")?;
    let (prefix, digits) = stem.rsplit_once('_')?;
    (digits.len() == 3 && digits.bytes().all(|b| b.is_ascii_digit())).then_some(prefix)
}

fn find_sets(groups: &[Vec<PathBuf>]) -> Vec<StagedSet> {
    let mut sets = Vec::new();
    for group in groups {
        let names: Vec<(String, &PathBuf)> = group
            .iter()
            .map(|p| (file_name(p).to_ascii_lowercase(), p))
            .collect();
        for (name, path) in &names {
            if let Some(prefix) = name.strip_suffix("_dir.vpk") {
                let mut chunks: Vec<PathBuf> = names
                    .iter()
                    .filter(|(other, _)| chunk_prefix(other) == Some(prefix))
                    .map(|(_, p)| (*p).clone())
                    .collect();
                chunks.sort();
                sets.push(StagedSet {
                    dir: (*path).clone(),
                    chunks,
                });
            } else if chunk_prefix(name).is_none() {
                // A single .vpk that is not part of a numbered set.
                sets.push(StagedSet {
                    dir: (*path).clone(),
                    chunks: Vec::new(),
                });
            }
        }
    }
    sets
}

fn hash_set(set: &StagedSet) -> Result<String, ModError> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    for path in std::iter::once(&set.dir).chain(&set.chunks) {
        let mut file = File::open(path).map_err(|_| ModError::Io(path.clone()))?;
        loop {
            let read = file
                .read(&mut buffer)
                .map_err(|_| ModError::Io(path.clone()))?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn move_file(from: &Path, to: &Path) -> Result<(), ModError> {
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // Different volumes: copy, then remove the original.
    fs::copy(from, to).map_err(|_| ModError::Io(to.to_path_buf()))?;
    let _ = fs::remove_file(from);
    Ok(())
}
