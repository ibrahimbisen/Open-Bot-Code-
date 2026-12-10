//! Cookies the agents' browser carries over or keeps (values stay in memory; nothing here logs or writes one).
//!
//! 1. The one-time import of the Electron in-app browser's cookies (its sign-ins; decision D6, request of MIGRATE in
//!    `p4-browser.md`): when the browser first starts for a profile, the cookies of the matching Electron partition
//!    (`<userData>/Partitions/<name>`, read by `codebot_migrate`, opened with the Electron app's key) are set with
//!    `Storage.setCookies`. A cookie the profile already has (same name, domain, path and partition) is left as it is,
//!    so a newer sign-in made in this browser is never replaced. A marker file in the profile (counts only) records
//!    that the import ran; later starts skip it. The Electron partitions are only read.
//! 2. Session cookies across an idle close: Chrome drops session cookies when it closes, and the host closes an idle
//!    browser (`browserIdleCloseMs`), which would sign agents out of sites that use them (the Electron browser keeps
//!    them until the app quits). The host reads them before an idle close and sets them again in the next browser.
use std::path::{Path, PathBuf};

use codebot_migrate::browser_profiles::{PARTITIONS_DIR, SHARED_PARTITION};
use codebot_migrate::chromium::cookies::{self, Cookie, CookieRead};
use codebot_os::safe_storage::OsCryptKeys;
use serde_json::{Value, json};

use crate::Res;
use crate::tab::Browser;

/// The marker file in the profile folder: the import ran for this profile.
pub const MARKER: &str = "codebot-electron-cookies.json";
/// Scratch folder in the profile for the copy of the Electron cookie database (removed after reading).
const SCRATCH: &str = "codebot-electron-cookies.tmp";
/// `codebot_migrate::chromium::cookies` text for an encrypted cookie read without a key (checked by a test).
pub const NO_KEY: &str = "no key to open encrypted cookies";
/// Cookies per `Storage.setCookies` call.
const CHUNK: usize = 100;

/// What one import did (counts only; written to the marker and the host's log line).
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    /// Rows in the Electron cookie database.
    pub found: u32,
    /// Set in this browser (counted from the browser's cookie list afterwards).
    pub set: u32,
    /// Already in this browser (left as they are).
    pub kept: u32,
    /// Expired or not valid (not sent).
    pub skipped: u32,
    /// Sent but not taken by the browser.
    pub refused: u32,
    /// Could not be opened (no key, wrong key, damaged value).
    pub not_opened: u32,
}

/// The Electron partition whose cookies a profile gets: a session profile has the partition's own name
/// (`codebot-browser-profile-<id>`, `codebot-browser-agent-<key>`); any other profile gets the shared in-app browser.
pub fn partition_for(session_partition: Option<&str>) -> &str {
    session_partition.unwrap_or(SHARED_PARTITION)
}

/// True when the import already ran for this profile.
pub fn done(profile: &Path) -> bool {
    profile.join(MARKER).is_file()
}

/// The cookies of `partition` under the Electron data folder `user_data`. None: the partition or its cookie database
/// does not exist (nothing to import). Plain cookies are read without a key; `load_keys` runs only when the database
/// holds encrypted cookies (the key store may ask the person, once). Blocking.
pub fn read_partition(
    user_data: &Path,
    partition: &str,
    profile: &Path,
    load_keys: impl FnOnce() -> Option<OsCryptKeys>,
) -> Result<Option<CookieRead>, String> {
    if partition.is_empty() || partition.contains(['/', '\\']) || partition == "." || partition == ".." {
        return Err("bad partition name".to_owned());
    }
    let folder = user_data.join(PARTITIONS_DIR).join(partition);
    // Never read the profile this browser itself uses (a profiles root inside `Partitions`).
    if same_path(&folder, profile) {
        return Ok(None);
    }
    let Some(db) = cookies::database_path(&folder) else { return Ok(None) };
    let scratch = profile.join(SCRATCH);
    let first = cookies::read(&db, &scratch, None)?;
    if first.failed.iter().any(|(reason, _)| reason == NO_KEY)
        && let Some(keys) = load_keys()
    {
        return cookies::read(&db, &scratch, Some(&keys)).map(Some);
    }
    Ok(Some(first))
}

