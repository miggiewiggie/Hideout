use std::path::PathBuf;

use hub_core::steam::SteamId64;
use steam::{current_user, find_library, parse_manifest};

const USERS: &str = include_str!("fixtures/loginusers.vdf");
const LIBRARIES: &str = include_str!("fixtures/libraryfolders.vdf");
const MANIFEST: &str = include_str!("fixtures/appmanifest_1422450.acf");

#[test]
fn picks_the_auto_login_user() {
    let user = current_user(USERS).unwrap();
    assert_eq!(user.id, SteamId64(76561190000000001));
    assert_eq!(user.display_name, "personalname1");
}

#[test]
fn finds_the_library_with_deadlock() {
    let library = find_library(LIBRARIES, 1422450).unwrap();
    assert_eq!(library, PathBuf::from(r"D:\Steam"));
}

#[test]
fn reads_the_manifest() {
    let manifest = parse_manifest(MANIFEST).unwrap();
    assert_eq!(manifest.install_dir, "Deadlock");
    assert_eq!(manifest.build_id, Some(27334807));
}

#[test]
fn rejects_an_install_dir_that_escapes() {
    let text = r#""AppState" { "installdir" "..\\..\\Windows" }"#;
    assert!(parse_manifest(text).is_err());
}
