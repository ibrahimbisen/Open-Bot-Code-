//! The encrypted store of one linked device: the Rust side of `packages/whatsapp/src/auth-store.ts`.
//!
//! Same SQLite file, schema (version 1) and sealing: every value is AES-256-GCM with a 12-byte random IV in
//! front and the 16-byte tag at the end, and the AAD names the row (`creds`, `keys:<type>:<id>`,
//! `outbound:<id>`, `inbox:<key>`, `post:<id>`, `meta:<name>`). The key (32 bytes) is the connection's
//! `whatsappStoreKey` secret. A store written by the TypeScript connector opens here and the other way round.
use crate::creds::Creds;
use crate::crypto::{aes_gcm_decrypt, aes_gcm_encrypt, random_bytes};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

const SCHEMA_VERSION: i64 = 1;
const KEY_BYTES: usize = 32;
const IV_BYTES: usize = 12;
const TAG_BYTES: usize = 16;
const OUTBOUND_TTL_MS: i64 = 24 * 60 * 60 * 1000;
const INBOX_TTL_MS: i64 = 30 * 60 * 1000;
const POSTS_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// `WhatsAppStoreLocked`: another process has the file open.
    #[error("the WhatsApp store is open in another process")]
    Locked,
    /// `WhatsAppStoreUnreadable`: wrong key, damaged data or a newer schema.
    #[error("the WhatsApp store cannot be read")]
    Unreadable,
    #[error("WhatsApp store: {0}")]
    Sql(String),
    #[error("WhatsApp store: {0}")]
    Io(String),
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        let text = error.to_string();
        if text.contains("database is locked") || text.contains("SQLITE_BUSY") {
            StoreError::Locked
        } else {
            StoreError::Sql(text)
        }
    }
}

pub type StoreResult<T> = Result<T, StoreError>;

/// A journaled inbound message (`InboxEntry`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxEntry {
    pub dedup_key: String,
    pub payload: String,
    pub received_at: i64,
}

/// `PostRecord`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostRecord {
    pub chat_jid: String,
    pub thread_key: String,
}

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    })
}

/// One write to the key table: a value, or `None` to delete the row.
pub type KeyWrite = (String, String, Option<Value>);

pub struct DeviceStore {
    db: Mutex<Option<Connection>>,
    key: [u8; KEY_BYTES],
    now: Clock,
    creds: Mutex<Creds>,
}

impl std::fmt::Debug for DeviceStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceStore").finish_non_exhaustive()
    }
}

/// A new random store key (`newStoreKey`).
pub fn new_store_key() -> [u8; KEY_BYTES] {
    random_bytes::<KEY_BYTES>()
}

impl DeviceStore {
    /// `WhatsAppAuthStore.open`: creates the file (mode 0600) and fresh credentials when there are none.
    pub fn open(path: &Path, key: &[u8], now: Clock) -> StoreResult<Self> {
        let key: [u8; KEY_BYTES] = key.try_into().map_err(|_| StoreError::Unreadable)?;
        if let Some(parent) = path.parent() {
            create_private_dir(parent).map_err(|e| StoreError::Io(e.to_string()))?;
        }
        let db = Connection::open(path)?;
        let setup = (|| -> rusqlite::Result<()> {
            db.execute_batch("PRAGMA busy_timeout = 0")?;
            db.query_row("PRAGMA locking_mode = EXCLUSIVE", [], |_| Ok(()))?;
            db.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
            db.execute_batch("PRAGMA synchronous = FULL")?;
            db.execute_batch("BEGIN IMMEDIATE; COMMIT;")?;
            Ok(())
        })();
        if let Err(error) = setup {
            return Err(error.into());
        }
        restrict_file(path);
        migrate(&db)?;
        let store = DeviceStore {
            db: Mutex::new(Some(db)),
            key,
            now,
            creds: Mutex::new(Creds::new()),
        };
        match store.read_creds()? {
            Some(saved) => *store.lock_creds() = saved,
            None => store.save_creds()?,
        }
        Ok(store)
    }

    fn lock_creds(&self) -> MutexGuard<'_, Creds> {
        self.creds.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn with_db<T>(&self, work: impl FnOnce(&Connection) -> StoreResult<T>) -> StoreResult<T> {
        let guard = self.db.lock().unwrap_or_else(|e| e.into_inner());
        let db = guard.as_ref().ok_or_else(|| StoreError::Sql("store is closed".into()))?;
        work(db)
    }

