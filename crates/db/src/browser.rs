//! Browser profiles and proxies (`browser-profiles/browser-profile-store.ts`, `browser-proxy-store.ts`; tables
//! `browser_profiles`, `browser_proxies`, `browser_profile_proxies`), behind `CODEBOT_RUST_DB_BROWSER`.
//!
//! The wire format is the one the browser crate fixed in `crates/browser/src/stores.rs` (`method` module and
//! `DbStores`): flat method names `db:browser.<op>`, camelCase JSON, passwords as base64 (the blob is already encrypted
//! with the OS secret storage by the caller; it never goes to the renderer). Records are the decoded TypeScript shapes:
//! profile `{id, name, hue}`; proxy `{id, kind: "address", scheme, host, port, username, hasPassword}` or
//! `{id, kind: "computer", memberId}`.
//!
//! The id and the clock are optional parameters (`id`, `now`): TypeScript sends its own so both paths store the same
//! values; a Rust caller (the browser crate) sends none and the db makes a 32-hex id and the current ISO time.

use crate::area_sql::{hex_id, int, opt, s};
use crate::schema::{DbError, Result, now_iso};
use crate::store::CodeBotDb;
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{OptionalExtension, params, types::ValueRef};
use serde_json::{Map, Value, json};

pub const METHODS: &[&str] = &[
    "profileList",
    "profileGet",
    "profileCreate",
    "profileRename",
    "profileSetHue",
    "profileDelete",
    "proxyList",
    "proxyGet",
    "proxyEnsureComputer",
    "proxyPassword",
    "proxyAssignments",
    "proxyOfProfile",
    "proxyCreate",
    "proxyUpdate",
    "proxyDelete",
    "proxyAssign",
];

const PROFILE_COLUMNS: &str = "profile_id, name, hue";
const PROXY_COLUMNS: &str = "proxy_id, kind, scheme, host, port, username, password IS NOT NULL AS has_password, member_id";
const SCHEMES: [&str; 3] = ["socks5", "http", "https"];
const HUES: [i64; 10] = [0, 30, 55, 100, 150, 185, 215, 245, 280, 320];

fn message<T>(text: &str) -> Result<T> {
    Err(DbError::Message(text.to_string()))
}

fn profile(row: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({ "id": row.get::<_, String>(0)?, "name": row.get::<_, String>(1)?, "hue": row.get::<_, i64>(2)? }))
}

/// `profileRecord`: the same check as `isAvatarHue`.
fn checked_profile(value: Value) -> Result<Value> {
    match value["hue"].as_i64() {
        Some(hue) if HUES.contains(&hue) => Ok(value),
        _ => message("Invalid browser profile hue."),
    }
}

fn text(row: &rusqlite::Row, index: usize) -> rusqlite::Result<Option<String>> {
    Ok(match row.get_ref(index)? {
        ValueRef::Text(t) => Some(String::from_utf8_lossy(t).into_owned()),
        _ => None,
    })
}

/// `proxyRecord`, from a row of `PROXY_COLUMNS`.
fn proxy(row: &rusqlite::Row) -> rusqlite::Result<std::result::Result<Value, String>> {
    let id = text(row, 0)?.unwrap_or_default();
    let kind = text(row, 1)?;
    if kind.as_deref() == Some("computer") {
        return Ok(match text(row, 7)? {
            Some(member_id) => Ok(json!({ "kind": "computer", "id": id, "memberId": member_id })),
            None => Err("Missing text column member_id.".to_string()),
        });
    }
    if kind.as_deref() != Some("address") {
        return Ok(Err("Unexpected value in column kind.".to_string()));
    }
    let scheme = text(row, 2)?.filter(|scheme| SCHEMES.contains(&scheme.as_str()));
    let (Some(scheme), Some(host)) = (scheme, text(row, 3)?) else {
        return Ok(Err("Unexpected value in column scheme.".to_string()));
    };
    let port: i64 = row.get(4)?;
    let has_password: i64 = row.get(6)?;
    Ok(Ok(json!({
        "kind": "address",
        "id": id,
        "scheme": scheme,
        "host": host,
        "port": port,
        "username": text(row, 5)?,
        "hasPassword": has_password == 1,
    })))
}

fn proxies(db: &CodeBotDb, where_sql: &str, args: &[&str]) -> Result<Vec<Value>> {
    let sql = format!(
        "SELECT {PROXY_COLUMNS} FROM browser_proxies {where_sql} ORDER BY kind, host COLLATE NOCASE, port, created_at, proxy_id"
    );
    let mut statement = db.connection().prepare(&sql)?;
    let rows = statement
        .query_map(rusqlite::params_from_iter(args.iter()), proxy)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    rows.into_iter().map(|row| row.or_else(|text| message(&text))).collect()
}

fn decode_password(input: &Value) -> Result<Option<Vec<u8>>> {
    match input.get("password") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(encoded)) => STANDARD.decode(encoded).map(Some).map_err(|_| DbError::Message("Invalid proxy password.".into())),
        Some(_) => message("Invalid proxy password."),
    }
}

fn now_of(input: &Value) -> String {
    opt(input, "now").map_or_else(now_iso, str::to_string)
}

fn id_of(input: &Value) -> String {
    opt(input, "id").filter(|id| !id.is_empty()).map_or_else(hex_id, str::to_string)
}

