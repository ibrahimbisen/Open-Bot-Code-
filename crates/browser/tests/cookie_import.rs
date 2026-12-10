//! Cookies the agents' browser carries over: the in-app browser's cookies (an Electron partition made here, plain
//! values only, so no key store is read) come over once per profile without replacing newer ones, and session cookies
//! survive an idle close. Uses the pinned test Chrome only; the encrypted-cookie read uses test keys, never the system's.
mod common;
use codebot_browser::{cookie_import, host::Host};
use common::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::sync::mpsc::Receiver;

const FAR: i64 = 4_102_444_800; // 2100-01-01
const WINDOWS_TO_UNIX: i64 = 11_644_473_600;

/// A Chromium cookie database (version 24) at `<user_data>/Partitions/<partition>/Network/Cookies`.
fn electron_partition(user_data: &Path, partition: &str) -> rusqlite::Connection {
    let dir = user_data.join("Partitions").join(partition).join("Network");
    std::fs::create_dir_all(&dir).unwrap();
    let conn = rusqlite::Connection::open(dir.join("Cookies")).unwrap();
    conn.execute_batch(
        "CREATE TABLE meta(key LONGVARCHAR NOT NULL UNIQUE PRIMARY KEY, value LONGVARCHAR);
         INSERT INTO meta VALUES ('version', '24');
         CREATE TABLE cookies(creation_utc INTEGER, host_key TEXT, top_frame_site_key TEXT, name TEXT, value TEXT,
           encrypted_value BLOB, path TEXT, expires_utc INTEGER, is_secure INTEGER, is_httponly INTEGER,
           last_access_utc INTEGER, has_expires INTEGER, is_persistent INTEGER, priority INTEGER, samesite INTEGER,
           source_scheme INTEGER, source_port INTEGER, last_update_utc INTEGER, source_type INTEGER,
           has_cross_site_ancestor INTEGER);",
    )
    .unwrap();
    conn
}

/// One cookie row; `expires` in Unix seconds (0: a session cookie), `sealed` an encrypted value instead of `value`.
fn add(conn: &rusqlite::Connection, host: &str, name: &str, value: &str, sealed: Vec<u8>, expires: i64, http_only: bool) {
    let chromium = if expires == 0 { 0 } else { (expires + WINDOWS_TO_UNIX) * 1_000_000 };
    conn.execute(
        "INSERT INTO cookies VALUES (1, ?1, '', ?2, ?3, ?4, '/', ?5, 0, ?6, 1, ?7, ?7, 1, 1, 1, 80, 1, 0, 0)",
        rusqlite::params![host, name, value, sealed, chromium, i64::from(http_only), i64::from(expires != 0)],
    )
    .unwrap();
}

fn host_with(root: &Path, extra: Value) -> (Arc<Host>, Receiver<Value>, Value) {
    let (tx, rx) = tokio::sync::mpsc::channel(512);
    let mut p = json!({"profile": root.join("profile"), "chromeRoot": chrome_root(), "lazy": true});
    for (k, v) in extra.as_object().cloned().unwrap_or_default() {
        p[k] = v;
    }
    (Host::new(tx), rx, p)
}

/// `document.cookie` of a page of the test server in a new tab.
async fn page_cookies(host: &Arc<Host>, url: &str) -> String {
    let tab = host.handle("openTab", json!({"url": "about:blank"})).await.unwrap();
    host.handle("navigate", json!({"tabId": tab["tabId"], "url": url, "waitUntil": "load"})).await.unwrap();
    let v = host.handle("eval", json!({"tabId": tab["tabId"], "expression": "document.cookie"})).await.unwrap();
    host.handle("closeTab", json!({"tabId": tab["tabId"]})).await.unwrap();
    v["value"].as_str().unwrap_or("").to_owned()
}

