use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use hub_core::cache::StorageError;
use hub_core::lifecycle::{LifecycleError, WriteGate};
use hub_core::mods::{
    CatalogRepository, Collision, ConfigPatcher, GameMode, InstalledMod, ModDeployer, ModError,
    ModId, ModOrigin, ModRecord, Profile, ProfileEntry, ProfileId, RepairOutcome, VpkFiles,
};
use mods::config_patcher::MARKER_START;
use mods::deployer::Deployer;
use mods::gameinfo_file::GameInfoPatcher;

const VANILLA: &str = include_str!("fixtures/gameinfo_vanilla.gi");

// ---------------------------------------------------------------- fakes

#[derive(Default)]
struct State {
    mods: RefCell<BTreeMap<u64, ModRecord>>,
    assets: RefCell<BTreeMap<u64, Vec<String>>>,
    next: Cell<u64>,
    mode: Cell<Option<GameMode>>,
}

#[derive(Clone, Default)]
struct FakeRepo(Rc<State>);

impl CatalogRepository for FakeRepo {
    fn list_mods(&self) -> Result<Vec<InstalledMod>, StorageError> {
        Ok(Vec::new())
    }
    fn get_mod(&self, id: ModId) -> Result<Option<InstalledMod>, StorageError> {
        Ok(self.0.mods.borrow().get(&id.0).map(|record| InstalledMod {
            id,
            record: record.clone(),
        }))
    }
    fn insert_mod(&self, record: &ModRecord) -> Result<ModId, StorageError> {
        let id = self.0.next.get() + 1;
        self.0.next.set(id);
        self.0.mods.borrow_mut().insert(id, record.clone());
        Ok(ModId(id))
    }
    fn update_mod(&self, _: ModId, _: &ModRecord) -> Result<(), StorageError> {
        Ok(())
    }
    fn remove_mod(&self, _: ModId) -> Result<(), StorageError> {
        Ok(())
    }
    fn asset_paths(&self, id: ModId) -> Result<Vec<String>, StorageError> {
        Ok(self
            .0
            .assets
            .borrow()
            .get(&id.0)
            .cloned()
            .unwrap_or_default())
    }
    fn save_asset_paths(&self, id: ModId, paths: &[String]) -> Result<(), StorageError> {
        self.0.assets.borrow_mut().insert(id.0, paths.to_vec());
        Ok(())
    }
    fn list_profiles(&self) -> Result<Vec<Profile>, StorageError> {
        Ok(Vec::new())
    }
    fn get_profile(&self, _: ProfileId) -> Result<Option<Profile>, StorageError> {
        Ok(None)
    }
    fn create_profile(&self, _: &str) -> Result<ProfileId, StorageError> {
        Ok(ProfileId(1))
    }
    fn save_profile(&self, _: &Profile) -> Result<(), StorageError> {
        Ok(())
    }
    fn delete_profile(&self, _: ProfileId) -> Result<(), StorageError> {
        Ok(())
    }
    fn game_mode(&self) -> Result<GameMode, StorageError> {
        Ok(self.0.mode.get().unwrap_or(GameMode::Vanilla))
    }
    fn set_game_mode(&self, mode: GameMode) -> Result<(), StorageError> {
        self.0.mode.set(Some(mode));
        Ok(())
    }
}

/// Allows this many gate checks in total, then says the game is running.
#[derive(Clone)]
struct FakeGate(Rc<Cell<u32>>);

impl FakeGate {
    fn open() -> Self {
        Self(Rc::new(Cell::new(u32::MAX)))
    }
}

impl WriteGate for FakeGate {
    fn ensure_writable(&self) -> Result<(), LifecycleError> {
        match self.0.get() {
            0 => Err(LifecycleError::GameRunning),
            left => {
                self.0.set(left - 1);
                Ok(())
            }
        }
    }
}

// ------------------------------------------------------------ environment

type TestDeployer = Deployer<FakeRepo, GameInfoPatcher<FakeGate>, FakeGate>;

struct Env {
    root: PathBuf,
    library: PathBuf,
    addons: PathBuf,
    gameinfo: PathBuf,
    repo: FakeRepo,
    gate: FakeGate,
}

impl Env {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!("hub-deploy-test-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let citadel = root.join("game").join("citadel");
        fs::create_dir_all(&citadel).unwrap();
        let gameinfo = citadel.join("gameinfo.gi");
        fs::write(&gameinfo, VANILLA).unwrap();
        Env {
            library: root.join("app").join("library"),
            addons: citadel.join("addons_hideout"),
            gameinfo,
            root,
            repo: FakeRepo::default(),
            gate: FakeGate::open(),
        }
    }