fn same_path(a: &Path, b: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    real(a) == real(b)
}

/// The system key of the Electron app (`OpenBot Code`), never made here.
pub fn system_keys(user_data: &Path) -> Option<OsCryptKeys> {
    use codebot_os::safe_storage::{Platform, SystemKeys};
    SystemKeys {
        platform: Platform::current(),
        app_name: codebot_migrate::engine::ELECTRON_APP_NAME.to_owned(),
        user_data: user_data.to_path_buf(),
        linux_backend: None,
        create: false,
    }
    .loader()()
    .ok()
}

/// CDP `Network.CookieParam` of an Electron cookie; None when it expired (`now`: Unix seconds) or has no host.
pub fn cookie_param(c: &Cookie, now: f64) -> Option<Value> {
    if c.expires.is_some_and(|at| at <= now) {
        return None;
    }
    let host = c.domain.trim_start_matches('.');
    if host.is_empty() || !c.path.starts_with('/') {
        return None;
    }
    let mut v = json!({
        "name": c.name,
        "value": c.value,
        "path": c.path,
        "secure": c.secure,
        "httpOnly": c.http_only,
        "priority": c.priority,
        "sourceScheme": c.source_scheme,
        "sourcePort": if (1..=65_535).contains(&c.source_port) { c.source_port } else { -1 },
    });
    place(&mut v, &c.domain, c.secure || c.source_scheme == "Secure");
    if let Some(same_site) = c.same_site {
        v["sameSite"] = json!(same_site);
    }
    if let Some(at) = c.expires {
        v["expires"] = json!(at);
    }
    if let Some(top) = &c.partition_key {
        v["partitionKey"] = json!({"topLevelSite": top, "hasCrossSiteAncestor": !same_site(host, top)});
    }
    Some(v)
}

/// A host-only cookie (no leading dot) is set with `url` and no `domain`, a domain cookie with its `domain`.
fn place(v: &mut Value, domain: &str, secure: bool) {
    if domain.starts_with('.') {
        v["domain"] = json!(domain);
    } else {
        v["url"] = json!(format!("{}://{domain}/", if secure { "https" } else { "http" }));
    }
}

/// Whether the cookie's host belongs to the partition's top-level site (`https://example.com`): the Electron
/// database does not keep the cross-site ancestor bit, and a partitioned cookie of another site was set in a
/// cross-site frame.
fn same_site(host: &str, top_level_site: &str) -> bool {
    let top = top_level_site.split_once("://").map_or(top_level_site, |(_, rest)| rest);
    let top = top.split([':', '/']).next().unwrap_or(top);
    host == top || host.ends_with(&format!(".{top}"))
}

/// The identity of a cookie in Chrome's store: name, domain, path, partition site.
fn identity(v: &Value) -> (String, String, String, String) {
    let text = |x: &Value| x.as_str().unwrap_or("").to_owned();
    let domain = match v["domain"].as_str() {
        Some(d) if !d.is_empty() => d.to_owned(),
        // A param with `url`: the host of the address.
        _ => url::Url::parse(v["url"].as_str().unwrap_or("")).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default(),
    };
    let partition = match &v["partitionKey"] {
        Value::String(s) => s.clone(),
        key => text(&key["topLevelSite"]),
    };
    (text(&v["name"]), domain, text(&v["path"]), partition)
}

async fn browser_cookies(b: &Browser) -> Res<Vec<Value>> {
    let v = b.cdp().send("Storage.getCookies", json!({}), None).await?;
    Ok(v["cookies"].as_array().cloned().unwrap_or_default())
}

