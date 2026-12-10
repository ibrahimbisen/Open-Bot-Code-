//! The renderer's IPC contract as the shell needs it: every channel of `IPC_ENDPOINTS`
//! (`packages/contracts/src/ipc-endpoints.ts`) with its kind and server scope.
//!
//! `contract/table.rs` comes from that file through `crates/tauri-shell/tools/ipc-coverage.ts` (`--write`; `--check`
//! fails when the table is not current). A test also compares the table with the TypeScript file.
//!
//! Scoped channels carry `{ serverId, payload }` (`AgentIpcRequest`). Electron main checks the server id
//! (`parseAgentRequest` in src/main/ipc/agent-inputs.ts), answers the local server itself and sends every other server
//! through `remote-server-manager.ts` (`routeToServer`). The shell has no remote server client yet. Thus it answers
//! only the local server and refuses the other servers ([`require_local_server`]): a call for another computer never
//! gets an answer from the data of this computer.
use codebot_bridge::protocol::RpcError;
use serde_json::Value;

use crate::routes::{LOCAL_SERVER_ID, agent_scope, text};

mod table;
pub use table::ENDPOINTS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Request,
    Event,
}

/// The `scope` of a request endpoint: `scopedRequest` (`Payload`) or `scopedQuery` (`Empty`: the payload is `null`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Payload,
    Empty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Endpoint {
    pub channel: &'static str,
    pub kind: Kind,
    pub scope: Option<Scope>,
}

/// The endpoint of `channel`, if it is a channel of the contract.
pub fn endpoint(channel: &str) -> Option<&'static Endpoint> {
    ENDPOINTS.binary_search_by(|endpoint| endpoint.channel.cmp(channel)).ok().map(|index| &ENDPOINTS[index])
}

/// For a scoped channel: the checks of `parseAgentRequest` ([`agent_scope`]), then the local server only. Other channels
/// pass. The refusal is the Electron text for a client that cannot do the call on a server.
pub fn require_local_server(channel: &str, payload: &Value) -> Result<(), String> {
    if endpoint(channel).is_none_or(|endpoint| endpoint.scope.is_none()) {
        return Ok(());
    }
    if agent_scope(payload)? == LOCAL_SERVER_ID { Ok(()) } else { Err(remote_refusal(channel).to_owned()) }
}

/// The text of a failed renderer call, as Electron main makes it (`withReference` in src/main/trusted-ipc.ts): an error
/// with a reference (`data.reference`, valid for `safeReference` of packages/user-errors) gives
/// `Error[ref:<reference>]: <message>`, every other error its message. The shim (`remoteMethodError`) then puts
/// `Error invoking remote method '<channel>': ` before the text, and `Error: ` before a text without a reference, as
/// Electron's `ipcRenderer.invoke` does. The renderer reads the reference from that text (`errorReference`).
pub fn rejection(error: RpcError) -> String {
    let reference = error.data.as_ref().and_then(|data| data.get("reference")).and_then(Value::as_str);
    match reference.filter(|reference| safe_reference(reference)) {
        Some(reference) => format!("Error[ref:{reference}]: {}", error.message),
        None => error.message,
    }
}

/// `safeReference` (packages/user-errors/src/reference.ts):
/// `^(?=.{3,64}$)[a-z][a-z0-9_-]{0,15}(?:\/[A-Za-z0-9_.-]{1,40}){1,3}$`.
pub fn safe_reference(value: &str) -> bool {
    let mut parts = value.split('/');
    let head = parts.next().unwrap_or_default();
    let rest: Vec<&str> = parts.collect();
    let head_valid = (1..=16).contains(&head.len())
        && head.starts_with(|c: char| c.is_ascii_lowercase())
        && head.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    let rest_valid = (1..=3).contains(&rest.len())
        && rest.iter().all(|part| {
            (1..=40).contains(&part.len())
                && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        });
    (3..=64).contains(&value.len()) && head_valid && rest_valid
}

