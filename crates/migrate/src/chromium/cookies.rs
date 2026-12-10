//! The cookies of a Chromium profile (`Network/Cookies`, older `Cookies`; `net/extras/sqlite/
//! sqlite_persistent_cookie_store.cc`). The Electron app encrypts them (`enableCookieEncryption` fuse) with the same
//! OSCrypt key as `safeStorage`; from database version 24 the plain text starts with SHA-256 of the cookie's domain.
//!
//! The database is read from a scratch copy, so the original and its journal stay as they are. Values are kept in
//! memory only, in the shape of CDP `Network.CookieParam`, for the Rust browser to set them in its own profile.
use std::path::{Path, PathBuf};

use codebot_os::safe_storage::OsCryptKeys;
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};

/// Seconds between 1601-01-01 (Windows epoch, Chromium's time base) and 1970-01-01.
const WINDOWS_TO_UNIX_SECONDS: i64 = 11_644_473_600;
const DOMAIN_HASH_VERSION: i64 = 24;

/// One cookie. Its `Debug` text leaves the value out, so a log line never holds a sign-in.
#[derive(Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cookie {
    pub name: String,
    pub value: String,
    /// Chromium's `host_key`: with a leading dot a domain cookie, without one a host-only cookie (for CDP, set a
    /// host-only cookie with `url` and no `domain`).
    pub domain: String,
    pub host_only: bool,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    /// "Strict", "Lax" or "None"; absent when Chromium had no value (unspecified).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub same_site: Option<&'static str>,
    /// Unix seconds; absent for a session cookie.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires: Option<f64>,
    pub priority: &'static str,
    pub source_scheme: &'static str,
    pub source_port: i64,
    /// A partitioned (CHIPS) cookie: its top-level site.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partition_key: Option<String>,
}

impl std::fmt::Debug for Cookie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cookie")
            .field("name", &self.name)
            .field("value", &format_args!("<{} bytes>", self.value.len()))
            .field("domain", &self.domain)
            .field("host_only", &self.host_only)
            .field("path", &self.path)
            .field("secure", &self.secure)
            .field("http_only", &self.http_only)
            .field("same_site", &self.same_site)
            .field("expires", &self.expires)
            .field("priority", &self.priority)
            .field("source_scheme", &self.source_scheme)
            .field("source_port", &self.source_port)
            .field("partition_key", &self.partition_key)
            .finish()
    }
}

impl std::fmt::Debug for CookieRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CookieRead")
            .field("version", &self.version)
            .field("rows", &self.rows)
            .field("cookies", &self.cookies.len())
            .field("failed", &self.failed)
            .finish()
    }
}

pub struct CookieRead {
    pub version: i64,
    pub rows: u32,
    pub cookies: Vec<Cookie>,
    /// Rows that could not be opened (no key, wrong key, bad domain hash): count by reason.
    pub failed: Vec<(String, u32)>,
}

/// The cookie database of a profile folder, if there is one.
pub fn database_path(profile: &Path) -> Option<PathBuf> {
    [profile.join("Network").join("Cookies"), profile.join("Cookies")].into_iter().find(|p| p.is_file())
}

/// Reads the cookies of a database file. `keys` None: only plain (unencrypted) values are read.
pub fn read(db: &Path, scratch: &Path, keys: Option<&OsCryptKeys>) -> Result<CookieRead, String> {
    let _ = std::fs::remove_dir_all(scratch);
    std::fs::create_dir_all(scratch).map_err(|e| format!("cannot make the scratch folder: {e}"))?;
    let copy = scratch.join("Cookies");
    let result = (|| {
        std::fs::copy(db, &copy).map_err(|e| format!("cannot copy the cookie database: {e}"))?;
        for suffix in ["-journal", "-wal"] {
            let mut side = db.as_os_str().to_owned();
            side.push(suffix);
            let side = PathBuf::from(side);
            if side.is_file() {
                let mut to = copy.as_os_str().to_owned();
                to.push(suffix);
                std::fs::copy(&side, PathBuf::from(to)).map_err(|e| format!("cannot copy {suffix}: {e}"))?;
            }
        }
        let conn = Connection::open_with_flags(&copy, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|e| format!("cannot open the cookie database: {e}"))?;
        read_connection(&conn, keys)
    })();
    let _ = std::fs::remove_dir_all(scratch);
    result
}

