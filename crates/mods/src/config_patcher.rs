//! Edits the text of `gameinfo.gi`. Pure functions, no file access.
//! Only the `SearchPaths` block is ever changed, and only between our markers.

use std::ops::Range;

use hub_core::mods::{ModError, PatchStatus};

// The app's working name is "Hideout". Change these three together.
pub const MARKER_START: &str = "// Hideout - Start";
pub const MARKER_END: &str = "// Hideout - End";
pub const ADDONS_PATH: &str = "citadel/addons_hideout";

const MALFORMED: ModError = ModError::GameInfoMalformed;

pub fn status(text: &str) -> Result<PatchStatus, ModError> {
    let lines: Vec<&str> = text.split('\n').collect();
    let body = search_paths_body(&lines)?;
    Ok(PatchStatus {
        ours: find_ours(&lines, &body)?.is_some(),
        other_manager: lines.iter().any(|line| is_foreign_start(line)),
    })
}

/// Adds our block above `Game citadel`. Does nothing if it is already there.
pub fn apply(text: &str) -> Result<String, ModError> {
    let lines: Vec<&str> = text.split('\n').collect();
    let body = search_paths_body(&lines)?;
    if find_ours(&lines, &body)?.is_some() {
        return Ok(text.to_owned());
    }

    let at = body
        .clone()
        .find(|&i| is_game_citadel(lines[i]))
        .ok_or(MALFORMED)?;
    let (indent, gap) = layout(lines[at]);
    let cr = if text.contains("\r\n") { "\r" } else { "" };

    // Without explicit Mod and Write lines, the game treats the first `Game`
    // path as the place it writes to. That must stay `citadel`, not our folder.
    let has_key = |key: &str| {
        body.clone().any(|i| {
            let code = code_part(lines[i]);
            let mut tokens = code.split_whitespace();
            tokens.next().is_some_and(|t| t.eq_ignore_ascii_case(key))
        })
    };

    let mut added = vec![format!("{indent}{MARKER_START}{cr}")];
    added.push(format!("{indent}Game{gap}{ADDONS_PATH}{cr}"));
    if !has_key("Mod") {
        added.push(format!("{indent}Mod{gap}citadel{cr}"));
    }
    if !has_key("Write") {
        added.push(format!("{indent}Write{gap}citadel{cr}"));
    }
    added.push(format!("{indent}{MARKER_END}{cr}"));

    let mut out: Vec<&str> = lines[..at].to_vec();
    out.extend(added.iter().map(String::as_str));
    out.extend_from_slice(&lines[at..]);
    Ok(out.join("\n"))
}

/// Removes only what sits between our markers. Does nothing if we aren't there.
pub fn remove(text: &str) -> Result<String, ModError> {
    let lines: Vec<&str> = text.split('\n').collect();
    let body = search_paths_body(&lines)?;
    let Some((start, end)) = find_ours(&lines, &body)? else {
        return Ok(text.to_owned());
    };
    let mut out: Vec<&str> = lines[..start].to_vec();
    out.extend_from_slice(&lines[end + 1..]);
    Ok(out.join("\n"))
}

/// The line without its `//` comment.
fn code_part(line: &str) -> &str {
    line.find("//").map_or(line, |i| &line[..i])
}

/// Another manager's start marker, like `// Deadlock Mod Manager - Start`.
fn is_foreign_start(line: &str) -> bool {
    let line = line.trim();
    line.starts_with("//") && line.ends_with("- Start") && line != MARKER_START
}

fn is_game_citadel(line: &str) -> bool {
    let mut tokens = code_part(line).split_whitespace();
    let key = tokens
        .next()
        .is_some_and(|t| t.eq_ignore_ascii_case("Game"));
    let value = tokens
        .next()
        .is_some_and(|t| t.eq_ignore_ascii_case("citadel"));
    key && value && tokens.next().is_none()
}

/// The indentation of a line, and the whitespace between its key and value.
fn layout(line: &str) -> (&str, &str) {
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];
    let after_key = &trimmed[trimmed.split_whitespace().next().map_or(0, str::len)..];
    let gap = &after_key[..after_key.len() - after_key.trim_start().len()];
    (indent, gap)
}

/// Line numbers of the lines inside the braces of the first `SearchPaths` block.
fn search_paths_body(lines: &[&str]) -> Result<Range<usize>, ModError> {
    const KEY: &str = "SearchPaths";
    for (i, line) in lines.iter().enumerate() {
        let code = code_part(line).trim();
        let Some(head) = code
            .get(..KEY.len())
            .filter(|h| h.eq_ignore_ascii_case(KEY))
        else {
            continue;
        };
        let rest = code[head.len()..].trim();
        let open = if rest == "{" {
            Some(i)
        } else if rest.is_empty() {
            // The brace may be on a later line, after blanks and comments.
            lines[i + 1..]
                .iter()
                .position(|l| !code_part(l).trim().is_empty())
                .map(|offset| i + 1 + offset)
                .filter(|&j| code_part(lines[j]).trim() == "{")
        } else {
            None
        };
        let Some(open) = open else { continue };

        let mut depth = 1usize;
        for (k, line) in lines.iter().enumerate().skip(open + 1) {
            for c in code_part(line).chars() {
                match c {
                    '{' => depth += 1,
                    '}' => depth -= 1,
                    _ => {}
                }
            }
            if depth == 0 {
                return Ok(open + 1..k);
            }
        }
        return Err(MALFORMED);
    }
    Err(MALFORMED)
}

/// The start and end lines of our block, if present.
fn find_ours(lines: &[&str], body: &Range<usize>) -> Result<Option<(usize, usize)>, ModError> {
    let find = |marker: &str| body.clone().find(|&i| lines[i].trim() == marker);
    match (find(MARKER_START), find(MARKER_END)) {
        (None, None) => Ok(None),
        (Some(start), Some(end)) if start < end => Ok(Some((start, end))),
        _ => Err(MALFORMED),
    }
}
