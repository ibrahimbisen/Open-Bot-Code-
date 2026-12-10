//! QA (QA-WT): project rules on text where JS and Rust white space differ. TS `project-service.ts` checks a name with
//! `input.name.trim()` (JS trim: removes U+FEFF, keeps U+0085 NEXT LINE). The project service port
//! (`project_service.rs`, `graph::js_trim`) matches. `project::validate_name` (probe method `workflows:project.name`,
//! not called by the app today) trimmed with `char::is_whitespace`, which also removes U+0085 (part of QA bug #6, fixed
//! during the QA run; regression test).
use codebot_workflows::project::{folder_inside, validate_name};

#[test]
fn names_trim_like_javascript() {
    assert_eq!(validate_name("  Launch \u{feff}"), Ok("Launch".to_owned()));
    assert_eq!(validate_name("\u{feff}\u{3000}"), Err("Give the project a name.".to_owned()));
}

#[test]
fn a_next_line_character_is_part_of_the_name() {
    assert_eq!(validate_name("\u{85}"), Ok("\u{85}".to_owned()));
    assert_eq!(validate_name("Launch\u{85}"), Ok("Launch\u{85}".to_owned()));
}

#[test]
fn folders_inside_like_folder_inside_of_the_contracts() {
    // Values of `folderInside` (packages/contracts/src/ipc-agent-folders.ts) for the same arguments.
    let cases = [
        ("/a", "/a", true),
        ("/a/", "/a/b", true),
        ("/a", "/ab", false),
        ("/a", "/a/../b", true),
        ("", "/x", true),
        ("C:\\work", "C:\\work\\x", true),
        ("C:\\work", "c:\\work\\x", false),
        ("/é", "/é/x", true),
        ("/a/", "/a", false),
    ];
    for (root, path, inside) in cases {
        assert_eq!(folder_inside(root, path), inside, "{root:?} {path:?}");
    }
}
