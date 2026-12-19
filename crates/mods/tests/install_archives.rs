use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use hub_core::cache::StorageError;
use hub_core::mods::{
    CatalogRepository, GameMode, InstalledMod, ModError, ModId, ModOrigin, ModRecord, Profile,
    ProfileId,
};
use mods::installer::{Installer, Limits};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;

// ---------------------------------------------------------------- helpers

#[derive(Default)]
struct State {
    mods: RefCell<BTreeMap<u64, ModRecord>>,
    assets: RefCell<BTreeMap<u64, Vec<String>>>,
    next: Cell<u64>,
}

#[derive(Clone, Default)]
struct FakeRepo(Rc<State>);

impl CatalogRepository for FakeRepo {
    fn list_mods(&self) -> Result<Vec<InstalledMod>, StorageError> {
        Ok(self
            .0
            .mods
            .borrow()
            .iter()
            .map(|(id, record)| InstalledMod {
                id: ModId(*id),
                record: record.clone(),
            })
            .collect())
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
    fn update_mod(&self, id: ModId, record: &ModRecord) -> Result<(), StorageError> {
        self.0.mods.borrow_mut().insert(id.0, record.clone());
        Ok(())
    }
    fn remove_mod(&self, id: ModId) -> Result<(), StorageError> {
        self.0.mods.borrow_mut().remove(&id.0);
        self.0.assets.borrow_mut().remove(&id.0);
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
        Ok(GameMode::Vanilla)
    }
    fn set_game_mode(&self, _: GameMode) -> Result<(), StorageError> {
        Ok(())
    }
}

struct Env {
    root: PathBuf,
    library: PathBuf,
    staging: PathBuf,
    repo: FakeRepo,
}

impl Env {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!("hub-inst-test-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        Env {
            library: root.join("app").join("library"),
            staging: root.join("app").join("staging"),
            root,
            repo: FakeRepo::default(),
        }
    }

