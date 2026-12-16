//! Reads Steam's install folder from the Windows registry. Read-only.

use std::path::PathBuf;

/// Folders Steam says it is installed in. Empty if none are found.
pub fn steam_roots() -> Vec<PathBuf> {
    clean(imp::read())
}

/// Keeps absolute paths only, without repeats.
pub(crate) fn clean(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for path in paths {
        if path.is_absolute() && !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

#[cfg(windows)]
mod imp {
    use std::path::PathBuf;

    use winreg::{HKCU, HKLM};

    // TODO(verify): check these with `reg query` on a real PC.
    pub fn read() -> Vec<PathBuf> {
        let sources = [
            (HKCU, r"Software\Valve\Steam", "SteamPath"),
            (HKLM, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"),
        ];
        sources
            .iter()
            .filter_map(|(hive, key, value)| {
                let text: String = hive.open_subkey(key).ok()?.get_value(value).ok()?;
                Some(PathBuf::from(text))
            })
            .collect()
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::PathBuf;

    pub fn read() -> Vec<PathBuf> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_absolute_paths_once() {
        let absolute = std::env::temp_dir();
        let paths = vec![
            absolute.clone(),
            PathBuf::from("relative"),
            absolute.clone(),
        ];
        assert_eq!(clean(paths), vec![absolute]);
    }
}