async fn next_event(rx: &mut Receiver<Value>, kind: &str, ms: u64) -> Option<Value> {
    let end = tokio::time::Instant::now() + Duration::from_millis(ms);
    loop {
        match tokio::time::timeout_at(end, rx.recv()).await {
            Ok(Some(v)) if v["payload"]["kind"] == kind => return Some(v["payload"].clone()),
            Ok(Some(_)) => {}
            _ => return None,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_in_app_browser_cookies_come_over_once_and_never_replace_newer_ones() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (port, server) = serve().await;
    let page = format!("http://127.0.0.1:{port}/01-form.html");
    let root = temp_dir("cookie-import");
    let user_data = root.join("electron");

    // The agents' browser already has a sign-in of its own ("keep").
    let (host, _rx, p) = host_with(&root, json!({}));
    host.handle("launch", p).await.unwrap();
    let tab = host.handle("openTab", json!({"url": "about:blank"})).await.unwrap();
    host.handle("navigate", json!({"tabId": tab["tabId"], "url": page, "waitUntil": "load"})).await.unwrap();
    host.handle("eval", json!({"tabId": tab["tabId"], "expression": "document.cookie = 'keep=rust; path=/; max-age=86400'"})).await.unwrap();
    host.handle("close", json!({})).await.unwrap();
    assert!(!root.join("profile").join(cookie_import::MARKER).exists(), "no import without importElectronCookies");

    let conn = electron_partition(&user_data, "codebot-browser");
    add(&conn, "127.0.0.1", "plain", "from-electron", vec![], FAR, false);
    add(&conn, "127.0.0.1", "keep", "electron", vec![], FAR, false);
    add(&conn, "127.0.0.1", "hidden", "h", vec![], FAR, true);
    add(&conn, "127.0.0.1", "sess", "s", vec![], 0, false);
    add(&conn, "127.0.0.1", "old", "o", vec![], 1_000_000_000, false);
    add(&conn, ".example.test", "dom", "d", vec![], FAR, false);
    drop(conn);
    // Another partition (an agent's) is not this profile's.
    let other = electron_partition(&user_data, "codebot-browser-agent-0123456789abcdef0123456789abcdef");
    add(&other, "127.0.0.1", "agent", "a", vec![], FAR, false);
    drop(other);

    let (host, _rx, p) = host_with(&root, json!({"importElectronCookies": user_data}));
    host.handle("launch", p).await.unwrap();
    let seen = page_cookies(&host, &page).await;
    let mut names: Vec<&str> = seen.split("; ").collect();
    names.sort_unstable();
    // `hidden` is HttpOnly (set, not visible to the page); `old` expired; `dom` is for another site; `keep` stays.
    assert_eq!(names, ["keep=rust", "plain=from-electron", "sess=s"], "{seen}");
    let marker: Value = serde_json::from_str(&std::fs::read_to_string(root.join("profile").join(cookie_import::MARKER)).unwrap()).unwrap();
    assert_eq!(marker["cookies"], json!({"found": 6, "set": 4, "kept": 1, "skipped": 1, "refused": 0, "notOpened": 0}), "{marker}");
    let text = std::fs::read_to_string(root.join("profile").join(cookie_import::MARKER)).unwrap();
    assert!(!text.contains("from-electron") && !text.contains("plain"), "counts only: {text}");
    host.handle("close", json!({})).await.unwrap();

    // Once: a cookie the in-app browser got later does not come over, and the persistent ones stayed in the profile.
    let conn = rusqlite::Connection::open(user_data.join("Partitions/codebot-browser/Network/Cookies")).unwrap();
    add(&conn, "127.0.0.1", "later", "l", vec![], FAR, false);
    drop(conn);
    let (host, _rx, p) = host_with(&root, json!({"importElectronCookies": user_data}));
    host.handle("launch", p).await.unwrap();
    let seen = page_cookies(&host, &page).await;
    assert!(seen.contains("plain=from-electron") && seen.contains("keep=rust"), "{seen}");
    assert!(!seen.contains("later=") && !seen.contains("agent="), "{seen}");
    host.handle("close", json!({})).await.unwrap();
    server.abort();
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_cookies_survive_an_idle_close() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (port, server) = serve().await;
    let page = format!("http://127.0.0.1:{port}/01-form.html");
    let root = temp_dir("session-cookies");
    let (host, mut rx, p) = host_with(&root, json!({"browserIdleCloseMs": 1_500}));
    host.handle("launch", p).await.unwrap();
    let tab = host.handle("openTab", json!({"url": "about:blank"})).await.unwrap();
    host.handle("navigate", json!({"tabId": tab["tabId"], "url": page, "waitUntil": "load"})).await.unwrap();
    host.handle("eval", json!({"tabId": tab["tabId"], "expression": "document.cookie = 'signedin=yes; path=/'"})).await.unwrap();
    host.handle("closeTab", json!({"tabId": tab["tabId"]})).await.unwrap();
    assert_eq!(next_event(&mut rx, "exited", 8_000).await.expect("idle close")["reason"], "idle");
    assert!(page_cookies(&host, &page).await.contains("signedin=yes"), "kept over the idle close");
    // `close` ends the session: the next launch starts without it.
    host.handle("close", json!({})).await.unwrap();
    let (host, _rx, p) = host_with(&root, json!({}));
    host.handle("launch", p).await.unwrap();
    assert!(!page_cookies(&host, &page).await.contains("signedin"), "a session cookie ends with the session");
    host.handle("close", json!({})).await.unwrap();
    server.abort();
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn encrypted_cookies_open_with_the_key_and_wait_for_it_without_one() {
    use codebot_os::safe_storage::{Platform, test_keys};
    let root = temp_dir("cookie-keys");
    let user_data = root.join("electron");
    let profile = root.join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    let keys = test_keys(Platform::Mac, "test-password");
    let mut plain = Sha256::digest(b".secure.test").to_vec();
    plain.extend_from_slice(b"sealed-value");
    let conn = electron_partition(&user_data, "codebot-browser");
    add(&conn, ".secure.test", "sid", "", keys.encrypt(&plain).unwrap(), FAR, true);
    add(&conn, "plain.test", "p", "v", vec![], FAR, false);
    drop(conn);
    // Without a key: the plain cookie only, and the reason is the one the import looks for before it asks for the key.
    let read = cookie_import::read_partition(&user_data, "codebot-browser", &profile, || None).unwrap().unwrap();
    assert_eq!(read.cookies.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["p"]);
    assert_eq!(read.failed, vec![(cookie_import::NO_KEY.to_owned(), 1)]);
    // With it: both, and the key is asked for only because a cookie needs it.
    let mut asked = 0;
    let read = cookie_import::read_partition(&user_data, "codebot-browser", &profile, || {
        asked += 1;
        Some(keys.clone())
    })
    .unwrap()
    .unwrap();
    assert_eq!(asked, 1);
    let sid = read.cookies.iter().find(|c| c.name == "sid").unwrap();
    assert_eq!((sid.value.as_str(), sid.domain.as_str(), sid.http_only), ("sealed-value", ".secure.test", true));
    assert!(!profile.join("codebot-electron-cookies.tmp").exists(), "the scratch copy is removed");
    let mut asked = 0;
    let plain_only = electron_partition(&root.join("plain"), "codebot-browser");
    add(&plain_only, "plain.test", "p", "v", vec![], FAR, false);
    drop(plain_only);
    cookie_import::read_partition(&root.join("plain"), "codebot-browser", &profile, || {
        asked += 1;
        None
    })
    .unwrap();
    assert_eq!(asked, 0, "no key store for plain cookies");
    // The profile this browser uses is never read as a partition.
    let inside = user_data.join("Partitions").join("codebot-browser");
    assert!(cookie_import::read_partition(&user_data, "codebot-browser", &inside, || None).unwrap().is_none());
    let _ = std::fs::remove_dir_all(root);
}