fn read_connection(conn: &Connection, keys: Option<&OsCryptKeys>) -> Result<CookieRead, String> {
    let version: i64 = conn
        .query_row("SELECT value FROM meta WHERE key = 'version'", [], |r| r.get::<_, String>(0))
        .map_err(|e| format!("no cookie database version: {e}"))?
        .parse()
        .map_err(|_| "bad cookie database version".to_owned())?;
    let mut statement = conn.prepare("SELECT * FROM cookies").map_err(|e| e.to_string())?;
    let columns: Vec<String> = statement.column_names().map(str::to_owned).collect();
    let index = |name: &str| columns.iter().position(|c| c == name);
    let col = |name: &str| index(name).ok_or_else(|| format!("the cookies table has no {name} column"));
    let (host, name, value, encrypted, path) =
        (col("host_key")?, col("name")?, col("value")?, col("encrypted_value")?, col("path")?);
    let (expires, secure, http_only) = (col("expires_utc")?, col("is_secure")?, col("is_httponly")?);
    let persistent = index("is_persistent").or(index("persistent"));
    let (same_site, priority, scheme, port, top_frame) =
        (index("samesite"), index("priority"), index("source_scheme"), index("source_port"), index("top_frame_site_key"));
    let mut out = CookieRead { version, rows: 0, cookies: Vec::new(), failed: Vec::new() };
    let mut rows = statement.query([]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        out.rows += 1;
        let int = |i: Option<usize>| i.and_then(|i| row.get::<_, i64>(i).ok());
        let host_key: String = row.get(host).map_err(|e| e.to_string())?;
        let plain: String = row.get(value).unwrap_or_default();
        let sealed: Vec<u8> = row.get(encrypted).unwrap_or_default();
        let text = if sealed.is_empty() {
            Ok(plain)
        } else {
            open_value(&sealed, &host_key, version, keys)
        };
        let text = match text {
            Ok(text) => text,
            Err(reason) => {
                match out.failed.iter_mut().find(|(r, _)| *r == reason) {
                    Some((_, n)) => *n += 1,
                    None => out.failed.push((reason, 1)),
                }
                continue;
            }
        };
        let expires_utc = int(Some(expires)).unwrap_or(0);
        let is_persistent = int(persistent).map_or(expires_utc != 0, |p| p != 0);
        out.cookies.push(Cookie {
            name: row.get(name).map_err(|e| e.to_string())?,
            value: text,
            host_only: !host_key.starts_with('.'),
            domain: host_key,
            path: row.get(path).map_err(|e| e.to_string())?,
            secure: int(Some(secure)) == Some(1),
            http_only: int(Some(http_only)) == Some(1),
            same_site: match int(same_site) {
                Some(0) => Some("None"),
                Some(1) => Some("Lax"),
                Some(2) => Some("Strict"),
                _ => None,
            },
            expires: (is_persistent && expires_utc > 0).then(|| chromium_time_to_unix(expires_utc)),
            priority: match int(priority) {
                Some(0) => "Low",
                Some(2) => "High",
                _ => "Medium",
            },
            source_scheme: match int(scheme) {
                Some(1) => "NonSecure",
                Some(2) => "Secure",
                _ => "Unset",
            },
            source_port: int(port).unwrap_or(-1),
            partition_key: top_frame.and_then(|i| row.get::<_, String>(i).ok()).filter(|k| !k.is_empty()),
        });
    }
    Ok(out)
}

fn open_value(sealed: &[u8], host_key: &str, version: i64, keys: Option<&OsCryptKeys>) -> Result<String, String> {
    let keys = keys.ok_or("no key to open encrypted cookies")?;
    let plain = keys.decrypt(sealed).ok_or("the key does not open this cookie")?;
    let plain = if version >= DOMAIN_HASH_VERSION {
        let (hash, rest) = plain.split_at_checked(32).ok_or("cookie shorter than its domain hash")?;
        if hash != Sha256::digest(host_key.as_bytes()).as_slice() {
            return Err("cookie domain hash does not match".to_owned());
        }
        rest.to_vec()
    } else {
        plain
    };
    String::from_utf8(plain).map_err(|_| "cookie value is not UTF-8".to_owned())
}