/// Sets `params` in the browser's default context; a cookie the browser already has is left as it is. Returns (set,
/// kept, refused).
pub async fn set_missing(b: &Browser, params: Vec<Value>) -> Res<(u32, u32, u32)> {
    use std::collections::HashSet;
    let before: HashSet<_> = browser_cookies(b).await?.iter().map(identity).collect();
    let (todo, kept): (Vec<Value>, Vec<Value>) = params.into_iter().partition(|p| !before.contains(&identity(p)));
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    if todo.is_empty() {
        return Ok((0, count(kept.len()), 0));
    }
    for chunk in todo.chunks(CHUNK) {
        if b.cdp().send("Storage.setCookies", json!({"cookies": chunk}), None).await.is_err() {
            // One cookie Chrome refuses fails the whole call: the others one by one.
            for one in chunk {
                let _ = b.cdp().send("Storage.setCookies", json!({"cookies": [one]}), None).await;
            }
        }
    }
    let after: HashSet<_> = browser_cookies(b).await?.iter().map(identity).collect();
    let set = todo.iter().filter(|p| after.contains(&identity(p))).count();
    Ok((count(set), count(kept.len()), count(todo.len() - set)))
}

/// The import into a running browser: reads (blocking, on its own thread), sets what is missing, writes the marker.
/// Errors leave no marker (the next start tries again); a partition without cookies is recorded as done.
pub async fn import(b: &Browser, user_data: PathBuf, partition: String, profile: PathBuf) -> Res<Counts> {
    let (folder, read_profile) = (user_data.clone(), profile.clone());
    let read = tokio::task::spawn_blocking(move || read_partition(&folder, &partition, &read_profile, || system_keys(&folder))).await??;
    let mut counts = Counts::default();
    if let Some(read) = read {
        counts.found = read.rows;
        counts.not_opened = read.failed.iter().map(|(_, n)| n).sum();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
        let params: Vec<Value> = read.cookies.iter().filter_map(|c| cookie_param(c, now)).collect();
        counts.skipped = u32::try_from(read.cookies.len() - params.len()).unwrap_or(u32::MAX);
        (counts.set, counts.kept, counts.refused) = set_missing(b, params).await?;
    }
    write_marker(&profile, &counts)?;
    Ok(counts)
}

/// The marker of a profile whose data the person cleared (`clearTabSession`): the Electron cookies of its partition are
/// not imported into it again.
pub fn mark_cleared(profile: &Path) -> Res<()> {
    std::fs::create_dir_all(profile)?;
    write_marker(profile, &Counts::default())
}

/// Written atomically (temporary file, then rename): a crash leaves either no marker or a whole one.
fn write_marker(profile: &Path, counts: &Counts) -> Res<()> {
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let text = serde_json::to_string(&json!({"version": 1, "at": at, "cookies": counts}))?;
    let part = profile.join(format!("{MARKER}.part"));
    std::fs::write(&part, format!("{text}\n"))?;
    std::fs::rename(&part, profile.join(MARKER))?;
    Ok(())
}

/// The session cookies (no expiry) of the browser, as params to set them again in the next browser.
pub async fn session_cookies(b: &Browser) -> Res<Vec<Value>> {
    Ok(browser_cookies(b).await?.iter().filter(|c| c["session"] == json!(true)).filter_map(param_of_browser_cookie).collect())
}

