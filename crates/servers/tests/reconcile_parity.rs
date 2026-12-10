//! Replays `reconcileWebRtcHosts` as recorded from the TypeScript code by `tests/ts/record-reconcile.ts`
//! (`tests/fixtures/reconcile.json`): servers (with key order), removed and stale ids, pinned keys.
use codebot_servers::directory::{Reconcile, reconcile_webrtc_hosts};
use codebot_servers::store::{PreservedIdentity, StoredServer};
use serde_json::{Value, json};
use std::collections::HashSet;

fn strings(value: &Value) -> Vec<String> {
    value.as_array().unwrap().iter().map(|item| item.as_str().unwrap().to_string()).collect()
}

#[test]
fn reconcile_matches_the_recorded_typescript() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/reconcile.json");
    let fixture: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut failures = Vec::new();
    for scenario in fixture["scenarios"].as_array().unwrap() {
        let input = &scenario["input"];
        let servers: Vec<StoredServer> =
            input["servers"].as_array().unwrap().iter().map(|server| StoredServer(server.as_object().unwrap().clone())).collect();
        let preserved: Vec<PreservedIdentity> = input["preservedIdentities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| PreservedIdentity {
                host_id: item["hostId"].as_str().unwrap().into(),
                public_key: item["publicKey"].as_str().map(str::to_string),
                fingerprint: item["fingerprint"].as_str().unwrap().into(),
            })
            .collect();
        let hidden = strings(&input["hiddenHostIds"]);
        let this_computer = strings(&input["thisComputerIds"]);
        let connected = strings(&input["connectedIds"]);
        let followed: HashSet<String> = strings(&input["followedHandovers"]).into_iter().collect();
        let hosts = input["hosts"].as_array().unwrap();
        let got = reconcile_webrtc_hosts(&Reconcile {
            hosts,
            servers: &servers,
            preserved_identities: &preserved,
            local_host_id: input["localHostId"].as_str(),
            is_hidden_host: &|id| hidden.iter().any(|item| item == id),
            username: input["username"].as_str().unwrap(),
            keep_other_transports: input["keepOtherTransports"].as_bool().unwrap(),
            is_this_computer: &|id| this_computer.iter().any(|item| item == id),
            is_connected: &|id| connected.iter().any(|item| item == id),
            followed_handovers: &followed,
        });
        let actual = json!({
            "servers": got.servers.iter().map(|server| Value::Object(server.0.clone())).collect::<Vec<_>>(),
            "removedHostIds": got.removed_host_ids,
            "staleTransportHostIds": got.stale_transport_host_ids,
            "pinnedKeys": got.pinned_keys.iter().map(|(id, key)| json!({ "hostId": id, "publicKey": key })).collect::<Vec<_>>(),
        });
        // Compared as text: the key order of every server counts.
        if serde_json::to_string(&actual).unwrap() != serde_json::to_string(&scenario["output"]).unwrap() {
            failures.push(format!("{}\n  got:  {actual}\n  want: {}", scenario["name"], scenario["output"]));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