fn remote_refusal(channel: &str) -> &'static str {
    if channel.starts_with("explorer:") { text::EXPLORER_CLIENT_UNSUPPORTED } else { text::REMOTE_SERVER_NOT_FOUND }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeSet;

    /// The scope of each request channel of the TypeScript file, read from the text of its entry (`scopedRequest<`,
    /// `scopedQuery<`), as `codebot_core::domain_endpoints::contract_request_channels` reads the channels.
    fn scopes_in(contract: &str) -> Vec<(String, Option<Scope>)> {
        let mut scopes = Vec::new();
        for (at, marker) in contract.match_indices("()(") {
            let rest = contract[at + marker.len()..].trim_start();
            let Some(channel) = rest.strip_prefix('"').and_then(|rest| rest.find('"').map(|end| &rest[..end])) else {
                continue;
            };
            let start = contract[..at].rfind(",\n").max(contract[..at].rfind("{\n")).unwrap_or(0);
            let entry = &contract[start..at];
            let scope = if entry.contains("scopedRequest<") {
                Some(Scope::Payload)
            } else if entry.contains("scopedQuery<") {
                Some(Scope::Empty)
            } else {
                None
            };
            scopes.push((channel.to_owned(), scope));
        }
        scopes
    }

    #[test]
    fn the_table_is_the_contract() {
        let contract = std::fs::read_to_string(codebot_core::domain_endpoints::contract_file()).unwrap();
        let requests = codebot_core::domain_endpoints::contract_request_channels(&contract);
        let events = codebot_core::domain_endpoints::contract_event_channels(&contract);
        let table_requests: BTreeSet<String> =
            ENDPOINTS.iter().filter(|e| e.kind == Kind::Request).map(|e| e.channel.to_owned()).collect();
        let table_events: BTreeSet<String> =
            ENDPOINTS.iter().filter(|e| e.kind == Kind::Event).map(|e| e.channel.to_owned()).collect();
        assert_eq!(table_requests, requests, "run `bun crates/tauri-shell/tools/ipc-coverage.ts --write`");
        assert_eq!(table_events, events, "run `bun crates/tauri-shell/tools/ipc-coverage.ts --write`");
        for (channel, scope) in scopes_in(&contract) {
            assert_eq!(endpoint(&channel).map(|e| e.scope), Some(scope), "scope of {channel}");
        }
        // Sorted and without a duplicate: `endpoint` searches it.
        assert!(ENDPOINTS.windows(2).all(|pair| pair[0].channel < pair[1].channel));
        assert_eq!(ENDPOINTS.len(), requests.len() + events.len());
    }

    #[test]
    fn known_scopes() {
        assert_eq!(endpoint("explorer:list").unwrap().scope, Some(Scope::Payload));
        assert_eq!(endpoint("storage:get-machine-metrics").unwrap().scope, Some(Scope::Empty));
        assert_eq!(endpoint("velm:status").unwrap().scope, None);
        assert_eq!(endpoint("explorer:changed").unwrap().kind, Kind::Event);
        assert!(endpoint("explorer:nope").is_none());
        assert!(endpoint("shell:dialog.open").is_none());
    }

    #[test]
    fn scoped_calls_are_answered_for_the_local_server_only() {
        let local = json!({ "serverId": "local", "payload": { "agentId": "a" } });
        let remote = json!({ "serverId": "srv-1", "payload": { "agentId": "a" } });
        assert_eq!(require_local_server("explorer:list", &local), Ok(()));
        assert_eq!(require_local_server("explorer:list", &remote), Err(text::EXPLORER_CLIENT_UNSUPPORTED.to_owned()));
        // Another scoped group gets the text of an unknown server.
        assert_eq!(require_local_server("workflows:list", &remote), Err(text::REMOTE_SERVER_NOT_FOUND.to_owned()));
        // The checks of `parseAgentRequest` come first.
        assert_eq!(require_local_server("explorer:list", &json!("x")), Err("Invalid agent request.".to_owned()));
        assert_eq!(
            require_local_server("explorer:list", &json!({ "payload": {} })),
            Err("serverId is required.".into())
        );
        assert_eq!(
            require_local_server("explorer:list", &json!({ "serverId": "x".repeat(129) })),
            Err("serverId is too long.".to_owned())
        );
        // Unscoped channels and names that are not channels pass unchanged.
        assert_eq!(require_local_server("velm:status", &json!(null)), Ok(()));
        assert_eq!(require_local_server("spike:ping", &json!(null)), Ok(()));
    }

    #[test]
    fn a_reference_travels_as_electron_sends_it() {
        let mut error = RpcError::internal("permission denied, open '/x'");
        error.data = Some(json!({ "reference": "errno/EACCES" }));
        assert_eq!(rejection(error), "Error[ref:errno/EACCES]: permission denied, open '/x'");
        // No reference, or one that `safeReference` refuses: the message alone.
        assert_eq!(rejection(RpcError::internal("plain")), "plain");
        for bad in ["Errno/EACCES", "errno", "e/", "errno/EAC CES", "a/b/c/d/e", "x"] {
            let mut error = RpcError::internal("m");
            error.data = Some(json!({ "reference": bad }));
            assert_eq!(rejection(error), "m", "{bad}");
        }
        for good in ["errno/EACCES", "sqlite/SQLITE_BUSY", "http/404", "network/fetch", "code/x.y-z/1/2"] {
            assert!(safe_reference(good), "{good}");
        }
        assert!(!safe_reference(&format!("a/{}", "b".repeat(41))));
        assert!(!safe_reference(&format!("{}/b", "a".repeat(17))));
    }

    #[test]
    fn the_explorer_methods_of_the_core_are_scoped() {
        // `ipc_invoke` checks the server of every scoped renderer method of the core (the explorer today).
        let explorer = codebot_core::domain_endpoints::RENDERER_METHODS.iter().filter(|m| m.starts_with("explorer:"));
        for method in explorer {
            assert_eq!(endpoint(method).map(|endpoint| endpoint.scope), Some(Some(Scope::Payload)), "{method}");
        }
    }
}
