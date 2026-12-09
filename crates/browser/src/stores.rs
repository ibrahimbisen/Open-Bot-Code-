//! Profile and proxy stores (`browser_profiles`, `browser_proxies`, `browser_profile_proxies`).
//!
//! Port of `backend/browser-profiles/browser-profile-store.ts` and `browser-proxy-store.ts`.
//! The tables and their migrations (45, 56) live in the db crate, which has no browser area yet (see the request
//! in status/p4-browser.md). So the stores here talk to the db through a tiny [`DbCall`] trait that has the shape of
//! `MainDb::call(method, &Value) -> Result<Value, EndpointError>`; the future `db:browser.*` methods are named in
//! [`method`]. [`MemoryStores`] implements the same traits in memory with the same ordering and rules as the SQL, for
//! tests and as the executable spec p4-db can check its SQL against.

use crate::profiles::ProxyScheme;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// `AVATAR_HUES` accepted by the `hue` CHECK of migration 45.
pub const AVATAR_HUES: [u16; 10] = [0, 30, 55, 100, 150, 185, 215, 245, 280, 320];

/// Method names a db that serves the browser area must register (flat names: the db dispatcher splits at the first dot).
pub mod method {
    pub const PROFILE_LIST: &str = "db:browser.profileList";
    pub const PROFILE_GET: &str = "db:browser.profileGet";
    pub const PROFILE_CREATE: &str = "db:browser.profileCreate";
    pub const PROFILE_RENAME: &str = "db:browser.profileRename";
    pub const PROFILE_SET_HUE: &str = "db:browser.profileSetHue";
    pub const PROFILE_DELETE: &str = "db:browser.profileDelete";
    pub const PROXY_LIST: &str = "db:browser.proxyList";
    pub const PROXY_GET: &str = "db:browser.proxyGet";
    pub const PROXY_ENSURE_COMPUTER: &str = "db:browser.proxyEnsureComputer";
    pub const PROXY_PASSWORD: &str = "db:browser.proxyPassword";
    pub const PROXY_ASSIGNMENTS: &str = "db:browser.proxyAssignments";
    pub const PROXY_OF_PROFILE: &str = "db:browser.proxyOfProfile";
    pub const PROXY_CREATE: &str = "db:browser.proxyCreate";
    pub const PROXY_UPDATE: &str = "db:browser.proxyUpdate";
    pub const PROXY_DELETE: &str = "db:browser.proxyDelete";
    pub const PROXY_ASSIGN: &str = "db:browser.proxyAssign";
}

#[derive(Clone, Debug, PartialEq)]
pub struct StoreError(pub String);
impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for StoreError {}
pub type StoreRes<T> = Result<T, StoreError>;

fn bad<T>(m: impl Into<String>) -> StoreRes<T> {
    Err(StoreError(m.into()))
}

