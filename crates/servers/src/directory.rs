//! `reconcileWebRtcHosts` (`remote-server-host-directory.ts`): which servers of the account's host list are
//! connected to, dropped or kept. Pure: the transport (`isConnected`), the hidden and this-computer sets and the
//! followed key handovers are inputs. Servers are JSON objects ([`StoredServer`]) so that every key keeps the place
//! it has in TypeScript.
use crate::store::{PreservedIdentity, StoredServer};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

/// `WebRtcHostReconciliationInput`.
pub struct Reconcile<'a> {
    /// `RemoteHostSummary[]` as JSON (the decoded answer of `GET /v2/remote/hosts/`).
    pub hosts: &'a [Value],
    pub servers: &'a [StoredServer],
    pub preserved_identities: &'a [PreservedIdentity],
    pub local_host_id: Option<&'a str>,
    pub is_hidden_host: &'a dyn Fn(&str) -> bool,
    pub username: &'a str,
    pub keep_other_transports: bool,
    pub is_this_computer: &'a dyn Fn(&str) -> bool,
    pub is_connected: &'a dyn Fn(&str) -> bool,
    pub followed_handovers: &'a HashSet<String>,
}

/// `WebRtcHostReconciliation`.
#[derive(Debug, Clone, PartialEq)]
pub struct Reconciled {
    pub servers: Vec<StoredServer>,
    pub removed_host_ids: Vec<String>,
    pub stale_transport_host_ids: Vec<String>,
    /// `(hostId, publicKey)` to pin in the transport.
    pub pinned_keys: Vec<(String, String)>,
}

struct Pinned {
    public_key: Option<String>,
    fingerprint: String,
}

fn text<'a>(map: &'a Map<String, Value>, key: &str) -> &'a str {
    map.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn pinned_identity(input: &Reconcile, host_id: &str) -> Option<Pinned> {
    if let Some(stored) = input.servers.iter().find(|server| server.id() == host_id) {
        return Some(if stored.is_webrtc() {
            Pinned { public_key: stored.public_key().map(str::to_string), fingerprint: stored.fingerprint().to_string() }
        } else {
            Pinned { public_key: None, fingerprint: String::new() }
        });
    }
    input
        .preserved_identities
        .iter()
        .find(|identity| identity.host_id == host_id)
        .map(|identity| Pinned { public_key: identity.public_key.clone(), fingerprint: identity.fingerprint.clone() })
}

fn advertised_fingerprint(advertised: Option<&str>) -> String {
    advertised.filter(|key| !key.is_empty()).map(crate::client::fingerprint).unwrap_or_default()
}

/// `resolveHostKey`.
fn resolve_host_key(existing: Option<&Pinned>, advertised: Option<&str>) -> Option<String> {
    if let Some(key) = existing.and_then(|pinned| pinned.public_key.as_deref()).filter(|key| !key.is_empty()) {
        return Some(key.to_string());
    }
    let pinned = existing.map(|pinned| pinned.fingerprint.as_str()).unwrap_or_default();
    if !pinned.is_empty() && pinned != advertised_fingerprint(advertised) {
        return None;
    }
    advertised.map(str::to_string)
}

pub fn reconcile_webrtc_hosts(input: &Reconcile) -> Reconciled {
    let mut pinned_keys = Vec::new();
    let mut listed: Vec<Map<String, Value>> = Vec::new();
    for host in input.hosts {
        let Some(host) = host.as_object() else { continue };
        let host_id = text(host, "hostId");
        if Some(host_id) == input.local_host_id || (input.is_hidden_host)(host_id) || (input.is_this_computer)(host_id) {
            continue;
        }
        let handed_over = input.followed_handovers.contains(host_id);
        let existing = if handed_over { None } else { pinned_identity(input, host_id) };
        let advertised = host.get("devicePublicKey").and_then(Value::as_str);
        let public_key = resolve_host_key(existing.as_ref(), advertised);
        if let Some(key) = &public_key {
            pinned_keys.push((host_id.to_string(), key.clone()));
        }
        let pinned_fp = existing.as_ref().map(|pinned| pinned.fingerprint.clone()).unwrap_or_default();
        let fingerprint = if pinned_fp.is_empty() { advertised_fingerprint(advertised) } else { pinned_fp };
        let mut server = Map::new();
        server.insert("id".into(), json!(host_id));
        server.insert("name".into(), host.get("name").cloned().unwrap_or(Value::Null));
        server.insert("apiUrl".into(), json!(format!("webrtc://{host_id}")));
        server.insert("fingerprint".into(), json!(fingerprint));
        if let Some(key) = &public_key {
            server.insert("publicKey".into(), json!(key));
        }
        server.insert("username".into(), json!(input.username));
        server.insert("encryptedToken".into(), json!(""));
        server.insert("remoteDesktopAvailable".into(), json!(false));
        server.insert("logoVersion".into(), host.get("logoKey").cloned().unwrap_or(Value::Null));
        for key in ["appearance"] {
            if let Some(value) = host.get(key) {
                server.insert(key.into(), value.clone());
            }
        }
        server.insert("role".into(), host.get("role").cloned().unwrap_or(Value::Null));
        for key in ["memberLimit", "licenseRaisesMemberLimit", "hosted", "restartAvailable", "storageGb"] {
            if let Some(value) = host.get(key) {
                server.insert(key.into(), value.clone());
            }
        }
        if host.get("paymentRequired").is_some_and(|value| !value.is_null() && value != &json!(false)) {
            server.insert("paymentRequired".into(), json!(true));
        }
        server.insert("transport".into(), json!("webrtc-v2"));
        listed.push(server);
    }

    // `new Map(listed.map(...))`: the last entry of an id wins.
    let listed_by_id: HashMap<String, usize> =
        listed.iter().enumerate().map(|(index, server)| (text(server, "id").to_string(), index)).collect();
    let mut seen: HashSet<String> = HashSet::new();
    let mut stale_transport_host_ids = Vec::new();
    let mut servers: Vec<StoredServer> = Vec::new();
    for server in input.servers {
        if !server.is_webrtc() {
            if (input.keep_other_transports || (input.is_this_computer)(server.id())) && !listed_by_id.contains_key(server.id()) {
                servers.push(server.clone());
            } else {
                stale_transport_host_ids.push(server.id().to_string());
            }
            continue;
        }
        let Some(&index) = listed_by_id.get(server.id()) else { continue };
        seen.insert(server.id().to_string());
        let connected = (input.is_connected)(server.id());
        let refreshed = &mut listed[index];
        if connected && server.public_key() == refreshed.get("publicKey").and_then(Value::as_str) {
            refreshed.insert("remoteDesktopAvailable".into(), server.0.get("remoteDesktopAvailable").cloned().unwrap_or(Value::Null));
        }
        if let Some(platform) = server.0.get("hostPlatform") {
            refreshed.insert("hostPlatform".into(), platform.clone());
        }
        if let Some(appearance) = server.0.get("appearance")
            && (!refreshed.contains_key("appearance") || connected)
        {
            refreshed.insert("appearance".into(), appearance.clone());
        }
        servers.push(StoredServer(refreshed.clone()));
    }
    for server in &listed {
        if !seen.insert(text(server, "id").to_string()) {
            continue;
        }
        servers.push(StoredServer(server.clone()));
    }
    let removed_host_ids = input
        .servers
        .iter()
        .filter(|server| server.is_webrtc() && !seen.contains(server.id()))
        .map(|server| server.id().to_string())
        .collect();
    Reconciled { servers, removed_host_ids, stale_transport_host_ids, pinned_keys }
}
