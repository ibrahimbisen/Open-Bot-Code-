//! A read-only LevelDB reader for the Chromium stores the Electron app left behind (`Local Storage/leveldb` of the
//! renderer and of the browser partitions). It never opens a file for writing, never takes the `LOCK` file and
//! never deletes anything: the Electron app can open the folder again after the migration.
//!
//! The live files come from `CURRENT` and its `MANIFEST` (the version edits: new and deleted tables, the log
//! number). Every live table and every log at or after the log number is read; for each user key the entry with the
//! highest sequence number wins (a deletion hides the key). When `CURRENT` or the manifest cannot be read, every
//! table and log in the folder is read instead and the result says so (`used_manifest: false`).
pub mod coding;
pub mod log;
pub mod snappy;
pub mod table;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use coding::Cursor;

/// Comparators whose key equality is byte equality: LevelDB's own and Chromium IndexedDB's (`idb_cmp1`).
const KNOWN_COMPARATORS: &[&[u8]] = &[b"leveldb.BytewiseComparator", b"idb_cmp1"];

/// What one read of a LevelDB folder found.
#[derive(Debug, Default)]
pub struct Snapshot {
    /// The live user keys and their values, in byte order of the keys.
    pub entries: BTreeMap<Vec<u8>, Vec<u8>>,
    /// The files that were read (table and log names).
    pub files: Vec<String>,
    /// True when the live set came from the manifest; false when every file in the folder was read.
    pub used_manifest: bool,
    /// Damage found and skipped (file name and reason). Empty for a healthy folder.
    pub problems: Vec<String>,
    /// Puts and deletions seen in all files before the merge (a count, for the report).
    pub records_seen: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Version {
    log_number: u64,
    prev_log_number: u64,
    tables: BTreeSet<u64>,
}

/// Reads a LevelDB folder. `Err` only when the folder cannot be listed at all.
pub fn read_db(dir: &Path) -> std::io::Result<Snapshot> {
    let listing = list_files(dir)?;
    let mut snapshot = Snapshot::default();
    let version = match read_version(dir) {
        Ok(version) => {
            snapshot.used_manifest = true;
            Some(version)
        }
        Err(problem) => {
            snapshot.problems.push(format!("manifest: {problem}; every file in the folder is read instead"));
            None
        }
    };
    let mut merged: BTreeMap<Vec<u8>, (u64, Option<Vec<u8>>)> = BTreeMap::new();
    let mut put = |key: Vec<u8>, sequence: u64, value: Option<Vec<u8>>| {
        let newer = merged.get(&key).is_none_or(|(seen, _)| sequence >= *seen);
        if newer {
            merged.insert(key, (sequence, value));
        }
    };
    for (number, kind) in &listing {
        let live = match (&version, kind) {
            (None, _) => true,
            (Some(v), FileKind::Table) => v.tables.contains(number),
            (Some(v), FileKind::Log) => *number >= v.log_number || (v.prev_log_number != 0 && *number == v.prev_log_number),
        };
        if !live {
            continue;
        }
        let name = file_name(*number, *kind, dir);
        let path = dir.join(&name);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                snapshot.problems.push(format!("{name}: {error}"));
                continue;
            }
        };
        snapshot.files.push(name.clone());
        match kind {
            FileKind::Table => match table::read_table(&bytes) {
                Ok(read) => {
                    snapshot.problems.extend(read.problems.into_iter().map(|p| format!("{name}: {p}")));
                    for entry in read.entries {
                        let Some((user_key, sequence, is_value)) = split_internal_key(&entry.internal_key) else {
                            snapshot.problems.push(format!("{name}: bad internal key"));
                            continue;
                        };
                        snapshot.records_seen += 1;
                        put(user_key.to_vec(), sequence, is_value.then_some(entry.value));
                    }
                }
                Err(problem) => snapshot.problems.push(format!("{name}: {problem}")),
            },
            FileKind::Log => {
                let read = log::read_records(&bytes);
                snapshot.problems.extend(read.problems.into_iter().map(|p| format!("{name}: {p}")));
                for record in read.records {
                    match log::decode_batch(&record) {
                        Ok(ops) => {
                            for op in ops {
                                snapshot.records_seen += 1;
                                put(op.key, op.sequence, op.value);
                            }
                        }
                        Err(problem) => snapshot.problems.push(format!("{name}: {problem}")),
                    }
                }
            }
        }
    }
    if let Some(version) = &version {
        for table in &version.tables {
            if !listing.iter().any(|(n, k)| n == table && *k == FileKind::Table) {
                snapshot.problems.push(format!("table {table:06} is in the manifest but missing"));
            }
        }
    }
    snapshot.entries = merged.into_iter().filter_map(|(key, (_, value))| value.map(|v| (key, v))).collect();
    Ok(snapshot)
}

