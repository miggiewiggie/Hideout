//! Puts the enabled mods of a profile into our own addons folder.
//!
//! Files are named `pak01_dir.vpk`, `pak02_dir.vpk` and so on, in profile order,
//! so the first mod wins conflicts. Only files we deployed are ever replaced.
//!
//! A multi-file switch is crash-safe. A journal records each phase, and
//! `recover` either rolls the folder back or finishes the job:
//!
//! ```text
//! copy to staging  ->  prepared  ->  moving-old  ->  placing-new  ->  committed
//!   (nothing live        roll back     roll back        roll back      roll forward
//!    has changed)
//! ```

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use hub_core::lifecycle::WriteGate;
use hub_core::mods::{
    CatalogRepository, Collision, ConfigPatcher, GameMode, ModDeployer, ModError, ModId, Profile,
    RepairOutcome, MAX_ENABLED_MODS,
};

const MANIFEST: &str = ".hideout-manifest";
const JOURNAL: &str = ".hideout-journal";
const STAGING: &str = ".hideout-staging";
const OLD: &str = ".hideout-old";

pub struct Deployer<R, P, G> {
    repo: R,
    patcher: P,
    gate: G,
    library_dir: PathBuf,
    addons_dir: PathBuf,
    fail_after: Cell<Option<u32>>,
}

impl<R: CatalogRepository, P: ConfigPatcher, G: WriteGate> Deployer<R, P, G> {
    pub fn new(repo: R, patcher: P, gate: G, library_dir: PathBuf, addons_dir: PathBuf) -> Self {
        Self {
            repo,
            patcher,
            gate,
            library_dir,
            addons_dir,
            fail_after: Cell::new(None),
        }
    }

    /// For tests only: makes the Nth file operation fail, like a crash would.
    #[doc(hidden)]
    pub fn fail_after_operations(self, count: u32) -> Self {
        self.fail_after.set(Some(count));
        self
    }