    fn deployer(&self) -> TestDeployer {
        self.deployer_with(self.gate.clone())
    }

    fn deployer_with(&self, gate: FakeGate) -> TestDeployer {
        let patcher = GameInfoPatcher::new(
            self.gameinfo.clone(),
            self.root.join("app").join("backups"),
            gate.clone(),
        );
        Deployer::new(
            self.repo.clone(),
            patcher,
            gate,
            self.library.clone(),
            self.addons.clone(),
        )
    }

    /// Adds a mod to the catalog and writes its files to the library.
    fn add_mod(&self, name: &str, dir: &[u8], chunks: &[(&str, &[u8])], assets: &[&str]) -> ModId {
        let record = ModRecord {
            name: name.to_string(),
            origin: ModOrigin::Local,
            remote_stamp: None,
            files: VpkFiles {
                dir: "mod_dir.vpk".to_string(),
                chunks: chunks.iter().map(|(n, _)| n.to_string()).collect(),
                sha256: String::new(),
            },
            installed_at: 0,
        };
        let id = self.repo.insert_mod(&record).unwrap();
        let folder = self.library.join(id.0.to_string());
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("mod_dir.vpk"), dir).unwrap();
        for (chunk, bytes) in chunks {
            fs::write(folder.join(chunk), bytes).unwrap();
        }
        let paths: Vec<String> = assets.iter().map(|a| a.to_string()).collect();
        self.repo.save_asset_paths(id, &paths).unwrap();
        id
    }

    fn mode(&self) -> GameMode {
        self.repo.game_mode().unwrap()
    }

    fn gameinfo_text(&self) -> String {
        fs::read_to_string(&self.gameinfo).unwrap()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn profile(id: u64, entries: &[(ModId, bool)]) -> Profile {
    Profile {
        id: ProfileId(id),
        name: format!("profile {id}"),
        entries: entries
            .iter()
            .map(|(mod_id, enabled)| ProfileEntry {
                mod_id: *mod_id,
                enabled: *enabled,
            })
            .collect(),
    }
}

/// Every file under `dir`, with its content. Empty if the folder doesn't exist.
fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(base, &path, out);
            } else {
                let name = path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(name, fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

fn visible(files: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Vec<u8>> {
    files
        .iter()
        .filter(|(name, _)| !name.starts_with('.'))
        .map(|(n, b)| (n.clone(), b.clone()))
        .collect()
}

/// Three mods. `x` has two chunks, `y` has one, `z` has none.
fn three_mods(env: &Env) -> (ModId, ModId, ModId) {
    let x = env.add_mod(
        "X",
        b"x dir",
        &[
            ("pak07_000.vpk", b"x chunk 0"),
            ("pak07_001.vpk", b"x chunk 1"),
        ],
        &["a/shared.vmat_c", "a/only_x.vmat_c"],
    );
    let y = env.add_mod(
        "Y",
        b"y dir",
        &[("pak03_000.vpk", b"y chunk 0")],
        &["a/shared.vmat_c", "a/only_y.vmat_c"],
    );
    let z = env.add_mod("Z", b"z dir", &[], &["a/only_z.vmat_c"]);
    (x, y, z)
}

// ------------------------------------------------------------------ tests

#[test]
fn deploys_enabled_mods_in_profile_order_with_renamed_files() {
    let env = Env::new();
    let (x, y, z) = three_mods(&env);
    // Y first, X disabled, Z last.
    env.deployer()
        .apply(&profile(1, &[(y, true), (x, false), (z, true)]))
        .unwrap();

    let files = visible(&snapshot(&env.addons));
    let names: Vec<&str> = files.keys().map(String::as_str).collect();
    assert_eq!(names, ["pak01_000.vpk", "pak01_dir.vpk", "pak02_dir.vpk"]);
    assert_eq!(files["pak01_dir.vpk"], b"y dir");
    assert_eq!(files["pak01_000.vpk"], b"y chunk 0");
    assert_eq!(files["pak02_dir.vpk"], b"z dir");

    assert_eq!(env.mode(), GameMode::Modded(ProfileId(1)));
    assert!(env.gameinfo_text().contains(MARKER_START));
    // No scratch files are left in the folder.
    let all = snapshot(&env.addons);
    assert!(
        all.keys()
            .all(|n| n == ".hideout-manifest" || n.starts_with("pak")),
        "{:?}",
        all.keys()
    );
}

#[test]
fn a_new_profile_replaces_our_old_files_and_nothing_else() {
    let env = Env::new();
    let (x, y, z) = three_mods(&env);
    let deployer = env.deployer();
    deployer
        .apply(&profile(1, &[(x, true), (y, true), (z, true)]))
        .unwrap();

    // A file that is not ours, with a name we will never use.
    fs::write(env.addons.join("readme.txt"), "mine").unwrap();
    fs::write(env.addons.join("pak50_dir.vpk"), "someone else").unwrap();

    deployer.apply(&profile(2, &[(z, true)])).unwrap();
    let files = visible(&snapshot(&env.addons));
    let names: Vec<&str> = files.keys().map(String::as_str).collect();
    assert_eq!(names, ["pak01_dir.vpk", "pak50_dir.vpk", "readme.txt"]);
    assert_eq!(files["pak01_dir.vpk"], b"z dir");
    assert_eq!(files["readme.txt"], b"mine");
    assert_eq!(env.mode(), GameMode::Modded(ProfileId(2)));
}

#[test]
fn an_empty_profile_clears_our_files() {
    let env = Env::new();
    let (x, ..) = three_mods(&env);
    let deployer = env.deployer();
    deployer.apply(&profile(1, &[(x, true)])).unwrap();
    deployer.apply(&profile(2, &[(x, false)])).unwrap();
    assert!(visible(&snapshot(&env.addons)).is_empty());
}

#[test]
fn refuses_to_overwrite_a_file_it_did_not_create() {
    let env = Env::new();
    let (x, ..) = three_mods(&env);
    fs::create_dir_all(&env.addons).unwrap();
    fs::write(env.addons.join("pak01_dir.vpk"), "not ours").unwrap();
    let before = snapshot(&env.addons);

    let err = env.deployer().apply(&profile(1, &[(x, true)])).unwrap_err();
    assert!(matches!(err, ModError::ForeignFile(_)), "{err:?}");
    assert_eq!(snapshot(&env.addons), before);
    assert_eq!(env.mode(), GameMode::Vanilla);
    assert!(!env.gameinfo_text().contains(MARKER_START));
}

#[test]
fn allows_exactly_99_mods_and_refuses_100() {
    let env = Env::new();
    let mut entries = Vec::new();
    for i in 0..100 {
        let id = env.add_mod(&format!("m{i}"), b"d", &[], &[]);
        entries.push((id, true));
    }
    let deployer = env.deployer();

    let err = deployer.apply(&profile(1, &entries)).unwrap_err();
    assert_eq!(err, ModError::TooManyMods);
    assert!(snapshot(&env.addons).is_empty());

    deployer.apply(&profile(1, &entries[..99])).unwrap();
    let names: Vec<String> = visible(&snapshot(&env.addons)).into_keys().collect();
    assert_eq!(names.len(), 99);
    assert!(names.contains(&"pak99_dir.vpk".to_string()));
}

#[test]
fn a_missing_library_file_changes_nothing() {
    let env = Env::new();
    let (x, y, _) = three_mods(&env);
    let deployer = env.deployer();
    deployer.apply(&profile(1, &[(x, true)])).unwrap();
    let before = snapshot(&env.addons);

    fs::remove_file(env.library.join(y.0.to_string()).join("mod_dir.vpk")).unwrap();
    let err = deployer.apply(&profile(2, &[(y, true)])).unwrap_err();
    assert!(matches!(err, ModError::Io(_)), "{err:?}");
    assert_eq!(snapshot(&env.addons), before);
    assert_eq!(env.mode(), GameMode::Modded(ProfileId(1)));
}

#[test]
fn an_unknown_mod_is_an_error() {
    let env = Env::new();
    let err = env
        .deployer()
        .apply(&profile(1, &[(ModId(999), true)]))
        .unwrap_err();
    assert_eq!(err, ModError::NotFound);
}

#[test]
fn does_nothing_while_the_game_is_running() {
    let env = Env::new();
    let (x, ..) = three_mods(&env);
    let closed = FakeGate(Rc::new(Cell::new(0)));
    let err = env
        .deployer_with(closed)
        .apply(&profile(1, &[(x, true)]))
        .unwrap_err();
    assert_eq!(err, ModError::Lifecycle(LifecycleError::GameRunning));
    assert!(!env.addons.exists());
    assert_eq!(env.gameinfo_text(), VANILLA);
}

#[test]
fn leaves_old_files_alone_if_the_game_starts_during_the_copy() {
    let env = Env::new();
    let (x, y, _) = three_mods(&env);
    env.deployer().apply(&profile(1, &[(x, true)])).unwrap();
    let before = visible(&snapshot(&env.addons));

    // The first check passes. The one after copying fails.
    let flaky = FakeGate(Rc::new(Cell::new(1)));
    let err = env
        .deployer_with(flaky)
        .apply(&profile(2, &[(y, true)]))
        .unwrap_err();
    assert_eq!(err, ModError::Lifecycle(LifecycleError::GameRunning));
    assert_eq!(visible(&snapshot(&env.addons)), before);

    // Once the game is closed, the leftover scratch files are cleaned up.
    env.deployer().recover().unwrap();
    assert_eq!(
        snapshot(&env.addons)
            .keys()
            .filter(|n| n.starts_with(".hideout-staging"))
            .count(),
        0
    );
}

#[test]
fn survives_a_crash_at_every_single_step() {
    let setup = || {
        let env = Env::new();
        let ids = three_mods(&env);
        env.deployer()
            .apply(&profile(1, &[(ids.0, true), (ids.1, true)]))
            .unwrap();
        (env, ids)
    };
    let next_profile =
        |ids: (ModId, ModId, ModId)| profile(2, &[(ids.1, true), (ids.2, true), (ids.0, true)]);

    let (env, _) = setup();
    let old = snapshot(&env.addons);
    let (reference, ref_ids) = setup();
    reference.deployer().apply(&next_profile(ref_ids)).unwrap();
    let new = snapshot(&reference.addons);
    assert_ne!(old, new);

    let (mut rolled_back, mut rolled_forward) = (0, 0);
    for step in 0..500 {
        let (env, ids) = setup();
        let crashed = env
            .deployer()
            .fail_after_operations(step)
            .apply(&next_profile(ids));
        if crashed.is_ok() {
            assert_eq!(snapshot(&env.addons), new);
            assert!(step > 10, "the crash hook never fired");
            break;
        }
        assert!(env.deployer().recover().is_ok());
        let after = snapshot(&env.addons);
        if after == old {
            rolled_back += 1;
        } else if after == new {
            rolled_forward += 1;
        } else {
            panic!(
                "crash at step {step} left a mixed folder: {:?}",
                after.keys().collect::<Vec<_>>()
            );
        }
        // Recovering again changes nothing.
        assert!(!env.deployer().recover().unwrap());
        assert_eq!(snapshot(&env.addons), after);
    }
    assert!(
        rolled_back > 5 && rolled_forward >= 1,
        "{rolled_back} back, {rolled_forward} forward"
    );
}

#[test]
fn a_crashed_deployment_is_cleaned_up_by_the_next_apply() {
    let env = Env::new();
    let (x, y, _) = three_mods(&env);
    env.deployer().apply(&profile(1, &[(x, true)])).unwrap();
    let _ = env
        .deployer()
        .fail_after_operations(6)
        .apply(&profile(2, &[(y, true)]));
    assert!(snapshot(&env.addons)
        .keys()
        .any(|n| n.starts_with(".hideout-")));

    env.deployer().apply(&profile(2, &[(y, true)])).unwrap();
    let all = snapshot(&env.addons);
    assert!(
        all.keys()
            .all(|n| n == ".hideout-manifest" || n.starts_with("pak")),
        "{:?}",
        all.keys()
    );
    assert_eq!(all["pak01_dir.vpk"], b"y dir");
}

#[test]
fn recovering_with_nothing_to_recover_is_fine() {
    let env = Env::new();
    assert!(!env.deployer().recover().unwrap());
    fs::create_dir_all(&env.addons).unwrap();
    assert!(!env.deployer().recover().unwrap());
}

#[test]
fn ignores_a_damaged_journal_entry_that_names_another_file() {
    let env = Env::new();
    fs::create_dir_all(&env.addons).unwrap();
    fs::write(env.addons.join("precious.txt"), "keep").unwrap();
    fs::write(
        env.addons.join(".hideout-journal"),
        "state placing-new\nnew ../../precious.txt\n",
    )
    .unwrap();
    assert!(matches!(env.deployer().recover(), Err(ModError::Io(_))));
    assert_eq!(
        fs::read_to_string(env.addons.join("precious.txt")).unwrap(),
        "keep"
    );
}

#[test]
fn a_damaged_manifest_cannot_make_us_delete_other_files() {
    let env = Env::new();
    let (x, ..) = three_mods(&env);
    fs::create_dir_all(&env.addons).unwrap();
    fs::write(env.addons.join("precious.txt"), "keep").unwrap();
    fs::write(
        env.addons.join(".hideout-manifest"),
        "precious.txt\n../x.vpk\npak05_dir.vpk\n",
    )
    .unwrap();
    env.deployer().apply(&profile(1, &[(x, true)])).unwrap();
    assert_eq!(
        fs::read_to_string(env.addons.join("precious.txt")).unwrap(),
        "keep"
    );
}

#[test]
fn vanilla_mode_removes_our_line_and_keeps_the_files() {
    let env = Env::new();
    let (x, ..) = three_mods(&env);
    let deployer = env.deployer();
    deployer.apply(&profile(1, &[(x, true)])).unwrap();
    let files = visible(&snapshot(&env.addons));

    deployer.go_vanilla().unwrap();
    assert_eq!(env.gameinfo_text(), VANILLA);
    assert_eq!(env.mode(), GameMode::Vanilla);
    assert_eq!(visible(&snapshot(&env.addons)), files);
}

#[test]
fn vanilla_mode_is_refused_while_the_game_runs() {
    let env = Env::new();
    let (x, ..) = three_mods(&env);
    env.deployer().apply(&profile(1, &[(x, true)])).unwrap();
    let patched = env.gameinfo_text();

    let closed = FakeGate(Rc::new(Cell::new(0)));
    assert!(env.deployer_with(closed).go_vanilla().is_err());
    assert_eq!(env.gameinfo_text(), patched);
    assert_eq!(env.mode(), GameMode::Modded(ProfileId(1)));
}

#[test]
fn repair_patches_the_new_file_after_a_game_update() {
    let env = Env::new();
    let (x, ..) = three_mods(&env);
    let deployer = env.deployer();
    deployer.apply(&profile(1, &[(x, true)])).unwrap();
    assert_eq!(deployer.repair().unwrap(), RepairOutcome::NothingToDo);

    // The update replaces the file with a fresh one that has a new setting.
    let updated = VANILLA.replace("game\t\"test\"", "game\t\"test\"\n\tnewsetting\t1");
    fs::write(&env.gameinfo, &updated).unwrap();

    assert_eq!(deployer.repair().unwrap(), RepairOutcome::Repatched);
    let text = env.gameinfo_text();
    assert!(text.contains("newsetting\t1"));
    assert!(text.contains(MARKER_START));
    assert_eq!(deployer.repair().unwrap(), RepairOutcome::NothingToDo);
}

#[test]
fn repair_does_nothing_in_vanilla_mode() {
    let env = Env::new();
    assert_eq!(env.deployer().repair().unwrap(), RepairOutcome::NothingToDo);
    assert_eq!(env.gameinfo_text(), VANILLA);
}

#[test]
fn repair_finishes_an_interrupted_deployment() {
    let env = Env::new();
    let (x, y, _) = three_mods(&env);
    env.deployer().apply(&profile(1, &[(x, true)])).unwrap();
    let _ = env
        .deployer()
        .fail_after_operations(8)
        .apply(&profile(2, &[(y, true)]));

    env.deployer().repair().unwrap();
    assert!(snapshot(&env.addons)
        .keys()
        .all(|n| n == ".hideout-manifest" || n.starts_with("pak")));
}

#[test]
fn reports_collisions_in_load_order_for_enabled_mods_only() {
    let env = Env::new();
    let (x, y, z) = three_mods(&env);
    let deployer = env.deployer();

    let found = deployer
        .collisions(&profile(1, &[(y, true), (x, true), (z, true)]))
        .unwrap();
    assert_eq!(
        found,
        [Collision {
            path: "a/shared.vmat_c".to_string(),
            mods: vec![y, x],
        }]
    );

    assert!(deployer
        .collisions(&profile(1, &[(y, true), (x, false)]))
        .unwrap()
        .is_empty());
    assert_eq!(
        deployer.collisions(&profile(1, &[(ModId(77), true)])),
        Err(ModError::NotFound)
    );
}

#[test]
fn collisions_write_nothing() {
    let env = Env::new();
    let (x, y, _) = three_mods(&env);
    env.deployer()
        .collisions(&profile(1, &[(x, true), (y, true)]))
        .unwrap();
    assert!(!env.addons.exists());
    assert_eq!(env.gameinfo_text(), VANILLA);
}

#[test]
fn the_patcher_is_only_used_after_files_are_in_place() {
    // If the files can't be deployed, gameinfo.gi must not point at our folder.
    let env = Env::new();
    let (x, ..) = three_mods(&env);
    fs::remove_file(env.library.join(x.0.to_string()).join("mod_dir.vpk")).unwrap();
    assert!(env.deployer().apply(&profile(1, &[(x, true)])).is_err());
    let status = GameInfoPatcher::new(env.gameinfo.clone(), env.root.join("b"), FakeGate::open())
        .status()
        .unwrap();
    assert!(!status.ours);
}