/// Splits an internal key into the user key, the sequence number and whether it is a value (not a deletion).
pub fn split_internal_key(internal: &[u8]) -> Option<(&[u8], u64, bool)> {
    if internal.len() < 8 {
        return None;
    }
    let (user, tag) = internal.split_at(internal.len() - 8);
    let tag = u64::from_le_bytes(tag.try_into().ok()?);
    let kind = (tag & 0xff) as u8;
    match kind {
        0 | 1 => Some((user, tag >> 8, kind == 1)),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum FileKind {
    Table,
    Log,
}

fn file_name(number: u64, kind: FileKind, dir: &Path) -> String {
    match kind {
        FileKind::Log => format!("{number:06}.log"),
        FileKind::Table => {
            let ldb = format!("{number:06}.ldb");
            if dir.join(&ldb).is_file() { ldb } else { format!("{number:06}.sst") }
        }
    }
}

/// The table and log files of the folder, by number (tables before logs of the same number: never both).
fn list_files(dir: &Path) -> std::io::Result<Vec<(u64, FileKind)>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some((stem, ext)) = name.split_once('.') else { continue };
        let Ok(number) = stem.parse::<u64>() else { continue };
        let kind = match ext {
            "ldb" | "sst" => FileKind::Table,
            "log" => FileKind::Log,
            _ => continue,
        };
        out.push((number, kind));
    }
    out.sort();
    out.dedup();
    Ok(out)
}

fn read_version(dir: &Path) -> Result<Version, String> {
    let current = std::fs::read_to_string(dir.join("CURRENT")).map_err(|e| format!("CURRENT: {e}"))?;
    let name = current.strip_suffix('\n').ok_or("CURRENT does not end with a newline")?;
    if !name.starts_with("MANIFEST-") || name.contains(['/', '\\']) {
        return Err(format!("CURRENT names {name:?}"));
    }
    let bytes = std::fs::read(dir.join(name)).map_err(|e| format!("{name}: {e}"))?;
    let read = log::read_records(&bytes);
    if !read.problems.is_empty() {
        return Err(format!("{name}: {}", read.problems.join("; ")));
    }
    let mut version = Version { log_number: 0, prev_log_number: 0, tables: BTreeSet::new() };
    let mut saw_log_number = false;
    for record in &read.records {
        apply_edit(&mut version, record, &mut saw_log_number).map_err(|e| format!("{name}: {e}"))?;
    }
    if !saw_log_number {
        return Err(format!("{name}: no log number"));
    }
    Ok(version)
}

const TAG_COMPARATOR: u32 = 1;
const TAG_LOG_NUMBER: u32 = 2;
const TAG_NEXT_FILE: u32 = 3;
const TAG_LAST_SEQUENCE: u32 = 4;
const TAG_COMPACT_POINTER: u32 = 5;
const TAG_DELETED_FILE: u32 = 6;
const TAG_NEW_FILE: u32 = 7;
const TAG_PREV_LOG_NUMBER: u32 = 9;

