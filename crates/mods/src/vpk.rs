//! Reads the file list from a VPK directory file. The input is untrusted.
//! Supports VPK versions 1 and 2. File contents are never read.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use hub_core::mods::ModError;

const SIGNATURE: u32 = 0x55AA_1234;
const ENTRY_END: u16 = 0xFFFF;
const MAX_TREE_BYTES: u32 = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 1_000_000;

pub fn read_asset_paths_from_file(path: &Path) -> Result<Vec<String>, ModError> {
    let file = File::open(path).map_err(|_| ModError::Io(path.to_path_buf()))?;
    read_asset_paths(BufReader::new(file))
}

/// Returns every asset path, lowercase with forward slashes.
pub fn read_asset_paths<R: Read>(mut reader: R) -> Result<Vec<String>, ModError> {
    let signature = read_u32(&mut reader)?;
    let version = read_u32(&mut reader)?;
    let tree_size = read_u32(&mut reader)?;

    if signature != SIGNATURE || tree_size > MAX_TREE_BYTES {
        return Err(ModError::InvalidVpk);
    }
    match version {
        1 => {}
        2 => {
            // Four more sizes follow in version 2. We don't need them.
            let mut skipped = [0u8; 16];
            reader
                .read_exact(&mut skipped)
                .map_err(|_| ModError::InvalidVpk)?;
        }
        _ => return Err(ModError::InvalidVpk),
    }

    // Read at most what the header claims, and never allocate the claim up front.
    let mut tree = Vec::new();
    reader
        .take(u64::from(tree_size))
        .read_to_end(&mut tree)
        .map_err(|_| ModError::InvalidVpk)?;
    if tree.len() != tree_size as usize {
        return Err(ModError::InvalidVpk);
    }
    parse_tree(&tree, MAX_ENTRIES)
}

fn read_u32<R: Read>(reader: &mut R) -> Result<u32, ModError> {
    let mut bytes = [0u8; 4];
    reader
        .read_exact(&mut bytes)
        .map_err(|_| ModError::InvalidVpk)?;
    Ok(u32::from_le_bytes(bytes))
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], ModError> {
        let end = self
            .pos
            .checked_add(count)
            .filter(|&end| end <= self.data.len())
            .ok_or(ModError::InvalidVpk)?;
        let bytes = &self.data[self.pos..end];
        self.pos = end;
        Ok(bytes)
    }

    fn u16(&mut self) -> Result<u16, ModError> {
        let bytes = self.take(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    /// A zero-terminated string.
    fn string(&mut self) -> Result<&'a str, ModError> {
        let rest = &self.data[self.pos..];
        let len = rest
            .iter()
            .position(|&b| b == 0)
            .ok_or(ModError::InvalidVpk)?;
        let text = std::str::from_utf8(&rest[..len]).map_err(|_| ModError::InvalidVpk)?;
        self.pos += len + 1;
        Ok(text)
    }
}

/// The tree is three levels: extension, then folder, then file name.
/// An empty string ends a level.
fn parse_tree(tree: &[u8], max_entries: usize) -> Result<Vec<String>, ModError> {
    let mut cursor = Cursor { data: tree, pos: 0 };
    let mut paths = Vec::new();

    loop {
        let ext = cursor.string()?;
        if ext.is_empty() {
            break;
        }
        loop {
            let dir = cursor.string()?;
            if dir.is_empty() {
                break;
            }
            loop {
                let name = cursor.string()?;
                if name.is_empty() {
                    break;
                }
                if paths.len() >= max_entries {
                    return Err(ModError::InvalidVpk);
                }
                cursor.take(4)?; // CRC
                let preload = cursor.u16()?;
                cursor.take(2)?; // archive index
                cursor.take(8)?; // offset and length
                if cursor.u16()? != ENTRY_END {
                    return Err(ModError::InvalidVpk);
                }
                cursor.take(usize::from(preload))?;
                paths.push(full_path(dir, name, ext));
            }
        }
    }
    Ok(paths)
}

