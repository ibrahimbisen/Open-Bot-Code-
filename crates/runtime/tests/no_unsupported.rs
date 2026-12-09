//! RT-WIRE hands a turn back to the TypeScript loop (`adoptTurn`) when the Rust code answers `TurnError::Unsupported`.
//! That hand-over is only safe when nothing was written before the answer, or TypeScript writes the same things twice.
//! The turn loop, boot recovery, the drain scheduler (with the delivery start) and the thread lifecycle have no
//! `Unsupported` branch at all, so the rule holds for them trivially. This test keeps it that way: a new
//! `Unsupported("...")` in these modules fails here, and whoever adds one must return it before the first port write
//! and add a replay test that shows it.
use std::path::Path;

fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn turn_modules_have_no_unsupported_branch() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    for module in ["turn_lifecycle", "boot_recovery", "drain_scheduler", "thread_lifecycle"] {
        let file = src.join(format!("{module}.rs"));
        assert!(file.exists(), "{module}.rs is missing");
        files.push(file);
        let dir = src.join(module);
        if dir.is_dir() {
            sources(&dir, &mut files);
        }
    }
    let mut found = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        for (line, content) in text.lines().enumerate() {
            let code = content.split("//").next().unwrap_or("");
            if code.contains("Unsupported(\"") {
                found.push(format!("{}:{}: {}", file.display(), line + 1, content.trim()));
            }
        }
    }
    assert!(found.is_empty(), "Unsupported branches (each must come before the turn's first write, with a test):\n{}", found.join("\n"));
    assert!(files.len() >= 10, "only {} files scanned", files.len());
}