/// `VersionEdit::DecodeFrom` applied to the running version.
fn apply_edit(version: &mut Version, record: &[u8], saw_log_number: &mut bool) -> Result<(), String> {
    let mut cursor = Cursor::new(record);
    while !cursor.is_empty() {
        let tag = cursor.varint32().ok_or("bad version edit tag")?;
        match tag {
            TAG_COMPARATOR => {
                let name = cursor.length_prefixed().ok_or("bad comparator")?;
                // IndexedDB's comparator orders decoded keys, but its key encoding is canonical: equal keys have
                // equal bytes, so the merge by bytes gives the same result.
                if !KNOWN_COMPARATORS.contains(&name) {
                    return Err(format!("unknown comparator {:?}", String::from_utf8_lossy(name)));
                }
            }
            TAG_LOG_NUMBER => {
                version.log_number = cursor.varint64().ok_or("bad log number")?;
                *saw_log_number = true;
            }
            TAG_PREV_LOG_NUMBER => version.prev_log_number = cursor.varint64().ok_or("bad previous log number")?,
            TAG_NEXT_FILE | TAG_LAST_SEQUENCE => {
                cursor.varint64().ok_or("bad number")?;
            }
            TAG_COMPACT_POINTER => {
                cursor.varint32().ok_or("bad compaction pointer")?;
                cursor.length_prefixed().ok_or("bad compaction pointer")?;
            }
            TAG_DELETED_FILE => {
                cursor.varint32().ok_or("bad deleted file")?;
                let number = cursor.varint64().ok_or("bad deleted file")?;
                version.tables.remove(&number);
            }
            TAG_NEW_FILE => {
                cursor.varint32().ok_or("bad new file")?;
                let number = cursor.varint64().ok_or("bad new file")?;
                cursor.varint64().ok_or("bad new file")?;
                cursor.length_prefixed().ok_or("bad new file")?;
                cursor.length_prefixed().ok_or("bad new file")?;
                version.tables.insert(number);
            }
            other => return Err(format!("unknown version edit tag {other}")),
        }
    }
    Ok(())
}