/// What the db hands us: JSON in, JSON out, a message on failure (the db's `EndpointError` maps to this).
pub trait DbCall: Send + Sync {
    fn call(&self, method: &str, params: &Value) -> Result<Value, String>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProfileRecord {
    pub id: String,
    pub name: String,
    pub hue: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ProxyRecord {
    Address {
        id: String,
        scheme: ProxyScheme,
        host: String,
        port: u16,
        username: Option<String>,
        has_password: bool,
    },
    Computer {
        id: String,
        member_id: String,
    },
}

impl ProxyRecord {
    pub fn id(&self) -> &str {
        match self {
            Self::Address { id, .. } | Self::Computer { id, .. } => id,
        }
    }
}

/// `BrowserProxyRow`: the password is already encrypted by the caller (OS secret storage).
#[derive(Clone, Debug, PartialEq)]
pub struct ProxyRow {
    pub scheme: ProxyScheme,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<Vec<u8>>,
}

pub trait ProfileStore: Send + Sync {
    /// Ordered by name (ASCII case-insensitive), then creation time, then id.
    fn list(&self) -> StoreRes<Vec<ProfileRecord>>;
    fn get(&self, id: &str) -> StoreRes<Option<ProfileRecord>>;
    fn create(&self, name: &str, hue: u16) -> StoreRes<ProfileRecord>;
    fn rename(&self, id: &str, name: &str) -> StoreRes<()>;
    fn set_hue(&self, id: &str, hue: u16) -> StoreRes<()>;
    /// Also drops the proxy assignment of the profile.
    fn delete(&self, id: &str) -> StoreRes<()>;
}

pub trait ProxyStore: Send + Sync {
    /// Ordered by kind, host (ASCII case-insensitive), port, creation time, id.
    fn list(&self) -> StoreRes<Vec<ProxyRecord>>;
    fn get(&self, id: &str) -> StoreRes<Option<ProxyRecord>>;
    /// One computer proxy per member; a second call returns the first.
    fn ensure_computer(&self, member_id: &str) -> StoreRes<ProxyRecord>;
    fn password(&self, id: &str) -> StoreRes<Option<Vec<u8>>>;
    /// profile id -> proxy id
    fn assignments(&self) -> StoreRes<HashMap<String, String>>;
    fn proxy_of_profile(&self, profile_id: &str) -> StoreRes<Option<String>>;
    fn create(&self, row: &ProxyRow) -> StoreRes<String>;
    /// Address proxies only (a computer proxy is not changed).
    fn update(&self, id: &str, row: &ProxyRow) -> StoreRes<()>;
    /// Also drops the assignments of the proxy.
    fn delete(&self, id: &str) -> StoreRes<()>;
    fn assign(&self, profile_id: &str, proxy_id: Option<&str>) -> StoreRes<()>;
}

fn new_id() -> String {
    use rand::RngCore;
    let mut b = [0u8; 16];
    rand::rng().fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn now_iso() -> String {
    // Same text shape as `new Date().toISOString()`; only used for ordering and display.
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = d.as_secs() as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil-from-days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60,
        d.subsec_millis()
    )
}

/// SQLite `COLLATE NOCASE`: folds ASCII letters only.
fn nocase(s: &str) -> String {
    s.to_ascii_lowercase()
}

// ---------------------------------------------------------------- in memory

#[derive(Clone)]
struct ProfileRow {
    rec: ProfileRecord,
    created_at: String,
}
#[derive(Clone)]
struct ProxyStored {
    id: String,
    kind_computer: bool,
    scheme: Option<ProxyScheme>,
    host: Option<String>,
    port: Option<u16>,
    username: Option<String>,
    password: Option<Vec<u8>>,
    member_id: Option<String>,
    created_at: String,
}

#[derive(Default)]
struct Inner {
    profiles: Vec<ProfileRow>,
    proxies: Vec<ProxyStored>,
    assigned: HashMap<String, String>,
}

/// In-memory stores with the semantics of the SQL (CHECK rules, cascades, ordering). Cloning shares the data.
#[derive(Clone, Default)]
pub struct MemoryStores(Arc<Mutex<Inner>>);

impl MemoryStores {
    pub fn new() -> Self {
        Self::default()
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn check_hue(hue: u16) -> StoreRes<()> {
    if AVATAR_HUES.contains(&hue) {
        Ok(())
    } else {
        bad("Invalid browser profile hue.")
    }
}

impl ProfileStore for MemoryStores {
    fn list(&self) -> StoreRes<Vec<ProfileRecord>> {
        let g = self.lock();
        let mut rows = g.profiles.clone();
        rows.sort_by(|a, b| {
            nocase(&a.rec.name)
                .cmp(&nocase(&b.rec.name))
                .then(a.created_at.cmp(&b.created_at))
                .then(a.rec.id.cmp(&b.rec.id))
        });
        Ok(rows.into_iter().map(|r| r.rec).collect())
    }
    fn get(&self, id: &str) -> StoreRes<Option<ProfileRecord>> {
        Ok(self.lock().profiles.iter().find(|p| p.rec.id == id).map(|p| p.rec.clone()))
    }
    fn create(&self, name: &str, hue: u16) -> StoreRes<ProfileRecord> {
        check_hue(hue)?;
        let mut g = self.lock();
        let rec = ProfileRecord { id: new_id(), name: name.into(), hue };
        g.profiles.push(ProfileRow { rec: rec.clone(), created_at: now_iso() });
        Ok(rec)
    }
    fn rename(&self, id: &str, name: &str) -> StoreRes<()> {
        if let Some(p) = self.lock().profiles.iter_mut().find(|p| p.rec.id == id) {
            p.rec.name = name.into();
        }
        Ok(())
    }
    fn set_hue(&self, id: &str, hue: u16) -> StoreRes<()> {
        check_hue(hue)?;
        if let Some(p) = self.lock().profiles.iter_mut().find(|p| p.rec.id == id) {
            p.rec.hue = hue;
        }
        Ok(())
    }
    fn delete(&self, id: &str) -> StoreRes<()> {
        let mut g = self.lock();
        g.profiles.retain(|p| p.rec.id != id);
        g.assigned.remove(id);
        Ok(())
    }
}

fn proxy_record(p: &ProxyStored) -> ProxyRecord {
    if p.kind_computer {
        ProxyRecord::Computer { id: p.id.clone(), member_id: p.member_id.clone().unwrap_or_default() }
    } else {
        ProxyRecord::Address {
            id: p.id.clone(),
            scheme: p.scheme.unwrap_or(ProxyScheme::Socks5),
            host: p.host.clone().unwrap_or_default(),
            port: p.port.unwrap_or(0),
            username: p.username.clone(),
            has_password: p.password.is_some(),
        }
    }
}

fn check_row(row: &ProxyRow) -> StoreRes<()> {
    if row.host.is_empty() || row.host.chars().count() > 255 {
        return bad("Invalid proxy host.");
    }
    if row.port == 0 {
        return bad("Invalid proxy port.");
    }
    if row.password.is_some() && row.username.is_none() {
        return bad("A proxy password needs a user name.");
    }
    Ok(())
}

impl ProxyStore for MemoryStores {
    fn list(&self) -> StoreRes<Vec<ProxyRecord>> {
        let g = self.lock();
        let mut rows = g.proxies.clone();
        rows.sort_by(|a, b| {
            // kind: 'address' < 'computer'
            a.kind_computer
                .cmp(&b.kind_computer)
                .then(nocase(a.host.as_deref().unwrap_or("")).cmp(&nocase(b.host.as_deref().unwrap_or(""))))
                .then(a.port.cmp(&b.port))
                .then(a.created_at.cmp(&b.created_at))
                .then(a.id.cmp(&b.id))
        });
        Ok(rows.iter().map(proxy_record).collect())
    }
    fn get(&self, id: &str) -> StoreRes<Option<ProxyRecord>> {
        Ok(self.lock().proxies.iter().find(|p| p.id == id).map(proxy_record))
    }
    fn ensure_computer(&self, member_id: &str) -> StoreRes<ProxyRecord> {
        if member_id.is_empty() || member_id.chars().count() > 255 {
            return bad("Invalid member id.");
        }
        let mut g = self.lock();
        if let Some(p) = g.proxies.iter().find(|p| p.kind_computer && p.member_id.as_deref() == Some(member_id)) {
            return Ok(proxy_record(p));
        }
        let p = ProxyStored {
            id: new_id(),
            kind_computer: true,
            scheme: None,
            host: None,
            port: None,
            username: None,
            password: None,
            member_id: Some(member_id.into()),
            created_at: now_iso(),
        };
        let rec = proxy_record(&p);
        g.proxies.push(p);
        Ok(rec)
    }
    fn password(&self, id: &str) -> StoreRes<Option<Vec<u8>>> {
        Ok(self.lock().proxies.iter().find(|p| p.id == id).and_then(|p| p.password.clone()))
    }
    fn assignments(&self) -> StoreRes<HashMap<String, String>> {
        Ok(self.lock().assigned.clone())
    }
    fn proxy_of_profile(&self, profile_id: &str) -> StoreRes<Option<String>> {
        Ok(self.lock().assigned.get(profile_id).cloned())
    }
    fn create(&self, row: &ProxyRow) -> StoreRes<String> {
        check_row(row)?;
        let mut g = self.lock();
        let id = new_id();
        g.proxies.push(ProxyStored {
            id: id.clone(),
            kind_computer: false,
            scheme: Some(row.scheme),
            host: Some(row.host.clone()),
            port: Some(row.port),
            username: row.username.clone(),
            password: row.password.clone(),
            member_id: None,
            created_at: now_iso(),
        });
        Ok(id)
    }
    fn update(&self, id: &str, row: &ProxyRow) -> StoreRes<()> {
        check_row(row)?;
        if let Some(p) = self.lock().proxies.iter_mut().find(|p| p.id == id && !p.kind_computer) {
            p.scheme = Some(row.scheme);
            p.host = Some(row.host.clone());
            p.port = Some(row.port);
            p.username = row.username.clone();
            p.password = row.password.clone();
        }
        Ok(())
    }
    fn delete(&self, id: &str) -> StoreRes<()> {
        let mut g = self.lock();
        g.proxies.retain(|p| p.id != id);
        g.assigned.retain(|_, v| v != id);
        Ok(())
    }
    fn assign(&self, profile_id: &str, proxy_id: Option<&str>) -> StoreRes<()> {
        let mut g = self.lock();
        match proxy_id {
            None => {
                g.assigned.remove(profile_id);
            }
            Some(pid) => {
                // Foreign keys: both rows must exist.
                if !g.profiles.iter().any(|p| p.rec.id == profile_id) || !g.proxies.iter().any(|p| p.id == pid) {
                    return bad("FOREIGN KEY constraint failed");
                }
                g.assigned.insert(profile_id.into(), pid.into());
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- over the db

/// Both stores over the db call. Wire format (what p4-db must serve, see status file): camelCase JSON, passwords as base64.
pub struct DbStores<C: DbCall> {
    db: Arc<C>,
}

impl<C: DbCall> DbStores<C> {
    pub fn new(db: Arc<C>) -> Self {
        Self { db }
    }
    fn call(&self, m: &str, p: Value) -> StoreRes<Value> {
        self.db.call(m, &p).map_err(StoreError)
    }
}

fn profile_from(v: &Value) -> StoreRes<ProfileRecord> {
    let hue = v["hue"].as_u64().map(|h| h as u16);
    match (v["id"].as_str(), v["name"].as_str(), hue) {
        (Some(id), Some(name), Some(hue)) if AVATAR_HUES.contains(&hue) => {
            Ok(ProfileRecord { id: id.into(), name: name.into(), hue })
        }
        _ => bad("Invalid browser profile hue."),
    }
}

fn proxy_from(v: &Value) -> StoreRes<ProxyRecord> {
    let id = v["id"].as_str().ok_or_else(|| StoreError("Invalid proxy row.".into()))?.to_string();
    if v["kind"] == "computer" {
        let member_id = v["memberId"].as_str().ok_or_else(|| StoreError("Invalid proxy row.".into()))?;
        return Ok(ProxyRecord::Computer { id, member_id: member_id.into() });
    }
    let scheme = v["scheme"].as_str().and_then(ProxyScheme::parse);
    match (scheme, v["host"].as_str(), v["port"].as_u64()) {
        (Some(scheme), Some(host), Some(port)) if (1..=65535).contains(&port) => Ok(ProxyRecord::Address {
            id,
            scheme,
            host: host.into(),
            port: port as u16,
            username: v["username"].as_str().map(String::from),
            has_password: v["hasPassword"] == json!(true),
        }),
        _ => bad("Invalid proxy row."),
    }
}

fn row_json(row: &ProxyRow) -> Value {
    json!({
        "scheme": row.scheme.name(), "host": row.host, "port": row.port, "username": row.username,
        "password": row.password.as_ref().map(|p| STANDARD.encode(p)),
    })
}

impl<C: DbCall> ProfileStore for DbStores<C> {
    fn list(&self) -> StoreRes<Vec<ProfileRecord>> {
        let v = self.call(method::PROFILE_LIST, json!({}))?;
        v.as_array().map(|a| a.iter().map(profile_from).collect()).unwrap_or_else(|| bad("Invalid profile list."))
    }
    fn get(&self, id: &str) -> StoreRes<Option<ProfileRecord>> {
        let v = self.call(method::PROFILE_GET, json!({"id": id}))?;
        if v.is_null() { Ok(None) } else { profile_from(&v).map(Some) }
    }
    fn create(&self, name: &str, hue: u16) -> StoreRes<ProfileRecord> {
        check_hue(hue)?;
        profile_from(&self.call(method::PROFILE_CREATE, json!({"name": name, "hue": hue}))?)
    }
    fn rename(&self, id: &str, name: &str) -> StoreRes<()> {
        self.call(method::PROFILE_RENAME, json!({"id": id, "name": name})).map(|_| ())
    }
    fn set_hue(&self, id: &str, hue: u16) -> StoreRes<()> {
        check_hue(hue)?;
        self.call(method::PROFILE_SET_HUE, json!({"id": id, "hue": hue})).map(|_| ())
    }
    fn delete(&self, id: &str) -> StoreRes<()> {
        self.call(method::PROFILE_DELETE, json!({"id": id})).map(|_| ())
    }
}

impl<C: DbCall> ProxyStore for DbStores<C> {
    fn list(&self) -> StoreRes<Vec<ProxyRecord>> {
        let v = self.call(method::PROXY_LIST, json!({}))?;
        v.as_array().map(|a| a.iter().map(proxy_from).collect()).unwrap_or_else(|| bad("Invalid proxy list."))
    }
    fn get(&self, id: &str) -> StoreRes<Option<ProxyRecord>> {
        let v = self.call(method::PROXY_GET, json!({"id": id}))?;
        if v.is_null() { Ok(None) } else { proxy_from(&v).map(Some) }
    }
    fn ensure_computer(&self, member_id: &str) -> StoreRes<ProxyRecord> {
        proxy_from(&self.call(method::PROXY_ENSURE_COMPUTER, json!({"memberId": member_id}))?)
    }
    fn password(&self, id: &str) -> StoreRes<Option<Vec<u8>>> {
        let v = self.call(method::PROXY_PASSWORD, json!({"id": id}))?;
        match v.as_str() {
            None => Ok(None),
            Some(s) => STANDARD.decode(s).map(Some).map_err(|_| StoreError("Invalid proxy password.".into())),
        }
    }
    fn assignments(&self) -> StoreRes<HashMap<String, String>> {
        let v = self.call(method::PROXY_ASSIGNMENTS, json!({}))?;
        let Some(o) = v.as_object() else { return bad("Invalid assignments.") };
        Ok(o.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string()))).collect())
    }
    fn proxy_of_profile(&self, profile_id: &str) -> StoreRes<Option<String>> {
        let v = self.call(method::PROXY_OF_PROFILE, json!({"profileId": profile_id}))?;
        Ok(v.as_str().map(String::from))
    }
    fn create(&self, row: &ProxyRow) -> StoreRes<String> {
        check_row(row)?;
        let v = self.call(method::PROXY_CREATE, row_json(row))?;
        v.as_str().map(String::from).ok_or_else(|| StoreError("The proxy was not saved.".into()))
    }
    fn update(&self, id: &str, row: &ProxyRow) -> StoreRes<()> {
        check_row(row)?;
        let mut p = row_json(row);
        p["id"] = json!(id);
        self.call(method::PROXY_UPDATE, p).map(|_| ())
    }
    fn delete(&self, id: &str) -> StoreRes<()> {
        self.call(method::PROXY_DELETE, json!({"id": id})).map(|_| ())
    }
    fn assign(&self, profile_id: &str, proxy_id: Option<&str>) -> StoreRes<()> {
        self.call(method::PROXY_ASSIGN, json!({"profileId": profile_id, "proxyId": proxy_id})).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(host: &str, port: u16) -> ProxyRow {
        ProxyRow { scheme: ProxyScheme::Socks5, host: host.into(), port, username: None, password: None }
    }

    #[test]
    fn profiles_sort_like_the_sql_and_cascade() {
        let s = MemoryStores::new();
        let b = ProfileStore::create(&s, "bravo", 30).unwrap();
        let a = ProfileStore::create(&s, "Alpha", 0).unwrap();
        ProfileStore::create(&s, "alpha", 55).unwrap();
        let names: Vec<_> = ProfileStore::list(&s).unwrap().into_iter().map(|p| p.name.to_lowercase()).collect();
        // NOCASE: "Alpha" and "alpha" tie (then creation time, then id, like the SQL), "bravo" comes last.
        assert_eq!(names, vec!["alpha", "alpha", "bravo"]);
        assert_eq!(a.id.len(), 32);
        assert!(ProfileStore::create(&s, "x", 7).is_err());
        ProfileStore::rename(&s, &b.id, "Zed").unwrap();
        ProfileStore::set_hue(&s, &b.id, 320).unwrap();
        assert_eq!(ProfileStore::get(&s, &b.id).unwrap().unwrap(), ProfileRecord { id: b.id.clone(), name: "Zed".into(), hue: 320 });
        let p = ProxyStore::create(&s, &addr("h", 1080)).unwrap();
        ProxyStore::assign(&s, &b.id, Some(&p)).unwrap();
        ProfileStore::delete(&s, &b.id).unwrap();
        assert_eq!(ProxyStore::proxy_of_profile(&s, &b.id).unwrap(), None);
        assert!(ProfileStore::get(&s, &b.id).unwrap().is_none());
    }

    #[test]
    fn proxies_sort_assign_and_cascade() {
        let s = MemoryStores::new();
        let p = ProfileStore::create(&s, "p", 0).unwrap();
        let z = ProxyStore::create(&s, &addr("Zeta.example", 1)).unwrap();
        let a2 = ProxyStore::create(&s, &addr("alpha.example", 2)).unwrap();
        let a1 = ProxyStore::create(&s, &addr("ALPHA.example", 1)).unwrap();
        let c = ProxyStore::ensure_computer(&s, "member-1").unwrap();
        assert_eq!(ProxyStore::ensure_computer(&s, "member-1").unwrap(), c);
        let ids: Vec<String> = ProxyStore::list(&s).unwrap().iter().map(|r| r.id().to_string()).collect();
        assert_eq!(ids, vec![a1.clone(), a2.clone(), z.clone(), c.id().to_string()]);
        ProxyStore::assign(&s, &p.id, Some(&a1)).unwrap();
        ProxyStore::assign(&s, &p.id, Some(&z)).unwrap();
        assert_eq!(ProxyStore::assignments(&s).unwrap().get(&p.id), Some(&z));
        assert!(ProxyStore::assign(&s, &p.id, Some("nope")).is_err());
        ProxyStore::delete(&s, &z).unwrap();
        assert_eq!(ProxyStore::proxy_of_profile(&s, &p.id).unwrap(), None);
        ProxyStore::assign(&s, &p.id, Some(&a1)).unwrap();
        ProxyStore::assign(&s, &p.id, None).unwrap();
        assert!(ProxyStore::assignments(&s).unwrap().is_empty());
    }

    #[test]
    fn proxy_checks_and_password_stay_out_of_records() {
        let s = MemoryStores::new();
        let mut row = addr("h", 1080);
        row.password = Some(vec![1, 2]);
        assert!(ProxyStore::create(&s, &row).is_err()); // password without user name
        row.username = Some("u".into());
        let id = ProxyStore::create(&s, &row).unwrap();
        assert_eq!(ProxyStore::password(&s, &id).unwrap(), Some(vec![1, 2]));
        match ProxyStore::get(&s, &id).unwrap().unwrap() {
            ProxyRecord::Address { has_password, username, .. } => {
                assert!(has_password);
                assert_eq!(username.as_deref(), Some("u"));
            }
            _ => panic!(),
        }
        assert!(ProxyStore::create(&s, &addr("h", 0)).is_err());
        assert!(ProxyStore::create(&s, &addr("", 1)).is_err());
        // update leaves computer proxies alone
        let c = ProxyStore::ensure_computer(&s, "m").unwrap();
        ProxyStore::update(&s, c.id(), &addr("x", 5)).unwrap();
        assert!(matches!(ProxyStore::get(&s, c.id()).unwrap().unwrap(), ProxyRecord::Computer { .. }));
        row.password = None;
        ProxyStore::update(&s, &id, &row).unwrap();
        assert_eq!(ProxyStore::password(&s, &id).unwrap(), None);
    }

    /// A fake db that answers the wire format; proves the adapter encodes and decodes it.
    struct Fake(Mutex<Vec<(String, Value)>>, Value);
    impl DbCall for Fake {
        fn call(&self, m: &str, p: &Value) -> Result<Value, String> {
            self.0.lock().unwrap().push((m.into(), p.clone()));
            if m == method::PROXY_DELETE {
                return Err("boom".into());
            }
            Ok(self.1.clone())
        }
    }

    #[test]
    fn db_adapter_wire_format() {
        let db = Arc::new(Fake(Mutex::default(), json!([{"id": "a".repeat(32), "name": "n", "hue": 30}])));
        let s = DbStores::new(db.clone());
        assert_eq!(ProfileStore::list(&s).unwrap()[0].name, "n");
        let bad_hue = Arc::new(Fake(Mutex::default(), json!([{"id": "a", "name": "n", "hue": 31}])));
        assert!(ProfileStore::list(&DbStores::new(bad_hue)).is_err());
        let mut row = addr("h", 1080);
        row.username = Some("u".into());
        row.password = Some(vec![0xff, 0x00]);
        let pdb = Arc::new(Fake(Mutex::default(), json!("id1")));
        let ps = DbStores::new(pdb.clone());
        assert_eq!(ProxyStore::create(&ps, &row).unwrap(), "id1");
        assert_eq!(pdb.0.lock().unwrap()[0].1["password"], json!("/wA="));
        assert!(ProxyStore::password(&ps, "x").is_err()); // "id1" is not base64
        let pw = DbStores::new(Arc::new(Fake(Mutex::default(), json!("/wA="))));
        assert_eq!(ProxyStore::password(&pw, "x").unwrap(), Some(vec![0xff, 0]));
        assert_eq!(ProxyStore::delete(&ps, "x"), Err(StoreError("boom".into())));
        let recs = DbStores::new(Arc::new(Fake(
            Mutex::default(),
            json!([{"id":"1","kind":"address","scheme":"http","host":"h","port":80,"username":null,"hasPassword":false},{"id":"2","kind":"computer","memberId":"m"}]),
        )));
        let l = ProxyStore::list(&recs).unwrap();
        assert_eq!(l[1], ProxyRecord::Computer { id: "2".into(), member_id: "m".into() });
    }
}