    fn installer(&self) -> Installer<FakeRepo> {
        Installer::new(
            self.repo.clone(),
            self.library.clone(),
            self.staging.clone(),
        )
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.root.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    fn install(&self, archive: &Path) -> Result<Vec<InstalledMod>, ModError> {
        self.installer().install_archive(
            archive,
            ModOrigin::Local,
            "Test Mod",
            Some(1_700_000_000),
            42,
        )
    }

    fn mod_count(&self) -> usize {
        self.repo.0.mods.borrow().len()
    }

    fn library_entries(&self) -> usize {
        fs::read_dir(&self.library).map_or(0, |d| d.count())
    }

    fn staging_entries(&self) -> usize {
        fs::read_dir(&self.staging).map_or(0, |d| d.count())
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn push_str(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(text.as_bytes());
    out.push(0);
}

/// A tiny but valid VPK directory file listing the given asset paths.
fn vpk(paths: &[&str]) -> Vec<u8> {
    let mut grouped: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
    for path in paths {
        let (dir, file) = path.rsplit_once('/').unwrap_or((" ", path));
        let (name, ext) = file.rsplit_once('.').unwrap_or((file, " "));
        grouped
            .entry(ext.to_string())
            .or_default()
            .entry(dir.to_string())
            .or_default()
            .push(name.to_string());
    }
    let mut tree = Vec::new();
    for (ext, dirs) in grouped {
        push_str(&mut tree, &ext);
        for (dir, names) in dirs {
            push_str(&mut tree, &dir);
            for name in names {
                push_str(&mut tree, &name);
                tree.extend_from_slice(&[0; 4]); // CRC
                tree.extend_from_slice(&[0; 2]); // preload
                tree.extend_from_slice(&[0; 2]); // archive index
                tree.extend_from_slice(&[0; 8]); // offset and length
                tree.extend_from_slice(&0xFFFFu16.to_le_bytes());
            }
            tree.push(0);
        }
        tree.push(0);
    }
    tree.push(0);

    let mut out = Vec::new();
    out.extend_from_slice(&0x55AA_1234u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(tree.len() as u32).to_le_bytes());
    out.extend_from_slice(&tree);
    out
}

fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn sha256(parts: &[&[u8]]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

const SKIN: &[&str] = &["materials/skins/hero.vmat_c", "models/hero.vmdl_c"];

// ------------------------------------------------------------------ tests

#[test]
fn installs_a_vpk_set_from_a_zip() {
    let env = Env::new();
    let dir = vpk(SKIN);
    let archive = env.file(
        "mod.zip",
        &zip(&[
            ("pak01_dir.vpk", &dir),
            ("pak01_000.vpk", b"chunk zero"),
            ("pak01_001.vpk", b"chunk one"),
        ]),
    );

    let installed = env.install(&archive).unwrap();
    assert_eq!(installed.len(), 1);
    let record = &installed[0].record;
    assert_eq!(record.name, "Test Mod");
    assert_eq!(record.remote_stamp, Some(1_700_000_000));
    assert_eq!(record.installed_at, 42);
    assert_eq!(record.files.dir, "pak01_dir.vpk");
    assert_eq!(record.files.chunks, ["pak01_000.vpk", "pak01_001.vpk"]);
    assert_eq!(
        record.files.sha256,
        sha256(&[&dir, b"chunk zero", b"chunk one"])
    );

    let folder = env.library.join(installed[0].id.0.to_string());
    assert_eq!(fs::read(folder.join("pak01_dir.vpk")).unwrap(), dir);
    assert_eq!(
        fs::read(folder.join("pak01_001.vpk")).unwrap(),
        b"chunk one"
    );

    let mut assets = env.repo.asset_paths(installed[0].id).unwrap();
    assets.sort();
    assert_eq!(
        assets,
        ["materials/skins/hero.vmat_c", "models/hero.vmdl_c"]
    );
    assert_eq!(env.staging_entries(), 0, "scratch folder was left behind");
}

#[test]
fn ignores_everything_that_is_not_a_vpk() {
    let env = Env::new();
    let archive = env.file(
        "mod.zip",
        &zip(&[
            ("README.txt", b"hello"),
            ("preview.png", b"png"),
            ("evil.exe", b"MZ"),
            ("pak01_dir.vpk", &vpk(SKIN)),
        ]),
    );
    let installed = env.install(&archive).unwrap();
    assert_eq!(installed.len(), 1);
    let folder = env.library.join(installed[0].id.0.to_string());
    assert_eq!(fs::read_dir(folder).unwrap().count(), 1);
}

#[test]
fn ignores_stored_folder_paths() {
    let env = Env::new();
    let archive = env.file(
        "mod.zip",
        &zip(&[
            ("Some Folder\\Inner/pak01_dir.vpk", &vpk(SKIN)),
            ("Some Folder/Inner/pak01_000.vpk", b"data"),
        ]),
    );
    let installed = env.install(&archive).unwrap();
    assert_eq!(installed[0].record.files.dir, "pak01_dir.vpk");
    assert_eq!(installed[0].record.files.chunks, ["pak01_000.vpk"]);
}

#[test]
fn two_folders_with_the_same_file_name_become_two_mods() {
    let env = Env::new();
    let archive = env.file(
        "mod.zip",
        &zip(&[
            ("red/pak01_dir.vpk", &vpk(&["a/red.vmat_c"])),
            ("blue/pak01_dir.vpk", &vpk(&["a/blue.vmat_c"])),
        ]),
    );
    let installed = env.install(&archive).unwrap();
    assert_eq!(installed.len(), 2);
    assert_ne!(installed[0].id, installed[1].id);
    assert_eq!(installed[0].record.name, "Test Mod (pak01_dir)");
    assert_eq!(env.library_entries(), 2);
}

#[test]
fn keeps_each_sets_chunks_with_its_own_set() {
    let env = Env::new();
    let archive = env.file(
        "mod.zip",
        &zip(&[
            ("pak01_dir.vpk", &vpk(&["a/one.vmat_c"])),
            ("pak01_000.vpk", b"one"),
            ("pak02_dir.vpk", &vpk(&["a/two.vmat_c"])),
            ("pak02_000.vpk", b"two"),
            ("pak02_001.vpk", b"two again"),
        ]),
    );
    let installed = env.install(&archive).unwrap();
    assert_eq!(installed.len(), 2);
    let by_dir = |name: &str| {
        installed
            .iter()
            .find(|m| m.record.files.dir == name)
            .unwrap()
    };
    assert_eq!(
        by_dir("pak01_dir.vpk").record.files.chunks,
        ["pak01_000.vpk"]
    );
    assert_eq!(
        by_dir("pak02_dir.vpk").record.files.chunks,
        ["pak02_000.vpk", "pak02_001.vpk"]
    );
}

#[test]
fn installs_a_loose_vpk() {
    let env = Env::new();
    let vpk_file = env.file("skin_pack.vpk", &vpk(SKIN));
    let installed = env.install(&vpk_file).unwrap();
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].record.files.dir, "skin_pack.vpk");
    assert_eq!(env.staging_entries(), 0);
}

#[test]
fn path_tricks_cannot_write_outside_the_app_folders() {
    let env = Env::new();
    let valid = vpk(SKIN);
    let archive = env.file(
        "mod.zip",
        &zip(&[
            ("../../evil_dir.vpk", &valid),
            ("..\\..\\..\\other_dir.vpk", &valid),
            ("/etc/absolute/third_dir.vpk", &valid),
            ("C:\\Windows\\fourth_dir.vpk", &valid),
        ]),
    );
    let result = env.install(&archive);
    assert!(result.is_ok(), "{result:?}");

    // Nothing was created next to the archive or above the app folder.
    let mut stray: Vec<String> = fs::read_dir(&env.root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    stray.sort();
    assert_eq!(stray, ["app", "mod.zip"]);
    assert!(!env.root.parent().unwrap().join("evil_dir.vpk").exists());
}

#[test]
fn rejects_odd_file_names() {
    for name in [
        "a:b_dir.vpk",
        "con.vpk",
        "COM1.vpk",
        "nul.vpk",
        ".hidden.vpk",
        "bad|name.vpk",
        "..vpk",
    ] {
        let env = Env::new();
        let archive = env.file("mod.zip", &zip(&[(name, &vpk(SKIN))]));
        let result = env.install(&archive);
        assert_eq!(result, Err(ModError::UnsafeArchive), "{name}");
        assert_eq!(env.mod_count(), 0);
        assert_eq!(env.library_entries(), 0);
    }
}

#[test]
fn rejects_a_repeated_file_name_in_one_folder_ignoring_case() {
    let cases: [[&str; 2]; 2] = [
        ["pak01_dir.vpk", "PAK01_DIR.vpk"],
        ["Folder/x_dir.vpk", "folder/X_dir.vpk"],
    ];
    for names in cases {
        let env = Env::new();
        let valid = vpk(SKIN);
        let archive = env.file("mod.zip", &zip(&[(names[0], &valid), (names[1], &valid)]));
        assert_eq!(
            env.install(&archive),
            Err(ModError::UnsafeArchive),
            "{names:?}"
        );
        assert_eq!(env.mod_count(), 0);
        assert_eq!(env.library_entries(), 0);
    }
}

#[test]
fn rejects_symlinks() {
    let env = Env::new();
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .add_symlink("pak01_dir.vpk", "/etc/passwd", SimpleFileOptions::default())
        .unwrap();
    let bytes = writer.finish().unwrap().into_inner();
    let archive = env.file("mod.zip", &bytes);
    assert_eq!(env.install(&archive), Err(ModError::UnsafeArchive));
}

#[test]
fn reports_an_archive_with_no_vpk() {
    let env = Env::new();
    let archive = env.file("mod.zip", &zip(&[("readme.txt", b"hi")]));
    assert_eq!(env.install(&archive), Err(ModError::NoVpkInArchive));
    assert_eq!(env.mod_count(), 0);
}

#[test]
fn ignores_numbered_chunks_that_have_no_directory_file() {
    let env = Env::new();
    let archive = env.file(
        "mod.zip",
        &zip(&[("pak01_000.vpk", b"orphan"), ("pak02_dir.vpk", &vpk(SKIN))]),
    );
    let installed = env.install(&archive).unwrap();
    assert_eq!(installed.len(), 1);
    assert!(installed[0].record.files.chunks.is_empty());
}

#[test]
fn rejects_a_vpk_that_is_not_valid_and_leaves_nothing_behind() {
    let env = Env::new();
    let archive = env.file("mod.zip", &zip(&[("pak01_dir.vpk", b"not a vpk at all")]));
    assert_eq!(env.install(&archive), Err(ModError::InvalidVpk));
    assert_eq!(env.mod_count(), 0);
    assert_eq!(env.library_entries(), 0);
    assert_eq!(env.staging_entries(), 0);
}

#[test]
fn one_bad_set_stops_the_whole_install() {
    let env = Env::new();
    let archive = env.file(
        "mod.zip",
        &zip(&[("pak01_dir.vpk", &vpk(SKIN)), ("pak02_dir.vpk", b"garbage")]),
    );
    assert_eq!(env.install(&archive), Err(ModError::InvalidVpk));
    assert_eq!(env.mod_count(), 0);
    assert_eq!(env.library_entries(), 0);
}

#[test]
fn enforces_the_size_and_count_limits() {
    let big = vec![7u8; 10_000];
    let archive_bytes = zip(&[("pak01_dir.vpk", &vpk(SKIN)), ("pak01_000.vpk", &big)]);

    let tight = |limits: Limits| {
        let env = Env::new();
        let archive = env.file("mod.zip", &archive_bytes);
        let result = env.installer().with_limits(limits).install_archive(
            &archive,
            ModOrigin::Local,
            "m",
            None,
            0,
        );
        (result, env.mod_count(), env.library_entries())
    };

    let base = Limits::default();
    let (result, mods, library) = tight(Limits {
        max_entry_bytes: 5_000,
        ..base
    });
    assert_eq!(result, Err(ModError::UnsafeArchive));
    assert_eq!((mods, library), (0, 0));

    let (result, ..) = tight(Limits {
        max_total_bytes: 5_000,
        ..base
    });
    assert_eq!(result, Err(ModError::UnsafeArchive));

    let (result, ..) = tight(Limits {
        max_entries: 1,
        ..base
    });
    assert_eq!(result, Err(ModError::UnsafeArchive));

    let (result, ..) = tight(base);
    assert!(result.is_ok());
}

#[test]
fn rejects_unsupported_and_broken_archives() {
    let env = Env::new();
    for name in ["mod.rar", "mod.7z", "mod"] {
        let archive = env.file(name, b"whatever");
        assert_eq!(
            env.install(&archive),
            Err(ModError::UnsupportedArchive),
            "{name}"
        );
    }
    let fake_zip = env.file("fake.zip", b"this is not a zip file");
    assert_eq!(env.install(&fake_zip), Err(ModError::UnsupportedArchive));
}

#[test]
fn removes_a_mod_from_the_library_and_catalog() {
    let env = Env::new();
    let archive = env.file("mod.zip", &zip(&[("pak01_dir.vpk", &vpk(SKIN))]));
    let installer = env.installer();
    let installed = installer
        .install_archive(&archive, ModOrigin::Local, "m", None, 0)
        .unwrap();
    let id = installed[0].id;

    installer.remove(id).unwrap();
    assert_eq!(env.mod_count(), 0);
    assert_eq!(env.library_entries(), 0);
    assert_eq!(installer.remove(id), Err(ModError::NotFound));
}