pub fn call(db: &CodeBotDb, op: &str, input: &Value) -> Result<Value> {
    let conn = db.connection();
    match op {
        "profileList" => {
            let sql = format!("SELECT {PROFILE_COLUMNS} FROM browser_profiles ORDER BY name COLLATE NOCASE, created_at, profile_id");
            let mut statement = conn.prepare(&sql)?;
            let rows = statement.query_map([], profile)?.collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(Value::Array(rows.into_iter().map(checked_profile).collect::<Result<Vec<_>>>()?))
        }
        "profileGet" => {
            let sql = format!("SELECT {PROFILE_COLUMNS} FROM browser_profiles WHERE profile_id = ?");
            match conn.query_row(&sql, [s(input, "id")], profile).optional()? {
                Some(value) => checked_profile(value),
                None => Ok(Value::Null),
            }
        }
        "profileCreate" => {
            let (id, now) = (id_of(input), now_of(input));
            let hue = int(input, "hue");
            conn.execute(
                "INSERT INTO browser_profiles (profile_id, name, hue, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
                params![id, s(input, "name"), hue, now, now],
            )?;
            Ok(json!({ "id": id, "name": s(input, "name"), "hue": hue }))
        }
        "profileRename" => {
            conn.execute(
                "UPDATE browser_profiles SET name = ?, updated_at = ? WHERE profile_id = ?",
                params![s(input, "name"), now_of(input), s(input, "id")],
            )?;
            Ok(Value::Null)
        }
        "profileSetHue" => {
            conn.execute(
                "UPDATE browser_profiles SET hue = ?, updated_at = ? WHERE profile_id = ?",
                params![int(input, "hue"), now_of(input), s(input, "id")],
            )?;
            Ok(Value::Null)
        }
        "profileDelete" => {
            conn.execute("DELETE FROM browser_profiles WHERE profile_id = ?", [s(input, "id")])?;
            Ok(Value::Null)
        }
        "proxyList" => Ok(Value::Array(proxies(db, "", &[])?)),
        "proxyGet" => Ok(proxies(db, "WHERE proxy_id = ?", &[s(input, "id")])?.into_iter().next().unwrap_or(Value::Null)),
        "proxyEnsureComputer" => {
            let member_id = s(input, "memberId");
            let now = now_of(input);
            conn.execute(
                "INSERT INTO browser_proxies (proxy_id, kind, member_id, created_at, updated_at)
                 VALUES (?, 'computer', ?, ?, ?)
                 ON CONFLICT(member_id) WHERE kind = 'computer' DO NOTHING",
                params![id_of(input), member_id, now, now],
            )?;
            let id: Option<String> = conn
                .query_row("SELECT proxy_id FROM browser_proxies WHERE kind = 'computer' AND member_id = ?", [member_id], |r| r.get(0))
                .optional()?;
            match id {
                Some(id) => Ok(json!({ "kind": "computer", "id": id, "memberId": member_id })),
                None => message("The computer proxy was not saved."),
            }
        }
        "proxyPassword" => {
            let value: Option<Option<Vec<u8>>> = conn
                .query_row("SELECT password FROM browser_proxies WHERE proxy_id = ?", [s(input, "id")], |r| match r.get_ref(0)? {
                    ValueRef::Blob(bytes) => Ok(Some(bytes.to_vec())),
                    _ => Ok(None),
                })
                .optional()?;
            Ok(value.flatten().map_or(Value::Null, |bytes| json!(STANDARD.encode(bytes))))
        }
        "proxyAssignments" => {
            let mut statement = conn.prepare("SELECT profile_id, proxy_id FROM browser_profile_proxies")?;
            let pairs = statement
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let mut map = Map::new();
            for (profile_id, proxy_id) in pairs {
                map.insert(profile_id, Value::String(proxy_id));
            }
            Ok(Value::Object(map))
        }
        "proxyOfProfile" => {
            let id: Option<String> = conn
                .query_row("SELECT proxy_id FROM browser_profile_proxies WHERE profile_id = ?", [s(input, "profileId")], |r| r.get(0))
                .optional()?;
            Ok(id.map_or(Value::Null, Value::String))
        }
        "proxyCreate" => {
            let (id, now) = (id_of(input), now_of(input));
            conn.execute(
                "INSERT INTO browser_proxies (proxy_id, scheme, host, port, username, password, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                params![id, opt(input, "scheme"), opt(input, "host"), int(input, "port"), opt(input, "username"), decode_password(input)?, now, now],
            )?;
            Ok(json!(id))
        }
        "proxyUpdate" => {
            conn.execute(
                "UPDATE browser_proxies SET scheme = ?, host = ?, port = ?, username = ?, password = ?, updated_at = ?
                 WHERE proxy_id = ? AND kind = 'address'",
                params![opt(input, "scheme"), opt(input, "host"), int(input, "port"), opt(input, "username"), decode_password(input)?, now_of(input), s(input, "id")],
            )?;
            Ok(Value::Null)
        }
        "proxyDelete" => {
            conn.execute("DELETE FROM browser_proxies WHERE proxy_id = ?", [s(input, "id")])?;
            Ok(Value::Null)
        }
        "proxyAssign" => {
            match opt(input, "proxyId") {
                None => {
                    conn.execute("DELETE FROM browser_profile_proxies WHERE profile_id = ?", [s(input, "profileId")])?;
                }
                Some(proxy_id) => {
                    conn.execute(
                        "INSERT INTO browser_profile_proxies (profile_id, proxy_id) VALUES (?, ?)
                         ON CONFLICT(profile_id) DO UPDATE SET proxy_id = excluded.proxy_id",
                        params![s(input, "profileId"), proxy_id],
                    )?;
                }
            }
            Ok(Value::Null)
        }
        other => Err(DbError::Message(format!("Unknown method db:browser.{other}"))),
    }
}
