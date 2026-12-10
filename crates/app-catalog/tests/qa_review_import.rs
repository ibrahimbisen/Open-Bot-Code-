use std::collections::{BTreeMap, BTreeSet};

use codebot_app_catalog::import::archive::{Limits, read_archive, write_imported_files, write_tree};

fn limits() -> Limits {
    Limits { files: 100, bytes: None, expanded_too_large: "too many".to_owned(), invalid: "invalid".to_owned() }
}

fn export(folder: &std::path::Path, files: &[(&str, &[u8])]) -> std::path::PathBuf {
    let map: BTreeMap<String, Vec<u8>> = files.iter().map(|(name, data)| ((*name).to_owned(), data.to_vec())).collect();
    let path = folder.join("export.zip");
    std::fs::write(&path, codebot_services::skill_source::zip_files(&map, &BTreeSet::new()).unwrap()).unwrap();
    path
}

/// RP-014: `resolve` of archive.rs sets the target to the bare root (`\`) on `Component::RootDir` and so drops the
/// drive (`C:`) that `Component::Prefix` gave. On Windows every write of `write_tree` and `write_imported_files` then
/// goes to the drive of the current folder. When the agent workspace is on another drive than the current folder
/// (for example GitHub's Windows runners: the crate on `D:`, the temp folder on `C:`), the files go to the wrong drive
/// and the folder stays empty. Node's `path.resolve` keeps the drive.
#[test]
fn rp014_written_files_stay_on_the_drive_of_the_workspace() {
    let folder = tempfile::tempdir().unwrap();
    let skill = folder.path().join("workspace").join(".codebot-skill-staging").join("notes");
    write_tree(&skill, &[("SKILL.md".to_owned(), b"---\nname: Notes\n---\n".to_vec())]).unwrap();
    assert!(skill.join("SKILL.md").is_file(), "the skill file is not in {}", skill.display());

    let path = export(folder.path(), &[("readme.md", b"read me")]);
    let archive = read_archive(&path, &limits()).unwrap();
    let files = vec![("readme.md".to_owned(), archive.get("readme.md").unwrap().clone())];
    let root = folder.path().join("workspace").join("Imported files");
    let mut warnings = Vec::new();
    write_imported_files(&root, &archive, &files, "Agent", &mut warnings, false).unwrap();
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(std::fs::read(root.join("readme.md")).unwrap(), b"read me");
}

/// RP-015: `extname` of archive.rs splits the path only at `/`. `copyName` gets the full target path, and on Windows
/// that path has `\`. Node's `path.extname` on Windows splits at `\` and `/`. So, on Windows, a second copy of a file
/// with no extension, in a workspace whose path has a dot (`C:\Users\john.doe\...`), gets the name
/// `C:\Users\john (2).doe\...\notes`: that folder does not exist and the file is skipped. A dot file gets
/// ` (2).bashrc`, not `.bashrc (2)`.
#[test]
fn rp015_a_second_copy_keeps_its_folder_and_name_style() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("john.doe").join("Imported files");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("notes"), b"old").unwrap();
    std::fs::write(root.join(".bashrc"), b"old").unwrap();
    let path = export(folder.path(), &[("notes", b"new notes"), (".bashrc", b"new rc")]);
    let archive = read_archive(&path, &limits()).unwrap();
    let files: Vec<_> =
        ["notes", ".bashrc"].iter().map(|name| ((*name).to_owned(), archive.get(name).unwrap().clone())).collect();
    let mut warnings = Vec::new();
    write_imported_files(&root, &archive, &files, "Agent", &mut warnings, false).unwrap();
    assert_eq!(std::fs::read(root.join("notes (2)")).unwrap(), b"new notes");
    assert_eq!(std::fs::read(root.join(".bashrc (2)")).unwrap(), b"new rc");
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings.iter().all(|warning| !warning.contains("skipped")), "{warnings:?}");
}
