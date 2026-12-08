//! Small file helpers shared by the services: atomic JSON writes like `writeFileAtomically`.
use std::io::Write;
use std::path::Path;

/// `writeFileAtomically(path, content, { createDirectory })`: temp file in the same folder (mode 0600), flush, rename.
pub fn write_atomically(path: &Path, content: &str, create_directory: bool) -> std::io::Result<()> {
    if create_directory && let Some(parent) = path.parent() {
        create_dir_private(parent)?;
    }
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let temporary = path.with_file_name(name);
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// `mkdir(path, { recursive: true, mode: 0o700 })`.
pub fn create_dir_private(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(path)
    }
}

/// `isPathInside(root, target)`.
pub fn is_path_inside(root: &Path, target: &Path) -> bool {
    target.strip_prefix(root).is_ok()
}
