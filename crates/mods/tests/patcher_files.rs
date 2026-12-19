use std::cell::Cell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use hub_core::lifecycle::{LifecycleError, WriteGate};
use hub_core::mods::{ConfigPatcher, ModError};
use mods::config_patcher::{apply as apply_text, MARKER_START};
use mods::gameinfo_file::GameInfoPatcher;
use sha2::{Digest, Sha256};

const VANILLA: &str = include_str!("fixtures/gameinfo_vanilla.gi");

/// Allows this many gate checks, then reports the game as running.
#[derive(Clone)]
struct FakeGate(Rc<Cell<u32>>);

impl FakeGate {
    fn open() -> Self {
        Self(Rc::new(Cell::new(u32::MAX)))
    }
    fn allowing(checks: u32) -> Self {
        Self(Rc::new(Cell::new(checks)))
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

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!("hub-gi-test-{}-{n}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Setup {
    _dir: TempDir,
    game_dir: PathBuf,
    file: PathBuf,
    backups: PathBuf,
}

impl Setup {
    fn new(content: &[u8]) -> Self {
        let dir = TempDir::new();
        let game_dir = dir.0.join("game").join("citadel");
        fs::create_dir_all(&game_dir).unwrap();
        let file = game_dir.join("gameinfo.gi");
        fs::write(&file, content).unwrap();
        let backups = dir.0.join("backups");
        Setup {
            _dir: dir,
            game_dir,
            file,
            backups,
        }
    }

    fn patcher(&self, gate: FakeGate) -> GameInfoPatcher<FakeGate> {
        GameInfoPatcher::new(self.file.clone(), self.backups.clone(), gate)
    }

    fn text(&self) -> String {
        fs::read_to_string(&self.file).unwrap()
    }

    fn backup_names(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.backups) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn leftovers(&self) -> Vec<String> {
        fs::read_dir(&self.game_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name != "gameinfo.gi")
            .collect()
    }
}

fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn read_backup(setup: &Setup, name: &str) -> String {
    fs::read_to_string(setup.backups.join(name)).unwrap()
}

#[test]
fn patches_the_file_and_backs_up_the_original() {
    let s = Setup::new(VANILLA.as_bytes());
    s.patcher(FakeGate::open()).apply().unwrap();

    assert_eq!(s.text(), apply_text(VANILLA).unwrap());
    let names = s.backup_names();
    assert_eq!(names.len(), 1);
    let name = &names[0];
    assert!(name.starts_with("gameinfo.gi."));
    assert!(name.ends_with(&format!(".{}.bak", sha256_hex(VANILLA))));
    assert_eq!(read_backup(&s, name), VANILLA);
    assert!(s.patcher(FakeGate::open()).status().unwrap().ours);
}

#[test]
fn leaves_no_temp_file_behind() {
    let s = Setup::new(VANILLA.as_bytes());
    s.patcher(FakeGate::open()).apply().unwrap();
    assert!(s.leftovers().is_empty(), "{:?}", s.leftovers());
}

#[test]
fn applying_again_writes_and_backs_up_nothing_new() {
    let s = Setup::new(VANILLA.as_bytes());
    let patcher = s.patcher(FakeGate::open());
    patcher.apply().unwrap();
    let after_first = s.text();
    let backups = s.backup_names();

    patcher.apply().unwrap();
    assert_eq!(s.text(), after_first);
    assert_eq!(s.backup_names(), backups);
}

#[test]
fn removing_gives_back_the_exact_original() {
    let s = Setup::new(VANILLA.as_bytes());
    let patcher = s.patcher(FakeGate::open());
    patcher.apply().unwrap();
    patcher.remove().unwrap();
    assert_eq!(s.text(), VANILLA);
    assert!(!patcher.status().unwrap().ours);
}

#[test]
fn keeps_windows_line_endings_byte_for_byte() {
    let crlf = VANILLA.replace('\n', "\r\n");
    let s = Setup::new(crlf.as_bytes());
    let patcher = s.patcher(FakeGate::open());
    patcher.apply().unwrap();
    patcher.remove().unwrap();
    assert_eq!(fs::read(&s.file).unwrap(), crlf.as_bytes());
}

#[test]
fn does_not_pile_up_identical_backups() {
    let s = Setup::new(VANILLA.as_bytes());
    let patcher = s.patcher(FakeGate::open());
    for _ in 0..3 {
        patcher.apply().unwrap();
        patcher.remove().unwrap();
    }
    // One for the vanilla file, one for the patched file. No more.
    assert_eq!(s.backup_names().len(), 2);
}

#[test]
fn refuses_while_the_game_is_running() {
    let s = Setup::new(VANILLA.as_bytes());
    let err = s.patcher(FakeGate::allowing(0)).apply().unwrap_err();
    assert_eq!(err, ModError::Lifecycle(LifecycleError::GameRunning));
    assert_eq!(s.text(), VANILLA);
    assert!(s.backup_names().is_empty());
    assert!(s.leftovers().is_empty());
}

#[test]
fn refuses_if_the_game_starts_just_before_the_swap() {
    let s = Setup::new(VANILLA.as_bytes());
    // The first check passes. The second one, right before the rename, fails.
    let err = s.patcher(FakeGate::allowing(1)).apply().unwrap_err();
    assert_eq!(err, ModError::Lifecycle(LifecycleError::GameRunning));
    assert_eq!(s.text(), VANILLA);
    assert!(s.leftovers().is_empty(), "{:?}", s.leftovers());
}

#[test]
fn reading_the_status_does_not_need_the_game_closed() {
    let s = Setup::new(VANILLA.as_bytes());
    assert!(s.patcher(FakeGate::allowing(0)).status().is_ok());
}

#[test]
fn reports_a_missing_file() {
    let s = Setup::new(VANILLA.as_bytes());
    fs::remove_file(&s.file).unwrap();
    let patcher = s.patcher(FakeGate::open());
    assert_eq!(patcher.status(), Err(ModError::GameInfoMissing));
    assert_eq!(patcher.apply(), Err(ModError::GameInfoMissing));
}

#[test]
fn changes_nothing_for_a_file_it_cannot_understand() {
    let cases: [Vec<u8>; 3] = [
        b"\"GameInfo\"\n{\n}\n".to_vec(),
        vec![0xFF, 0xFE, 0x00, 0x41],
        vec![b' '; 5 * 1024 * 1024],
    ];
    for content in cases {
        let s = Setup::new(&content);
        let err = s.patcher(FakeGate::open()).apply().unwrap_err();
        assert_eq!(err, ModError::GameInfoMalformed);
        assert_eq!(fs::read(&s.file).unwrap(), content);
        assert!(s.backup_names().is_empty());
        assert!(s.leftovers().is_empty());
    }
}

#[test]
fn patches_the_new_file_after_a_game_update_replaced_it() {
    let s = Setup::new(VANILLA.as_bytes());
    let patcher = s.patcher(FakeGate::open());
    patcher.apply().unwrap();

    // A game update writes a fresh file with a new setting in it.
    let updated = VANILLA.replace("game\t\"test\"", "game\t\"test\"\n\tnewsetting\t1");
    fs::write(&s.file, &updated).unwrap();
    assert!(!patcher.status().unwrap().ours);

    patcher.apply().unwrap();
    let text = s.text();
    assert!(
        text.contains("newsetting\t1"),
        "the new file was overwritten"
    );
    assert!(text.contains(MARKER_START));
}

#[test]
fn leaves_the_game_folder_otherwise_untouched() {
    let s = Setup::new(VANILLA.as_bytes());
    let sibling = s.game_dir.join("other_file.txt");
    fs::write(&sibling, "keep me").unwrap();
    s.patcher(FakeGate::open()).apply().unwrap();
    assert_eq!(fs::read_to_string(&sibling).unwrap(), "keep me");
    assert!(!s.backups.starts_with(&s.game_dir));
}