    pub fn now(&self) -> i64 {
        (self.now)()
    }

    /// A copy of the credentials.
    pub fn creds(&self) -> Creds {
        self.lock_creds().clone()
    }

    pub fn linked(&self) -> bool {
        self.lock_creds().linked()
    }

    /// Changes the credentials and saves them.
    pub fn update_creds<T>(&self, change: impl FnOnce(&mut Creds) -> T) -> StoreResult<T> {
        let value = {
            let mut creds = self.lock_creds();
            change(&mut creds)
        };
        self.save_creds()?;
        Ok(value)
    }

    pub fn save_creds(&self) -> StoreResult<()> {
        let text = self.lock_creds().to_json().to_string();
        let sealed = self.seal("creds", text.as_bytes())?;
        self.with_db(|db| {
            db.execute(
                "INSERT INTO creds (id, value) VALUES (1, ?) ON CONFLICT(id) DO UPDATE SET value = excluded.value",
                params![sealed],
            )?;
            Ok(())
        })
    }

    fn read_creds(&self) -> StoreResult<Option<Creds>> {
        let row: Option<Vec<u8>> = self.with_db(|db| {
            Ok(db
                .query_row("SELECT value FROM creds WHERE id = 1", [], |r| r.get(0))
                .optional()?)
        })?;
        let Some(sealed) = row else { return Ok(None) };
        let text = self.open_text("creds", &sealed)?;
        let value: Value = serde_json::from_str(&text).map_err(|_| StoreError::Unreadable)?;
        Creds::from_json(&value).map(Some).ok_or(StoreError::Unreadable)
    }

    /// Reads key rows (`keys.get(type, ids)`); missing ids are left out.
    pub fn get_keys(&self, kind: &str, ids: &[String]) -> StoreResult<Vec<(String, Value)>> {
        let rows: Vec<(String, Vec<u8>)> = self.with_db(|db| {
            let mut select = db.prepare_cached("SELECT value FROM keys WHERE type = ? AND id = ?")?;
            let mut out = Vec::new();
            for id in ids {
                let row: Option<Vec<u8>> = select
                    .query_row(params![kind, id], |r| r.get(0))
                    .optional()?;
                if let Some(row) = row {
                    out.push((id.clone(), row));
                }
            }
            Ok(out)
        })?;
        rows.into_iter()
            .map(|(id, sealed)| {
                let text = self.open_text(&format!("keys:{kind}:{id}"), &sealed)?;
                let value = serde_json::from_str(&text).map_err(|_| StoreError::Unreadable)?;
                Ok((id, value))
            })
            .collect()
    }

    pub fn get_key(&self, kind: &str, id: &str) -> StoreResult<Option<Value>> {
        Ok(self
            .get_keys(kind, &[id.to_string()])?
            .into_iter()
            .next()
            .map(|(_, v)| v))
    }