/// Where a LevelDB folder is, for reports.
pub fn describe(dir: &Path) -> PathBuf {
    dir.to_path_buf()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::coding::put_varint64;
    use super::log::tests::{LogWriter, batch};
    use super::table::tests::{build_table, internal_key};
    use super::*;

    pub fn manifest_edit(log_number: Option<u64>, new_tables: &[u64], deleted: &[u64]) -> Vec<u8> {
        let mut out = Vec::new();
        put_varint64(&mut out, u64::from(TAG_COMPARATOR));
        let name = b"leveldb.BytewiseComparator";
        put_varint64(&mut out, name.len() as u64);
        out.extend_from_slice(name);
        if let Some(log) = log_number {
            put_varint64(&mut out, u64::from(TAG_LOG_NUMBER));
            put_varint64(&mut out, log);
        }
        for table in deleted {
            put_varint64(&mut out, u64::from(TAG_DELETED_FILE));
            put_varint64(&mut out, 0);
            put_varint64(&mut out, *table);
        }
        for table in new_tables {
            put_varint64(&mut out, u64::from(TAG_NEW_FILE));
            put_varint64(&mut out, 0);
            put_varint64(&mut out, *table);
            put_varint64(&mut out, 100);
            for key in [b"a".as_slice(), b"z".as_slice()] {
                let ikey = internal_key(key, 1, true);
                put_varint64(&mut out, ikey.len() as u64);
                out.extend_from_slice(&ikey);
            }
        }
        out
    }

    fn write_manifest(dir: &Path, number: u64, edits: &[Vec<u8>]) {
        let mut writer = LogWriter::new();
        for edit in edits {
            writer.add(edit);
        }
        std::fs::write(dir.join(format!("MANIFEST-{number:06}")), writer.data).unwrap();
        std::fs::write(dir.join("CURRENT"), format!("MANIFEST-{number:06}\n")).unwrap();
    }

    fn write_log(dir: &Path, number: u64, batches: &[Vec<u8>]) {
        let mut writer = LogWriter::new();
        for b in batches {
            writer.add(b);
        }
        std::fs::write(dir.join(format!("{number:06}.log")), writer.data).unwrap();
    }

    #[test]
    fn merges_tables_and_logs_by_sequence_and_hides_deleted_keys() {
        let dir = tempfile::tempdir().unwrap();
        let table = build_table(
            &[
                (internal_key(b"a", 1, true), b"old-a".to_vec()),
                (internal_key(b"b", 2, true), b"b".to_vec()),
                (internal_key(b"c", 3, true), b"c".to_vec()),
            ],
            2,
            true,
        );
        std::fs::write(dir.path().join("000005.ldb"), table).unwrap();
        let dead = build_table(&[(internal_key(b"ghost", 99, true), b"x".to_vec())], 2, false);
        std::fs::write(dir.path().join("000004.ldb"), dead).unwrap();
        write_log(dir.path(), 3, &[batch(50, &[(b"stale", Some(b"x"))])]);
        write_log(dir.path(), 7, &[batch(10, &[(b"a", Some(b"new-a")), (b"b", None)]), batch(12, &[(b"d", Some(b"d"))])]);
        write_manifest(dir.path(), 6, &[manifest_edit(Some(7), &[4, 5], &[]), manifest_edit(None, &[], &[4])]);
        let snapshot = read_db(dir.path()).unwrap();
        assert!(snapshot.used_manifest);
        assert!(snapshot.problems.is_empty(), "{:?}", snapshot.problems);
        let entries: Vec<(&[u8], &[u8])> = snapshot.entries.iter().map(|(k, v)| (k.as_slice(), v.as_slice())).collect();
        assert_eq!(entries, vec![(b"a".as_slice(), b"new-a".as_slice()), (b"c", b"c"), (b"d", b"d")]);
        assert_eq!(snapshot.files, vec!["000005.ldb".to_owned(), "000007.log".to_owned()]);
    }

    #[test]
    fn without_a_manifest_every_file_is_read_and_the_result_says_so() {
        let dir = tempfile::tempdir().unwrap();
        write_log(dir.path(), 3, &[batch(1, &[(b"k", Some(b"v1"))])]);
        write_log(dir.path(), 9, &[batch(5, &[(b"k", Some(b"v2"))])]);
        let snapshot = read_db(dir.path()).unwrap();
        assert!(!snapshot.used_manifest);
        assert_eq!(snapshot.problems.len(), 1);
        assert_eq!(snapshot.entries.get(b"k".as_slice()).map(Vec::as_slice), Some(b"v2".as_slice()));
    }

    #[test]
    fn a_missing_table_and_a_broken_log_are_reported_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        write_log(dir.path(), 2, &[batch(1, &[(b"k", Some(b"v"))])]);
        let mut log = std::fs::read(dir.path().join("000002.log")).unwrap();
        log.extend_from_slice(&[1, 2, 3, 4, 200, 0, 1, 9, 9]);
        std::fs::write(dir.path().join("000002.log"), log).unwrap();
        write_manifest(dir.path(), 1, &[manifest_edit(Some(2), &[8], &[])]);
        let snapshot = read_db(dir.path()).unwrap();
        assert_eq!(snapshot.entries.len(), 1);
        assert!(snapshot.problems.iter().any(|p| p.contains("missing")), "{:?}", snapshot.problems);
    }

    #[test]
    fn internal_keys_split_into_user_key_sequence_and_kind() {
        let key = internal_key(b"user", 77, false);
        assert_eq!(split_internal_key(&key), Some((b"user".as_slice(), 77, false)));
        assert_eq!(split_internal_key(b"short"), None);
    }
}
