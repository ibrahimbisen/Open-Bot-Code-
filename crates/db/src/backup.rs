//! Pre-upgrade backup of `codebot.db` (+ `-wal`), taken before Rust opens a file that still needs migrations.
//!
//! The copy is `codebot.db.pre-rust-<label>` (and `...-wal`). It is made once per label, only when the file
//! exists and has pending migrations, so a normal start of an up-to-date database copies nothing.
use crate::schema::{Result, needs_migration};
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};

/// Keep the label safe for a file name (app versions like `0.77.1-beta.2` stay as they are).
pub fn sanitize_label(label: &str) -> String {
    label.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect()
}

/// Copies the database when it exists and needs migrating. Returns the backup path when a copy was made.
/// A file that cannot be inspected is backed up too (the safe side).
pub fn backup_before_upgrade(user_data_path: &Path, label: &str) -> Result<Option<PathBuf>> {
    let db = user_data_path.join("codebot.db");
    if !db.is_file() || std::fs::metadata(&db)?.len() == 0 {
        return Ok(None);
    }
    let target = user_data_path.join(format!("codebot.db.pre-rust-{}", sanitize_label(label)));
    if target.exists() {
        return Ok(None);
    }
    let pending = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .ok()
        .and_then(|conn| needs_migration(&conn).ok())
        .unwrap_or(true);
    if !pending {
        return Ok(None);
    }
    let wal = PathBuf::from(format!("{}-wal", db.display()));
    let wal_target = PathBuf::from(format!("{}-wal", target.display()));
    // Copy the WAL first only if it is there; the main file second. Both are private files.
    std::fs::copy(&db, &target)?;
    if wal.is_file() {
        std::fs::copy(&wal, &wal_target)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600));
        if wal_target.is_file() {
            let _ = std::fs::set_permissions(&wal_target, std::fs::Permissions::from_mode(0o600));
        }
    }
    Ok(Some(target))
}
