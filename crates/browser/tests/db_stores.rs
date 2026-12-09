//! `DbStores` over the real main database (`MainDb::call`, the `db:browser.*` area) answers like `MemoryStores`, the
//! executable spec of the TypeScript SQL: ordering, checks, cascades, base64 passwords. Needs feature `db` (turned on
//! for this crate's tests by the dev-dependency on itself).
mod common;
use codebot_browser::{
    db_call::stores_over,
    profiles::ProxyScheme,
    stores::{MemoryStores, ProfileRecord, ProfileStore, ProxyRecord, ProxyRow, ProxyStore},
};
use codebot_db::endpoints::{Areas, MainDb};
use common::temp_dir;
use serde_json::json;
use std::sync::Arc;

fn row(scheme: ProxyScheme, host: &str, port: u16, user: Option<&str>, password: Option<&[u8]>) -> ProxyRow {
    ProxyRow { scheme, host: host.into(), port, username: user.map(String::from), password: password.map(<[u8]>::to_vec) }
}

/// Everything a caller can see, with ids replaced by their position so two stores can be compared.
#[derive(Debug, PartialEq)]
struct Seen {
    profiles: Vec<(String, u16)>,
    profile_after_edit: Option<(String, u16)>,
    missing_profile: Option<ProfileRecord>,
    bad_hue: bool,
    proxies: Vec<String>,
    password: Option<Vec<u8>>,
    no_password_after_update: Option<Vec<u8>>,
    assigned: Vec<(usize, usize)>,
    after_proxy_delete: Option<String>,
    after_profile_delete: Option<String>,
    password_without_user_refused: bool,
    computer_twice_equal: bool,
}

fn describe(p: &ProxyRecord) -> String {
    match p {
        ProxyRecord::Address { scheme, host, port, username, has_password, .. } => {
            format!("address {} {host}:{port} {} {has_password}", scheme.name(), username.as_deref().unwrap_or("-"))
        }
        ProxyRecord::Computer { member_id, .. } => format!("computer {member_id}"),
    }
}

fn scenario<S: ProfileStore + ProxyStore>(s: &S) -> Seen {
    // Profiles: NOCASE name order, edits, delete.
    let bravo = ProfileStore::create(s, "bravo", 30).unwrap();
    let alpha = ProfileStore::create(s, "Alpha", 0).unwrap();
    let _ = ProfileStore::create(s, "alpha2", 55).unwrap();
    let bad_hue = ProfileStore::create(s, "x", 7).is_err() && ProfileStore::set_hue(s, &bravo.id, 8).is_err();
    ProfileStore::rename(s, &bravo.id, "Zed").unwrap();
    ProfileStore::set_hue(s, &bravo.id, 320).unwrap();
    let profiles = ProfileStore::list(s).unwrap().into_iter().map(|p| (p.name, p.hue)).collect();
    let profile_after_edit = ProfileStore::get(s, &bravo.id).unwrap().map(|p| (p.name, p.hue));
    // Proxies: kind, host NOCASE, port; a computer proxy per member.
    let user = row(ProxyScheme::Socks5, "Zeta.example", 1080, Some("u"), Some(&[0xff, 0x00, 0x7f]));
    let z = ProxyStore::create(s, &user).unwrap();
    let a2 = ProxyStore::create(s, &row(ProxyScheme::Http, "alpha.example", 2, None, None)).unwrap();
    let a1 = ProxyStore::create(s, &row(ProxyScheme::Https, "ALPHA.example", 1, None, None)).unwrap();
    let computer = ProxyStore::ensure_computer(s, "member-1").unwrap();
    let computer_twice_equal = ProxyStore::ensure_computer(s, "member-1").unwrap() == computer;
    let password_without_user_refused = ProxyStore::create(s, &row(ProxyScheme::Http, "h", 1, None, Some(&[1]))).is_err();
    let all = ProxyStore::list(s).unwrap();
    let ids: Vec<String> = all.iter().map(|p| p.id().to_string()).collect();
    let proxies = all.iter().map(describe).collect();
    let password = ProxyStore::password(s, &z).unwrap();
    // Update drops the password; a computer proxy is not changed.
    ProxyStore::update(s, &z, &row(ProxyScheme::Socks5, "Zeta.example", 1080, Some("u"), None)).unwrap();
    let no_password_after_update = ProxyStore::password(s, &z).unwrap();
    ProxyStore::update(s, computer.id(), &row(ProxyScheme::Http, "x", 5, None, None)).unwrap();
    assert!(matches!(ProxyStore::get(s, computer.id()).unwrap().unwrap(), ProxyRecord::Computer { .. }));
    // Assignment, one proxy per profile; unknown proxy refused.
    ProxyStore::assign(s, &alpha.id, Some(&a1)).unwrap();
    ProxyStore::assign(s, &alpha.id, Some(&z)).unwrap();
    ProxyStore::assign(s, &bravo.id, Some(&a2)).unwrap();
    assert!(ProxyStore::assign(s, &alpha.id, Some("nope")).is_err());
    let position = |id: &str| ids.iter().position(|x| x == id).unwrap();
    let profile_ids = [alpha.id.clone(), bravo.id.clone()];
    let mut assigned: Vec<(usize, usize)> = ProxyStore::assignments(s)
        .unwrap()
        .into_iter()
        .map(|(profile, proxy)| (profile_ids.iter().position(|x| *x == profile).unwrap(), position(&proxy)))
        .collect();
    assigned.sort();
    // Cascades.
    ProxyStore::delete(s, &z).unwrap();
    let after_proxy_delete = ProxyStore::proxy_of_profile(s, &alpha.id).unwrap();
    ProfileStore::delete(s, &bravo.id).unwrap();
    let after_profile_delete = ProxyStore::proxy_of_profile(s, &bravo.id).unwrap();
    Seen {
        profiles,
        profile_after_edit,
        missing_profile: ProfileStore::get(s, "missing").unwrap(),
        bad_hue,
        proxies,
        password,
        no_password_after_update,
        assigned,
        after_proxy_delete,
        after_profile_delete,
        password_without_user_refused,
        computer_twice_equal,
    }
}

#[test]
fn the_db_answers_like_the_memory_stores() {
    let dir = temp_dir("db-stores");
    let main = Arc::new(MainDb::with_areas(Some(dir.clone()), Areas::ALL));
    main.call("db:init", &json!({})).unwrap();
    let over_db = stores_over(main);
    let from_db = scenario(&over_db);
    let from_memory = scenario(&MemoryStores::new());
    assert_eq!(from_db, from_memory);
    // A few facts of the shared answer, so a wrong spec cannot pass quietly.
    assert_eq!(from_db.proxies.len(), 4);
    assert_eq!(from_db.proxies[0], "address https ALPHA.example:1 - false");
    assert_eq!(from_db.proxies[3], "computer member-1");
    assert_eq!(from_db.password, Some(vec![0xff, 0x00, 0x7f]));
    assert_eq!(from_db.after_proxy_delete, None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_area_is_off_without_its_switch() {
    let dir = temp_dir("db-stores-off");
    let main = Arc::new(MainDb::with_areas(Some(dir.clone()), Areas::default()));
    let stores = stores_over(main);
    let message = ProfileStore::list(&stores).unwrap_err().to_string();
    assert!(message.contains("CODEBOT_RUST_DB_"), "{message}");
    let _ = std::fs::remove_dir_all(dir);
}
