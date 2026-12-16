use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use hub_core::steam::{SteamError, SteamId64, SteamLocator};
use steam::FsLocator;

const USERS: &str = include_str!("fixtures/loginusers.vdf");
const LIBRARIES: &str = include_str!("fixtures/libraryfolders.vdf");
const MANIFEST: &str = include_str!("fixtures/appmanifest_1422450.acf");

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::SeqCst);
        let name = format!("hub-steam-test-{}-{n}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

struct Setup {
    _dir: TempDir,
    root: PathBuf,
    game: PathBuf,
}

impl Setup {
    fn list(&self) -> PathBuf {
        self.root.join("steamapps").join("libraryfolders.vdf")
    }

    fn locator(&self) -> FsLocator {
        FsLocator::new(vec![self.root.clone()])
    }
}

/// A fake Steam folder and a fake library, laid out like the real ones.
fn setup() -> Setup {
    let dir = TempDir::new();
    let root = dir.0.join("steam");
    let library = dir.0.join("library");
    let escaped = library.to_string_lossy().replace('\\', r"\\");

    write(
        &root.join("steamapps/libraryfolders.vdf"),
        &LIBRARIES.replace(r"D:\\Steam", &escaped),
    );
    write(&root.join("config/loginusers.vdf"), USERS);
    write(&library.join("steamapps/appmanifest_1422450.acf"), MANIFEST);
    let game = library.join("steamapps/common/Deadlock");
    write(&game.join("game/citadel/gameinfo.gi"), "");

    Setup {
        _dir: dir,
        root,
        game,
    }
}

#[test]
fn finds_the_install() {
    let s = setup();
    let found = s.locator().find_install().unwrap();
    assert_eq!(found.path, s.game);
    assert_eq!(found.build_id, Some(27334807));
}

#[test]
fn finds_the_user() {
    let user = setup().locator().current_user().unwrap();
    assert_eq!(user.id, SteamId64(76561190000000001));
    assert_eq!(user.display_name, "personalname1");
}

#[test]
fn reports_missing_steam() {
    let locator = FsLocator::new(vec![PathBuf::from("no-such-folder")]);
    assert_eq!(
        locator.find_install().unwrap_err(),
        SteamError::SteamNotFound
    );
    assert_eq!(
        locator.current_user().unwrap_err(),
        SteamError::SteamNotFound
    );
}

#[test]
fn reports_game_not_installed() {
    let s = setup();
    write(&s.list(), &LIBRARIES.replace("1422450", "1"));
    assert_eq!(
        s.locator().find_install().unwrap_err(),
        SteamError::GameNotInstalled
    );
}

#[test]
fn rejects_a_relative_library_path() {
    let s = setup();
    write(&s.list(), &LIBRARIES.replace(r"D:\\Steam", "relative"));
    let err = s.locator().find_install().unwrap_err();
    assert!(matches!(err, SteamError::Malformed(_)));
}

#[test]
fn rejects_an_oversized_file() {
    let s = setup();
    write(&s.list(), &" ".repeat(2_000_000));
    let err = s.locator().find_install().unwrap_err();
    assert!(matches!(err, SteamError::Malformed(_)));
}

#[test]
fn validates_a_manual_folder() {
    let s = setup();
    let locator = s.locator();
    assert_eq!(locator.validate_install(&s.game).unwrap().path, s.game);
    let err = locator.validate_install(&s.root).unwrap_err();
    assert_eq!(err, SteamError::InvalidInstall(s.root.clone()));
}
