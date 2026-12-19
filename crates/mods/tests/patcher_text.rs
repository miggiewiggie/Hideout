use hub_core::mods::{ModError, PatchStatus};
use mods::config_patcher::{apply, remove, status, ADDONS_PATH, MARKER_END, MARKER_START};

const VANILLA: &str = include_str!("fixtures/gameinfo_vanilla.gi");
const OTHER: &str = include_str!("fixtures/gameinfo_other_manager.gi");

fn status_of(ours: bool, other_manager: bool) -> PatchStatus {
    PatchStatus {
        ours,
        other_manager,
    }
}

/// Lines of `after` with `before`'s lines removed in order, or None if `before`
/// is not a subsequence of `after`.
fn added_lines(before: &str, after: &str) -> Option<Vec<String>> {
    let mut old = before.split('\n').peekable();
    let mut added = Vec::new();
    for line in after.split('\n') {
        if old.peek() == Some(&line) {
            old.next();
        } else {
            added.push(line.to_string());
        }
    }
    old.next().is_none().then_some(added)
}

#[test]
fn adds_a_marked_block_above_game_citadel() {
    let patched = apply(VANILLA).unwrap();
    let expected = VANILLA.replace(
        "\t\t\tGame\t\t\t\tcitadel\n",
        &format!(
            "\t\t\t{MARKER_START}\n\
             \t\t\tGame\t\t\t\t{ADDONS_PATH}\n\
             \t\t\tMod\t\t\t\tcitadel\n\
             \t\t\tWrite\t\t\t\tcitadel\n\
             \t\t\t{MARKER_END}\n\
             \t\t\tGame\t\t\t\tcitadel\n"
        ),
    );
    assert_eq!(patched, expected);
}

#[test]
fn changes_nothing_but_the_added_lines() {
    let patched = apply(VANILLA).unwrap();
    let added = added_lines(VANILLA, &patched).expect("original lines were altered");
    assert_eq!(added.len(), 5);
}

#[test]
fn does_not_duplicate_mod_and_write_lines() {
    let patched = apply(OTHER).unwrap();
    let added = added_lines(OTHER, &patched).expect("original lines were altered");
    assert_eq!(added.len(), 3, "{added:?}");
    assert!(added[1].contains(ADDONS_PATH));
}

#[test]
fn copies_the_indentation_of_the_game_citadel_line() {
    let patched = apply(OTHER).unwrap();
    let added = added_lines(OTHER, &patched).unwrap();
    for line in added {
        assert!(line.starts_with(&" ".repeat(12)), "{line:?}");
    }
}

#[test]
fn applying_twice_changes_nothing() {
    for original in [VANILLA, OTHER] {
        let once = apply(original).unwrap();
        assert_eq!(apply(&once).unwrap(), once);
    }
}

#[test]
fn add_then_remove_gives_back_the_original() {
    let crlf = VANILLA.replace('\n', "\r\n");
    let no_final_newline = VANILLA.trim_end_matches('\n');
    for original in [VANILLA, OTHER, crlf.as_str(), no_final_newline] {
        let patched = apply(original).unwrap();
        assert_ne!(patched, original);
        assert_eq!(remove(&patched).unwrap(), original);
    }
}

#[test]
fn keeps_windows_line_endings() {
    let crlf = VANILLA.replace('\n', "\r\n");
    let patched = apply(&crlf).unwrap();
    assert_eq!(
        patched.matches('\n').count(),
        patched.matches("\r\n").count()
    );
}

#[test]
fn remove_does_nothing_when_we_are_not_there() {
    for original in [VANILLA, OTHER] {
        assert_eq!(remove(original).unwrap(), original);
    }
}

#[test]
fn reports_who_has_patched_the_file() {
    assert_eq!(status(VANILLA).unwrap(), status_of(false, false));
    assert_eq!(status(OTHER).unwrap(), status_of(false, true));
    assert_eq!(
        status(&apply(VANILLA).unwrap()).unwrap(),
        status_of(true, false)
    );
    assert_eq!(
        status(&apply(OTHER).unwrap()).unwrap(),
        status_of(true, true)
    );
}

#[test]
fn leaves_the_other_managers_lines_alone() {
    let patched = apply(OTHER).unwrap();
    assert!(added_lines(OTHER, &patched).is_some());
    assert!(patched.contains("// Deadlock Mod Manager - Start"));
    assert!(patched.contains("// Deadlock Mod Manager - End"));
}

#[test]
fn rejects_a_file_without_search_paths() {
    let text = "\"GameInfo\"\n{\n\tFileSystem\n\t{\n\t}\n}\n";
    assert_eq!(apply(text), Err(ModError::GameInfoMalformed));
    assert_eq!(status(text), Err(ModError::GameInfoMalformed));
    assert_eq!(remove(text), Err(ModError::GameInfoMalformed));
}

#[test]
fn ignores_search_paths_inside_comments() {
    let text = "// SearchPaths\n// {\n// Game citadel\n// }\n{\n}\n";
    assert_eq!(apply(text), Err(ModError::GameInfoMalformed));
}

#[test]
fn rejects_a_block_without_game_citadel() {
    let text = "SearchPaths\n{\n\tGame\tcore\n}\n";
    assert_eq!(apply(text), Err(ModError::GameInfoMalformed));
}

#[test]
fn rejects_an_unclosed_block() {
    let text = "SearchPaths\n{\n\tGame\tcitadel\n";
    assert_eq!(apply(text), Err(ModError::GameInfoMalformed));
}

#[test]
fn only_uses_game_citadel_inside_the_block() {
    let decoy = "Other\n{\n\tGame\tcitadel\n}\n// Game citadel\n";
    let text = format!("{decoy}{VANILLA}");
    let patched = apply(&text).unwrap();
    assert!(patched.starts_with(decoy));
    let key = patched.rfind("SearchPaths").unwrap();
    assert!(patched[key..].contains(MARKER_START));
}

#[test]
fn braces_and_keywords_in_comments_do_not_confuse_it() {
    let text = VANILLA.replace(
        "\t\t\tGame\t\t\t\tcitadel\n",
        "\t\t\t// } SearchPaths { Game citadel\n\t\t\tGame\t\t\t\tcitadel // keep\n",
    );
    let patched = apply(&text).unwrap();
    assert!(added_lines(&text, &patched).is_some());
    assert_eq!(remove(&patched).unwrap(), text);
}

#[test]
fn accepts_the_brace_on_the_same_line() {
    let text = "SearchPaths {\n\tGame\tcitadel\n}\n";
    let patched = apply(text).unwrap();
    assert!(patched.contains(ADDONS_PATH));
    assert_eq!(remove(&patched).unwrap(), text);
}

#[test]
fn rejects_half_a_marker_pair() {
    let patched = apply(VANILLA).unwrap();
    let broken = patched.replace(&format!("\t\t\t{MARKER_END}\n"), "");
    assert_eq!(apply(&broken), Err(ModError::GameInfoMalformed));
    assert_eq!(remove(&broken), Err(ModError::GameInfoMalformed));
}

#[test]
fn never_panics_on_odd_input() {
    for text in [
        "",
        "\n",
        "{",
        "}",
        "SearchPaths",
        "SearchPaths {",
        "é SearchPaths é",
    ] {
        let _ = apply(text);
        let _ = remove(text);
        let _ = status(text);
    }
}