/// CDP `Network.CookieParam` of a CDP `Network.Cookie` (a session cookie: no `expires`).
fn param_of_browser_cookie(c: &Value) -> Option<Value> {
    let domain = c["domain"].as_str().filter(|d| !d.trim_start_matches('.').is_empty())?;
    let mut v = json!({
        "name": c["name"],
        "value": c["value"],
        "path": c["path"],
        "secure": c["secure"],
        "httpOnly": c["httpOnly"],
    });
    for key in ["sameSite", "priority", "sourceScheme", "sourcePort", "partitionKey"] {
        if !c[key].is_null() {
            v[key] = c[key].clone();
        }
    }
    place(&mut v, domain, c["secure"] == json!(true));
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(domain: &str) -> Cookie {
        Cookie {
            name: "sid".into(),
            value: "v".into(),
            host_only: !domain.starts_with('.'),
            domain: domain.into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            same_site: Some("Lax"),
            expires: Some(4_102_444_800.0),
            priority: "Medium",
            source_scheme: "Secure",
            source_port: 443,
            partition_key: None,
        }
    }

    #[test]
    fn host_only_cookies_get_a_url_and_domain_cookies_their_domain() {
        let host = cookie_param(&cookie("example.test"), 0.0).unwrap();
        assert_eq!(host["url"], json!("https://example.test/"));
        assert!(host.get("domain").is_none());
        let domain = cookie_param(&cookie(".example.test"), 0.0).unwrap();
        assert_eq!(domain["domain"], json!(".example.test"));
        assert!(domain.get("url").is_none());
        assert_eq!(domain["sameSite"], json!("Lax"));
        assert_eq!(domain["expires"], json!(4_102_444_800.0));
        assert_eq!(identity(&host), identity(&json!({"name": "sid", "domain": "example.test", "path": "/"})));
        assert_eq!(identity(&domain).1, ".example.test");
    }

    #[test]
    fn expired_and_hostless_cookies_are_not_sent_and_odd_values_are_made_valid() {
        assert!(cookie_param(&cookie(".example.test"), 4_102_444_800.0).is_none());
        assert!(cookie_param(&cookie("."), 0.0).is_none());
        let mut plain = cookie("plain.test");
        (plain.secure, plain.source_scheme, plain.source_port, plain.same_site, plain.expires) = (false, "Unset", 0, None, None);
        let v = cookie_param(&plain, 0.0).unwrap();
        assert_eq!(v["url"], json!("http://plain.test/"));
        assert_eq!(v["sourcePort"], json!(-1));
        assert!(v.get("sameSite").is_none() && v.get("expires").is_none());
    }

    #[test]
    fn partitioned_cookies_tell_whether_they_came_from_another_site() {
        let mut c = cookie("widget.other.test");
        c.partition_key = Some("https://top.test".into());
        assert_eq!(cookie_param(&c, 0.0).unwrap()["partitionKey"], json!({"topLevelSite": "https://top.test", "hasCrossSiteAncestor": true}));
        c.domain = "www.top.test".into();
        assert_eq!(cookie_param(&c, 0.0).unwrap()["partitionKey"]["hasCrossSiteAncestor"], json!(false));
        assert_eq!(identity(&cookie_param(&c, 0.0).unwrap()).3, "https://top.test");
    }

    #[test]
    fn the_shared_partition_is_the_default_and_bad_names_are_refused() {
        assert_eq!(partition_for(None), "codebot-browser");
        assert_eq!(partition_for(Some("codebot-browser-agent-ab")), "codebot-browser-agent-ab");
        let dir = std::env::temp_dir().join(format!("cb-cookie-names-{}", std::process::id()));
        for bad in ["", "..", ".", "a/b", "a\\b"] {
            assert!(read_partition(&dir, bad, &dir, || None).is_err(), "{bad}");
        }
        // No partitions folder: nothing to import.
        assert!(read_partition(&dir, "codebot-browser", &dir.join("profile"), || None).unwrap().is_none());
    }

    #[test]
    fn a_session_cookie_of_the_browser_becomes_a_param_again() {
        let c = json!({"name": "s", "value": "1", "domain": "app.test", "path": "/", "secure": false, "httpOnly": true,
            "session": true, "sameSite": "Strict", "priority": "Medium", "sourceScheme": "NonSecure", "sourcePort": 80, "size": 2});
        let v = param_of_browser_cookie(&c).unwrap();
        assert_eq!(v["url"], json!("http://app.test/"));
        assert_eq!(v["sameSite"], json!("Strict"));
        assert!(v.get("size").is_none() && v.get("expires").is_none());
    }
}