    /// Writes key rows in one transaction (`keys.set`).
    pub fn set_keys(&self, writes: Vec<KeyWrite>) -> StoreResult<()> {
        let mut sealed = Vec::with_capacity(writes.len());
        for (kind, id, value) in writes {
            let value = match value {
                Some(value) => Some(self.seal(&format!("keys:{kind}:{id}"), value.to_string().as_bytes())?),
                None => None,
            };
            sealed.push((kind, id, value));
        }
        self.with_db(|db| {
            let tx = db.unchecked_transaction()?;
            {
                let mut upsert = tx.prepare_cached(
                    "INSERT INTO keys (type, id, value) VALUES (?, ?, ?) ON CONFLICT(type, id) DO UPDATE SET value = excluded.value",
                )?;
                let mut remove = tx.prepare_cached("DELETE FROM keys WHERE type = ? AND id = ?")?;
                for (kind, id, value) in &sealed {
                    match value {
                        Some(value) => {
                            upsert.execute(params![kind, id, value])?;
                        }
                        None => {
                            remove.execute(params![kind, id])?;
                        }
                    }
                }
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub fn clear_keys(&self) -> StoreResult<()> {
        self.with_db(|db| {
            db.execute("DELETE FROM keys", [])?;
            Ok(())
        })
    }

    /// Saves a sent message (encoded `proto.Message`) for retries and echo checks.
    pub fn put_outbound(&self, message_id: &str, message: &[u8]) -> StoreResult<()> {
        let sealed = self.seal(&format!("outbound:{message_id}"), message)?;
        let now = self.now();
        self.with_db(|db| {
            db.execute(
                "INSERT INTO outbound (id, value, sent_at) VALUES (?, ?, ?) ON CONFLICT(id) DO UPDATE SET value = excluded.value",
                params![message_id, sealed, now],
            )?;
            Ok(())
        })
    }

    pub fn has_outbound(&self, message_id: &str) -> StoreResult<bool> {
        self.with_db(|db| {
            Ok(db
                .query_row("SELECT 1 FROM outbound WHERE id = ?", params![message_id], |_| Ok(()))
                .optional()?
                .is_some())
        })
    }

    pub fn get_outbound(&self, message_id: &str) -> StoreResult<Option<Vec<u8>>> {
        let row: Option<Vec<u8>> = self.with_db(|db| {
            Ok(db
                .query_row("SELECT value FROM outbound WHERE id = ?", params![message_id], |r| r.get(0))
                .optional()?)
        })?;
        row.map(|sealed| self.open_bytes(&format!("outbound:{message_id}"), &sealed))
            .transpose()
    }

    /// Journals an inbound message; false when it is there already.
    pub fn journal(&self, entry: &InboxEntry) -> StoreResult<bool> {
        let sealed = self.seal(&format!("inbox:{}", entry.dedup_key), entry.payload.as_bytes())?;
        self.with_db(|db| {
            let changed = db.execute(
                "INSERT OR IGNORE INTO inbox (dedup_key, value, received_at, handled) VALUES (?, ?, ?, 0)",
                params![entry.dedup_key, sealed, entry.received_at],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn mark_handled(&self, dedup_key: &str) -> StoreResult<()> {
        self.with_db(|db| {
            db.execute("UPDATE inbox SET handled = 1 WHERE dedup_key = ?", params![dedup_key])?;
            Ok(())
        })
    }

    pub fn unhandled(&self) -> StoreResult<Vec<InboxEntry>> {
        let since = self.now() - INBOX_TTL_MS;
        let rows: Vec<(String, Vec<u8>, i64)> = self.with_db(|db| {
            let mut select = db.prepare(
                "SELECT dedup_key, value, received_at FROM inbox WHERE handled = 0 AND received_at >= ? ORDER BY received_at",
            )?;
            let rows = select
                .query_map(params![since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })?;
        rows.into_iter()
            .map(|(dedup_key, sealed, received_at)| {
                Ok(InboxEntry {
                    payload: self.open_text(&format!("inbox:{dedup_key}"), &sealed)?,
                    dedup_key,
                    received_at,
                })
            })
            .collect()
    }

    pub fn put_post(&self, message_id: &str, record: &PostRecord) -> StoreResult<()> {
        let text = serde_json::to_string(record).map_err(|e| StoreError::Sql(e.to_string()))?;
        let sealed = self.seal(&format!("post:{message_id}"), text.as_bytes())?;
        let now = self.now();
        self.with_db(|db| {
            db.execute(
                "INSERT INTO posts (message_id, value, created_at) VALUES (?, ?, ?) ON CONFLICT(message_id) DO NOTHING",
                params![message_id, sealed, now],
            )?;
            Ok(())
        })
    }

    pub fn get_post(&self, message_id: &str) -> StoreResult<Option<PostRecord>> {
        let row: Option<Vec<u8>> = self.with_db(|db| {
            Ok(db
                .query_row("SELECT value FROM posts WHERE message_id = ?", params![message_id], |r| r.get(0))
                .optional()?)
        })?;
        let Some(sealed) = row else { return Ok(None) };
        let text = self.open_text(&format!("post:{message_id}"), &sealed)?;
        Ok(serde_json::from_str(&text).ok())
    }

    pub fn get_meta(&self, name: &str) -> StoreResult<Option<String>> {
        let row: Option<Vec<u8>> = self.with_db(|db| {
            Ok(db
                .query_row("SELECT value FROM meta WHERE name = ?", params![name], |r| r.get(0))
                .optional()?)
        })?;
        row.map(|sealed| self.open_text(&format!("meta:{name}"), &sealed))
            .transpose()
    }

    pub fn set_meta(&self, name: &str, value: &str) -> StoreResult<()> {
        let sealed = self.seal(&format!("meta:{name}"), value.as_bytes())?;
        self.with_db(|db| {
            db.execute(
                "INSERT INTO meta (name, value) VALUES (?, ?) ON CONFLICT(name) DO UPDATE SET value = excluded.value",
                params![name, sealed],
            )?;
            Ok(())
        })
    }

    pub fn prune(&self) -> StoreResult<()> {
        let now = self.now();
        self.with_db(|db| {
            let tx = db.unchecked_transaction()?;
            tx.execute("DELETE FROM outbound WHERE sent_at < ?", params![now - OUTBOUND_TTL_MS])?;
            tx.execute("DELETE FROM inbox WHERE received_at < ?", params![now - INBOX_TTL_MS])?;
            tx.execute("DELETE FROM posts WHERE created_at < ?", params![now - POSTS_TTL_MS])?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn close(&self) {
        let mut guard = self.db.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(db) = guard.take() {
            let _ = db.close();
        }
    }

    fn seal(&self, aad: &str, plain: &[u8]) -> StoreResult<Vec<u8>> {
        let iv = random_bytes::<IV_BYTES>();
        let sealed = aes_gcm_encrypt(&self.key, &iv, plain, aad.as_bytes())
            .map_err(|_| StoreError::Unreadable)?;
        let mut out = iv.to_vec();
        out.extend(sealed);
        Ok(out)
    }

    fn open_bytes(&self, aad: &str, sealed: &[u8]) -> StoreResult<Vec<u8>> {
        if sealed.len() < IV_BYTES + TAG_BYTES {
            return Err(StoreError::Unreadable);
        }
        aes_gcm_decrypt(&self.key, &sealed[..IV_BYTES], &sealed[IV_BYTES..], aad.as_bytes())
            .map_err(|_| StoreError::Unreadable)
    }

    fn open_text(&self, aad: &str, sealed: &[u8]) -> StoreResult<String> {
        String::from_utf8(self.open_bytes(aad, sealed)?).map_err(|_| StoreError::Unreadable)
    }
}

impl Drop for DeviceStore {
    fn drop(&mut self) {
        self.close();
    }
}

fn migrate(db: &Connection) -> StoreResult<()> {
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == SCHEMA_VERSION {
        return Ok(());
    }
    if version > SCHEMA_VERSION {
        return Err(StoreError::Unreadable);
    }
    db.execute_batch(
        "BEGIN;
        CREATE TABLE IF NOT EXISTS creds (id INTEGER PRIMARY KEY CHECK (id = 1), value BLOB NOT NULL);
        CREATE TABLE IF NOT EXISTS keys (type TEXT NOT NULL, id TEXT NOT NULL, value BLOB NOT NULL,
          PRIMARY KEY (type, id)) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS outbound (id TEXT PRIMARY KEY, value BLOB NOT NULL, sent_at INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS outbound_sent ON outbound (sent_at);
        CREATE TABLE IF NOT EXISTS inbox (dedup_key TEXT PRIMARY KEY, value BLOB NOT NULL,
          received_at INTEGER NOT NULL, handled INTEGER NOT NULL CHECK (handled IN (0, 1)));
        CREATE INDEX IF NOT EXISTS inbox_received ON inbox (received_at);
        CREATE TABLE IF NOT EXISTS posts (message_id TEXT PRIMARY KEY, value BLOB NOT NULL, created_at INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS posts_created ON posts (created_at);
        CREATE TABLE IF NOT EXISTS meta (name TEXT PRIMARY KEY, value BLOB NOT NULL);
        PRAGMA user_version = 1;
        COMMIT;",
    )
    .map_err(|e| {
        let _ = db.execute_batch("ROLLBACK");
        StoreError::from(e)
    })
}

#[cfg(unix)]
fn restrict_file(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict_file(_path: &Path) {}

/// `mkdirSync(dir, { recursive: true, mode: 0o700 })`: new folders are private, existing ones are kept.
#[cfg(unix)]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path)
}

#[cfg(not(unix))]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)
}
