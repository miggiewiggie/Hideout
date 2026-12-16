//! Try the detector on your own PC:
//! `cargo run -p steam --example detect -- D:\Steam`

use std::path::PathBuf;

use hub_core::steam::SteamLocator;
use steam::FsLocator;

fn main() {
    let roots: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let locator = if roots.is_empty() {
        FsLocator::with_default_roots()
    } else {
        FsLocator::new(roots)
    };

    println!("Steam folders tried: {:?}", locator.roots());
    match locator.find_install() {
        Ok(install) => println!(
            "Install: {} (build {:?})",
            install.path.display(),
            install.build_id
        ),
        Err(e) => println!("Install: {e}"),
    }
    match locator.current_user() {
        Ok(user) => println!("User: {}", user.display_name),
        Err(e) => println!("User: {e}"),
    }
}