/// A single space means "none" for both the folder and the extension.
fn full_path(dir: &str, name: &str, ext: &str) -> String {
    let mut path = String::new();
    if dir != " " {
        path.push_str(dir);
        path.push('/');
    }
    path.push_str(name);
    if ext != " " {
        path.push('.');
        path.push_str(ext);
    }
    path.to_ascii_lowercase().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    const INVALID: ModError = ModError::InvalidVpk;

    fn push_str(out: &mut Vec<u8>, text: &str) {
        out.extend_from_slice(text.as_bytes());
        out.push(0);
    }

    fn push_entry(out: &mut Vec<u8>, preload: &[u8]) {
        out.extend_from_slice(&0u32.to_le_bytes()); // CRC
        out.extend_from_slice(&(preload.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // archive index
        out.extend_from_slice(&0u32.to_le_bytes()); // offset
        out.extend_from_slice(&0u32.to_le_bytes()); // length
        out.extend_from_slice(&ENTRY_END.to_le_bytes());
        out.extend_from_slice(preload);
    }

    /// Files are (folder, name, extension).
    fn tree(files: &[(&str, &str, &str)]) -> Vec<u8> {
        let mut grouped: BTreeMap<&str, BTreeMap<&str, Vec<&str>>> = BTreeMap::new();
        for (dir, name, ext) in files {
            grouped
                .entry(ext)
                .or_default()
                .entry(dir)
                .or_default()
                .push(name);
        }
        let mut out = Vec::new();
        for (ext, dirs) in grouped {
            push_str(&mut out, ext);
            for (dir, names) in dirs {
                push_str(&mut out, dir);
                for name in names {
                    push_str(&mut out, name);
                    push_entry(&mut out, &[]);
                }
                out.push(0);
            }
            out.push(0);
        }
        out.push(0);
        out
    }

    fn wrap(version: u32, tree: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&SIGNATURE.to_le_bytes());
        out.extend_from_slice(&version.to_le_bytes());
        out.extend_from_slice(&(tree.len() as u32).to_le_bytes());
        if version == 2 {
            for size in [0u32, 0, 48, 0] {
                out.extend_from_slice(&size.to_le_bytes());
            }
        }
        out.extend_from_slice(tree);
        out
    }

    fn sample() -> Vec<u8> {
        tree(&[
            ("materials/skins", "hero_body", "vmat_c"),
            ("materials/skins", "hero_face", "vmat_c"),
            ("models/heroes", "hero", "vmdl_c"),
        ])
    }

    #[test]
    fn reads_version_1_and_2() {
        for version in [1, 2] {
            let bytes = wrap(version, &sample());
            let mut paths = read_asset_paths(&bytes[..]).unwrap();
            paths.sort();
            assert_eq!(
                paths,
                [
                    "materials/skins/hero_body.vmat_c",
                    "materials/skins/hero_face.vmat_c",
                    "models/heroes/hero.vmdl_c",
                ]
            );
        }
    }

    #[test]
    fn lowercases_and_handles_blank_placeholders() {
        let bytes = wrap(1, &tree(&[(" ", "Readme", "TXT"), ("A\\B", "x", " ")]));
        let mut paths = read_asset_paths(&bytes[..]).unwrap();
        paths.sort();
        assert_eq!(paths, ["a/b/x", "readme.txt"]);
    }

    #[test]
    fn an_empty_tree_has_no_files() {
        let bytes = wrap(1, &[0]);
        assert_eq!(read_asset_paths(&bytes[..]).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn skips_preload_data() {
        let mut t = Vec::new();
        push_str(&mut t, "txt");
        push_str(&mut t, "docs");
        push_str(&mut t, "a");
        push_entry(&mut t, b"hello");
        push_str(&mut t, "b");
        push_entry(&mut t, &[]);
        t.extend_from_slice(&[0, 0, 0]);
        let paths = read_asset_paths(&wrap(1, &t)[..]).unwrap();
        assert_eq!(paths, ["docs/a.txt", "docs/b.txt"]);
    }

    #[test]
    fn rejects_a_bad_signature_or_version() {
        let mut bytes = wrap(1, &sample());
        bytes[0] ^= 0xFF;
        assert_eq!(read_asset_paths(&bytes[..]), Err(INVALID));
        assert_eq!(read_asset_paths(&wrap(3, &sample())[..]), Err(INVALID));
        assert_eq!(read_asset_paths(&wrap(0, &sample())[..]), Err(INVALID));
    }

    #[test]
    fn rejects_a_truncated_file() {
        let bytes = wrap(2, &sample());
        for cut in [0, 5, 11, 20, 28, bytes.len() - 1] {
            assert_eq!(read_asset_paths(&bytes[..cut]), Err(INVALID), "cut {cut}");
        }
    }

    #[test]
    fn rejects_a_huge_tree_size_without_allocating_it() {
        let mut bytes = wrap(1, &sample());
        bytes[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(read_asset_paths(&bytes[..]), Err(INVALID));
    }

    #[test]
    fn rejects_a_tree_size_larger_than_the_data() {
        let mut bytes = wrap(1, &sample());
        let claimed = (sample().len() as u32) + 50;
        bytes[8..12].copy_from_slice(&claimed.to_le_bytes());
        assert_eq!(read_asset_paths(&bytes[..]), Err(INVALID));
    }

    #[test]
    fn rejects_a_missing_entry_terminator() {
        let mut t = sample();
        let at = t.iter().position(|&b| b == 0xFF).unwrap();
        t[at] = 0x00;
        assert_eq!(read_asset_paths(&wrap(1, &t)[..]), Err(INVALID));
    }

    #[test]
    fn rejects_preload_that_runs_past_the_tree() {
        let mut t = Vec::new();
        push_str(&mut t, "txt");
        push_str(&mut t, "docs");
        push_str(&mut t, "a");
        push_entry(&mut t, &[]);
        let preload_at = t.len() - 2 - 4 - 4 - 2 - 2;
        t[preload_at..preload_at + 2].copy_from_slice(&500u16.to_le_bytes());
        t.extend_from_slice(&[0, 0, 0]);
        assert_eq!(read_asset_paths(&wrap(1, &t)[..]), Err(INVALID));
    }

    #[test]
    fn rejects_an_unterminated_string_and_bad_utf8() {
        assert_eq!(read_asset_paths(&wrap(1, b"txt")[..]), Err(INVALID));
        assert_eq!(
            read_asset_paths(&wrap(1, &[0xFF, 0xFE, 0])[..]),
            Err(INVALID)
        );
    }

    #[test]
    fn caps_the_number_of_entries() {
        let t = sample();
        assert_eq!(parse_tree(&t, 3).unwrap().len(), 3);
        assert_eq!(parse_tree(&t, 2), Err(INVALID));
    }

    #[test]
    fn never_panics_on_garbage() {
        let valid = wrap(2, &sample());
        let mut seed: u64 = 12345;
        let mut next = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize
        };
        for _ in 0..5000 {
            let mut bytes = valid.clone();
            for _ in 0..=(next() % 6) {
                let at = next() % bytes.len();
                bytes[at] = next() as u8;
            }
            if next() % 3 == 0 {
                bytes.truncate(next() % (bytes.len() + 1));
            }
            let _ = read_asset_paths(&bytes[..]);
        }
    }

    #[test]
    fn reports_a_missing_file() {
        let result = read_asset_paths_from_file(Path::new("no-such-file.vpk"));
        assert!(matches!(result, Err(ModError::Io(_))));
    }
}