    /// Finishes or rolls back a deployment that was interrupted.
    /// Returns true if there was something to recover.
    pub fn recover(&self) -> Result<bool, ModError> {
        let journal_path = self.addons_dir.join(JOURNAL);
        let text = match fs::read_to_string(&journal_path) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                // A crash while copying leaves only scratch files.
                let staging = self.addons_dir.join(STAGING);
                if staging.exists() {
                    self.gate.ensure_writable()?;
                    let _ = fs::remove_dir_all(staging);
                    return Ok(true);
                }
                return Ok(false);
            }
            Err(_) => return Err(ModError::Io(journal_path)),
        };
        self.gate.ensure_writable()?;
        let journal = Journal::parse(&text).ok_or_else(|| ModError::Io(journal_path.clone()))?;

        let staging = self.addons_dir.join(STAGING);
        let old_dir = self.addons_dir.join(OLD);
        match journal.state {
            State::Prepared => {}
            State::MovingOld => self.restore_old(&journal, &old_dir)?,
            State::PlacingNew => {
                for name in &journal.new {
                    let placed = self.addons_dir.join(name);
                    if !staging.join(name).exists() {
                        let _ = fs::remove_file(placed);
                    }
                }
                self.restore_old(&journal, &old_dir)?;
            }
            State::Committed => self.write_manifest(&journal.new)?,
        }
        let _ = fs::remove_dir_all(&staging);
        let _ = fs::remove_dir_all(&old_dir);
        fs::remove_file(&journal_path).map_err(|_| ModError::Io(journal_path))?;
        Ok(true)
    }

    fn restore_old(&self, journal: &Journal, old_dir: &Path) -> Result<(), ModError> {
        for name in &journal.old {
            let saved = old_dir.join(name);
            if saved.exists() {
                let target = self.addons_dir.join(name);
                fs::rename(&saved, &target).map_err(|_| ModError::Io(target))?;
            }
        }
        Ok(())
    }

    fn step(&self) -> Result<(), ModError> {
        if let Some(left) = self.fail_after.get() {
            if left == 0 {
                return Err(ModError::Io(self.addons_dir.clone()));
            }
            self.fail_after.set(Some(left - 1));
        }
        Ok(())
    }

    fn io(&self, path: &Path) -> ModError {
        ModError::Io(path.to_path_buf())
    }

    /// Names we deployed last time. Anything that isn't a plain pak name is ignored,
    /// so a damaged manifest can never point us at another file.
    fn read_manifest(&self) -> Vec<String> {
        let text = fs::read_to_string(self.addons_dir.join(MANIFEST)).unwrap_or_default();
        text.lines()
            .filter(|line| is_deployed_name(line))
            .map(str::to_owned)
            .collect()
    }

    fn write_manifest(&self, names: &[String]) -> Result<(), ModError> {
        self.step()?;
        let temp = self.addons_dir.join(format!("{MANIFEST}.tmp"));
        let target = self.addons_dir.join(MANIFEST);
        let mut text = names.join("\n");
        text.push('\n');
        write_synced(&temp, text.as_bytes()).map_err(|_| self.io(&temp))?;
        fs::rename(&temp, &target).map_err(|_| self.io(&target))
    }

    fn write_journal(&self, journal: &Journal) -> Result<(), ModError> {
        self.step()?;
        let temp = self.addons_dir.join(format!("{JOURNAL}.tmp"));
        let target = self.addons_dir.join(JOURNAL);
        write_synced(&temp, journal.render().as_bytes()).map_err(|_| self.io(&temp))?;
        fs::rename(&temp, &target).map_err(|_| self.io(&target))
    }

    fn plan(&self, profile: &Profile) -> Result<Vec<Placement>, ModError> {
        let enabled: Vec<_> = profile.entries.iter().filter(|e| e.enabled).collect();
        if enabled.len() > MAX_ENABLED_MODS {
            return Err(ModError::TooManyMods);
        }
        let mut plan = Vec::new();
        for (index, entry) in enabled.iter().enumerate() {
            let installed = self.repo.get_mod(entry.mod_id)?.ok_or(ModError::NotFound)?;
            let files = &installed.record.files;
            let folder = self.library_dir.join(installed.id.0.to_string());
            let slot = index + 1;

            if !is_plain_name(&files.dir) {
                return Err(ModError::InvalidVpk);
            }
            plan.push(Placement {
                source: folder.join(&files.dir),
                name: format!("pak{slot:02}_dir.vpk"),
            });
            for chunk in &files.chunks {
                let digits = chunk_digits(chunk).ok_or(ModError::InvalidVpk)?;
                if !is_plain_name(chunk) {
                    return Err(ModError::InvalidVpk);
                }
                plan.push(Placement {
                    source: folder.join(chunk),
                    name: format!("pak{slot:02}_{digits}.vpk"),
                });
            }
        }
        Ok(plan)
    }

    /// Refuses to replace a file that we did not put there.
    fn check_for_foreign_files(&self, plan: &[Placement], ours: &[String]) -> Result<(), ModError> {
        for placement in plan {
            let path = self.addons_dir.join(&placement.name);
            if path.exists() && !ours.contains(&placement.name) {
                return Err(ModError::ForeignFile(path));
            }
        }
        Ok(())
    }

    fn deploy(&self, plan: &[Placement], old: &[String]) -> Result<(), ModError> {
        let staging = self.addons_dir.join(STAGING);
        let old_dir = self.addons_dir.join(OLD);
        let new: Vec<String> = plan.iter().map(|p| p.name.clone()).collect();

        // 1. Copy into staging. Nothing live changes yet.
        self.step()?;
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging).map_err(|_| self.io(&staging))?;
        for placement in plan {
            self.step()?;
            let target = staging.join(&placement.name);
            copy_synced(&placement.source, &target).map_err(|_| self.io(&placement.source))?;
        }

        // The copy can take a while. Check again before touching live files.
        self.gate.ensure_writable()?;
        let mut journal = Journal {
            state: State::Prepared,
            old: old.to_vec(),
            new,
        };
        self.write_journal(&journal)?;

        // 2. Move our old files aside.
        journal.state = State::MovingOld;
        self.write_journal(&journal)?;
        self.step()?;
        fs::create_dir_all(&old_dir).map_err(|_| self.io(&old_dir))?;
        for name in old {
            let live = self.addons_dir.join(name);
            if live.exists() {
                self.step()?;
                fs::rename(&live, old_dir.join(name)).map_err(|_| self.io(&live))?;
            }
        }

        // 3. Put the new files in place.
        journal.state = State::PlacingNew;
        self.write_journal(&journal)?;
        for placement in plan {
            self.step()?;
            let live = self.addons_dir.join(&placement.name);
            fs::rename(staging.join(&placement.name), &live).map_err(|_| self.io(&live))?;
        }

        // 4. Commit, then tidy up. After this point a crash rolls forward.
        journal.state = State::Committed;
        self.write_journal(&journal)?;
        self.write_manifest(&journal.new)?;
        self.step()?;
        let _ = fs::remove_dir_all(&old_dir);
        let _ = fs::remove_dir_all(&staging);
        let journal_path = self.addons_dir.join(JOURNAL);
        fs::remove_file(&journal_path).map_err(|_| self.io(&journal_path))
    }
}