/// Chromium time (microseconds since 1601-01-01 UTC) to Unix seconds.
pub fn chromium_time_to_unix(micros: i64) -> f64 {
    (micros as f64) / 1_000_000.0 - WINDOWS_TO_UNIX_SECONDS as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use codebot_os::safe_storage::{Platform, test_keys};

    fn make(path: &Path, version: i64, keys: &OsCryptKeys) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE meta(key LONGVARCHAR NOT NULL UNIQUE PRIMARY KEY, value LONGVARCHAR);
             CREATE TABLE cookies(creation_utc INTEGER, host_key TEXT, top_frame_site_key TEXT, name TEXT, value TEXT,
               encrypted_value BLOB, path TEXT, expires_utc INTEGER, is_secure INTEGER, is_httponly INTEGER,
               last_access_utc INTEGER, has_expires INTEGER, is_persistent INTEGER, priority INTEGER, samesite INTEGER,
               source_scheme INTEGER, source_port INTEGER, last_update_utc INTEGER, source_type INTEGER,
               has_cross_site_ancestor INTEGER);",
        )
        .unwrap();
        conn.execute("INSERT INTO meta VALUES ('version', ?1)", [version.to_string()]).unwrap();
        let seal = |host: &str, value: &str| {
            let mut plain = if version >= DOMAIN_HASH_VERSION { Sha256::digest(host.as_bytes()).to_vec() } else { Vec::new() };
            plain.extend_from_slice(value.as_bytes());
            keys.encrypt(&plain).unwrap()
        };
        let expires = (4_102_444_800 + WINDOWS_TO_UNIX_SECONDS) * 1_000_000;
        let insert = "INSERT INTO cookies VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, 1, ?10, 1, ?11, 2, 443, 1, 0, 0)";
        conn.execute(insert, rusqlite::params![".example.test", "", "sid", "", seal(".example.test", "abc"), "/", expires, 1, 1, 1, 1]).unwrap();
        conn.execute(insert, rusqlite::params!["plain.test", "", "p", "plain-value", Vec::<u8>::new(), "/x", 0, 0, 0, 0, -1]).unwrap();
        conn.execute(insert, rusqlite::params!["chips.test", "https://top.test", "c", "", seal("other.test", "bad hash"), "/", expires, 1, 0, 1, 0]).unwrap();
    }

    #[test]
    fn opens_cookies_and_checks_the_domain_hash() {
        let dir = tempfile::tempdir().unwrap();
        let keys = test_keys(Platform::Mac, "mock_password");
        let db = dir.path().join("Cookies");
        make(&db, 24, &keys);
        let read = read(&db, &dir.path().join("scratch"), Some(&keys)).unwrap();
        assert_eq!(read.rows, 3);
        assert_eq!(read.cookies.len(), 2);
        assert_eq!(read.failed, vec![("cookie domain hash does not match".to_owned(), 1)]);
        let sid = &read.cookies[0];
        assert_eq!((sid.name.as_str(), sid.value.as_str(), sid.domain.as_str()), ("sid", "abc", ".example.test"));
        assert!(sid.secure && sid.http_only);
        assert_eq!(sid.same_site, Some("Lax"));
        assert_eq!(sid.expires, Some(4_102_444_800.0));
        assert_eq!(sid.source_scheme, "Secure");
        let plain = &read.cookies[1];
        assert_eq!(plain.value, "plain-value");
        assert_eq!(plain.expires, None);
        assert_eq!(plain.same_site, None);
        assert!(!dir.path().join("scratch").exists());
        let text = format!("{read:?} {sid:?} {plain:?} {:?}", read.cookies);
        assert!(!text.contains("abc") && !text.contains("plain-value"), "{text}");
        assert!(text.contains("<3 bytes>") && text.contains("sid"), "{text}");
    }

    #[test]
    fn older_databases_have_no_domain_hash_and_no_key_reads_plain_values_only() {
        let dir = tempfile::tempdir().unwrap();
        let keys = test_keys(Platform::Linux, "pw");
        let db = dir.path().join("Cookies");
        make(&db, 23, &keys);
        let read_with = read(&db, &dir.path().join("s"), Some(&keys)).unwrap();
        assert_eq!(read_with.cookies.len(), 3);
        let read_without = read(&db, &dir.path().join("s"), None).unwrap();
        assert_eq!(read_without.cookies.len(), 1);
        assert_eq!(read_without.failed, vec![("no key to open encrypted cookies".to_owned(), 2)]);
    }
}