impl<R: CatalogRepository, P: ConfigPatcher, G: WriteGate> ModDeployer for Deployer<R, P, G> {
    fn collisions(&self, profile: &Profile) -> Result<Vec<Collision>, ModError> {
        let mut owners: BTreeMap<String, Vec<ModId>> = BTreeMap::new();
        for entry in profile.entries.iter().filter(|e| e.enabled) {
            self.repo.get_mod(entry.mod_id)?.ok_or(ModError::NotFound)?;
            let unique: BTreeSet<String> =
                self.repo.asset_paths(entry.mod_id)?.into_iter().collect();
            for path in unique {
                owners.entry(path).or_default().push(entry.mod_id);
            }
        }
        Ok(owners
            .into_iter()
            .filter(|(_, mods)| mods.len() > 1)
            .map(|(path, mods)| Collision { path, mods })
            .collect())
    }

    fn apply(&self, profile: &Profile) -> Result<(), ModError> {
        self.gate.ensure_writable()?;
        self.recover()?;

        let plan = self.plan(profile)?;
        fs::create_dir_all(&self.addons_dir).map_err(|_| self.io(&self.addons_dir))?;
        let old = self.read_manifest();
        self.check_for_foreign_files(&plan, &old)?;

        if let Err(e) = self.deploy(&plan, &old) {
            // Undo what we can. If this fails too, the next `recover` will do it.
            let _ = self.recover();
            return Err(e);
        }

        self.patcher.apply()?;
        self.repo.set_game_mode(GameMode::Modded(profile.id))?;
        Ok(())
    }

    fn go_vanilla(&self) -> Result<(), ModError> {
        self.gate.ensure_writable()?;
        self.patcher.remove()?;
        self.repo.set_game_mode(GameMode::Vanilla)?;
        Ok(())
    }

    fn repair(&self) -> Result<RepairOutcome, ModError> {
        self.recover()?;
        let GameMode::Modded(_) = self.repo.game_mode()? else {
            return Ok(RepairOutcome::NothingToDo);
        };
        if self.patcher.status()?.ours {
            return Ok(RepairOutcome::NothingToDo);
        }
        // A game update (or another tool) replaced the file. Patch the new one.
        self.patcher.apply()?;
        Ok(RepairOutcome::Repatched)
    }
}

// --------------------------------------------------------------- helpers

struct Placement {
    source: PathBuf,
    name: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Prepared,
    MovingOld,
    PlacingNew,
    Committed,
}

struct Journal {
    state: State,
    old: Vec<String>,
    new: Vec<String>,
}

impl Journal {
    fn render(&self) -> String {
        let state = match self.state {
            State::Prepared => "prepared",
            State::MovingOld => "moving-old",
            State::PlacingNew => "placing-new",
            State::Committed => "committed",
        };
        let mut text = format!("state {state}\n");
        for name in &self.old {
            text.push_str(&format!("old {name}\n"));
        }
        for name in &self.new {
            text.push_str(&format!("new {name}\n"));
        }
        text
    }

    /// Returns None for anything unexpected, including names that aren't ours.
    fn parse(text: &str) -> Option<Self> {
        let mut state = None;
        let (mut old, mut new) = (Vec::new(), Vec::new());
        for line in text.lines() {
            let (key, value) = line.split_once(' ')?;
            match key {
                "state" => {
                    state = Some(match value {
                        "prepared" => State::Prepared,
                        "moving-old" => State::MovingOld,
                        "placing-new" => State::PlacingNew,
                        "committed" => State::Committed,
                        _ => return None,
                    });
                }
                "old" if is_deployed_name(value) => old.push(value.to_owned()),
                "new" if is_deployed_name(value) => new.push(value.to_owned()),
                _ => return None,
            }
        }
        Some(Self {
            state: state?,
            old,
            new,
        })
    }
}

/// `pak01_dir.vpk` or `pak01_000.vpk`, lowercase, slots 01 to 99.
fn is_deployed_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    let digits = |s: &[u8]| s.iter().all(u8::is_ascii_digit);
    if !name.starts_with("pak") || !name.ends_with(".vpk") || bytes.len() < 4 + 2 + 1 {
        return false;
    }
    let slot = &bytes[3..5];
    let rest = &name[5..];
    digits(slot)
        && slot != b"00"
        && (rest == "_dir.vpk"
            || (rest.len() == 8 && rest.starts_with('_') && digits(&rest.as_bytes()[1..4])))
}

fn is_plain_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\', ':']) && name != "." && name != ".."
}

fn chunk_digits(chunk: &str) -> Option<&str> {
    let (_, digits) = chunk.strip_suffix(".vpk")?.rsplit_once('_')?;
    (digits.len() == 3 && digits.bytes().all(|b| b.is_ascii_digit())).then_some(digits)
}

fn write_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Copies a file and flushes it to disk. The flush must go through a handle opened
/// for writing, because Windows refuses to flush a read-only handle.
fn copy_synced(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut input = File::open(from)?;
    let mut output = File::create(to)?;
    std::io::copy(&mut input, &mut output)?;
    output.sync_all()
}