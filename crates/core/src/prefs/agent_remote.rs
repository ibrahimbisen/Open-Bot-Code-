//! The `remote` branches of the scoped `agent` and `backgroundProcesses` channels (RP-013 (c)): a call for another
//! server goes to that server's Team API with the capability checks, fallbacks, refusal texts, request bodies and
//! answer decoders of `src/main/ipc/agent-handlers.ts` and `background-process-handlers.ts`.
//!
//! The local branches stay in `codebot_agent_host` (RT-WIRE3 and the part owners). This module only answers other
//! servers: [`answer`] gives `None` for the local server, so the owner of the group hooks it in before its local
//! dispatch and lists [`AGENT`] / [`BACKGROUND_PROCESSES`] as the groups' `remote`. The payload decoders are the
//! host's own (`codebot_agent_host::admin::inputs`, ...), so a refused payload has the same text on both branches.
use codebot_agent_host::contracts::{AGENTS_LIMIT, is_hidden_at, is_identifier, is_sidebar_layout_snapshot};
use codebot_agent_host::error::AgentError;
use codebot_app_services::AppServices;
use codebot_bridge::protocol::RpcError;
use serde_json::{Map, Value, json};

use super::agents::wait;
use super::fail::{Failure, Outcome};
use super::inputs;
use super::remote::Remote;

/// The `agent` channels with a remote branch answered here.
pub const AGENT: &[&str] = &[
    "agent:get-sidebar-layout",
    "agent:mutate-sidebar-layout",
    "agent:sidebar-pins:get",
    "agent:sidebar-pins:set",
    "agent:sidebar-pins:seed",
    "agent:hidden:list",
    "agent:hidden:set",
    "agent:notification-levels:list",
    "agent:notification-levels:set",
];

/// The `backgroundProcesses` channels with a remote branch answered here.
pub const BACKGROUND_PROCESSES: &[&str] = &[];

/// The capabilities (`packages/contracts/src/team-protocol/*`).
pub mod capability {
    pub const SIDEBAR_FOLDERS: &str = "sidebar-folders-v1";
    pub const SIDEBAR_PINS: &str = "sidebar-pins-v1";
    pub const AGENT_HIDDEN: &str = "agent-hidden-v1";
}

/// The Team API routes.
pub mod route {
    /// `TEAM_API_ROUTES.sidebarLayout`.
    pub const SIDEBAR_LAYOUT: &str = "/v1/sidebar-layout";
    pub const SIDEBAR_LAYOUT_ACTIONS: &str = "/v1/sidebar-layout/actions";
    /// `SIDEBAR_FOLDERS_ROUTES`.
    pub const SIDEBAR_FOLDERS: &str = "/v1/sidebar-folders";
    pub const SIDEBAR_FOLDERS_ACTIONS: &str = "/v1/sidebar-folders/actions";
    /// `SIDEBAR_PINS_ROUTES`.
    pub const SIDEBAR_PINS: &str = "/v1/sidebar-pins";
    pub const SIDEBAR_PINS_SET: &str = "/v1/sidebar-pins/set";
    pub const SIDEBAR_PINS_SEED: &str = "/v1/sidebar-pins/seed";
    /// `AGENT_HIDDEN_ROUTES`.
    pub const HIDDEN_AGENTS: &str = "/v1/hidden-agents";
    pub const HIDDEN_AGENTS_SET: &str = "/v1/hidden-agents/set";
}

/// The catalog texts of the refusals.
pub mod texts {
    /// `error.team.sidebarFoldersUnsupported`.
    pub const SIDEBAR_FOLDERS_UNSUPPORTED: &str = "Folders in folders are not supported by this connection.";
    /// `error.team.sidebarPinsUnsupported`.
    pub const SIDEBAR_PINS_UNSUPPORTED: &str =
        "This server cannot keep your pinned chats for all of your devices. Update OpenBot Code on the computer that runs it.";
    /// `error.team.agentHideUnsupported`.
    pub const AGENT_HIDE_UNSUPPORTED: &str = "Hiding agents is not supported by this connection.";
}

fn failure(error: AgentError) -> Failure {
    Failure { message: error.message, reference: error.reference, invalid: error.invalid_params }
}

/// The payload decoder of the host, its error as the local branch gives it.
fn decoded<T>(decode: fn(&Value) -> Result<T, AgentError>, payload: &Value) -> Outcome<T> {
    decode(payload).map_err(failure)
}

/// The remote branch of `method` for a call to another server: `None` for the local server, for an envelope that the
/// local path refuses the same way, or for a channel without a remote branch here.
pub fn answer(services: &AppServices, method: &str, params: &Value) -> Option<Outcome<Value>> {
    use codebot_agent_host::admin::inputs::{
        parse_set_agent_hidden, parse_set_agent_notification_level, parse_sidebar_folder_action,
    };
    use codebot_agent_host::admin::sidebar_pins::parse_set_sidebar_pins_input;
    if !AGENT.contains(&method) && !BACKGROUND_PROCESSES.contains(&method) {
        return None;
    }
    let Ok((server, payload)) = inputs::envelope(params) else { return None };
    if server == inputs::LOCAL_SERVER_ID {
        return None;
    }
    let servers = services.servers();
    let remote = Remote { servers: servers.as_ref(), server: &server };
    Some(match method {
        "agent:get-sidebar-layout" => {
            if remote.supports(capability::SIDEBAR_FOLDERS) {
                remote.post(route::SIDEBAR_FOLDERS, json!({}), decode_sidebar_layout)
            } else {
                remote.get(route::SIDEBAR_LAYOUT, decode_sidebar_layout)
            }
        }
        "agent:mutate-sidebar-layout" => decoded(parse_sidebar_folder_action, &payload).and_then(|_| {
            let action = folder_action(&payload);
            if remote.supports(capability::SIDEBAR_FOLDERS) {
                return remote.post(route::SIDEBAR_FOLDERS_ACTIONS, action, decode_sidebar_layout);
            }
            if action["type"] == "nest" || (action["type"] == "create" && action.get("parentId").is_some()) {
                return Err(Failure::text(texts::SIDEBAR_FOLDERS_UNSUPPORTED));
            }
            remote.post(route::SIDEBAR_LAYOUT_ACTIONS, action, decode_sidebar_layout)
        }),
        "agent:sidebar-pins:get" => remote.checked(
            capability::SIDEBAR_PINS,
            texts::SIDEBAR_PINS_UNSUPPORTED,
            route::SIDEBAR_PINS,
            json!({}),
            decode_sidebar_pins,
        ),
        "agent:sidebar-pins:set" | "agent:sidebar-pins:seed" => {
            decoded(parse_set_sidebar_pins_input, &payload).and_then(|_| {
                let path = if method.ends_with(":set") { route::SIDEBAR_PINS_SET } else { route::SIDEBAR_PINS_SEED };
                // `{ items: value.items.map((pin) => ({ kind: pin.kind, id: pin.id })) }`.
                let items: Vec<Value> = payload["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|pin| json!({ "kind": pin["kind"], "id": pin["id"] }))
                    .collect();
                let body = json!({ "items": items });
                remote.checked(capability::SIDEBAR_PINS, texts::SIDEBAR_PINS_UNSUPPORTED, path, body, decode_sidebar_pins)
            })
        }
        "agent:hidden:list" => {
            if !remote.supports(capability::AGENT_HIDDEN) {
                Ok(json!({ "agents": [] }))
            } else {
                remote.post(route::HIDDEN_AGENTS, json!({}), decode_hidden_agents)
            }
        }
        "agent:hidden:set" => decoded(parse_set_agent_hidden, &payload).and_then(|_| {
            let body = json!({ "agentId": payload["agentId"], "hidden": payload["hidden"] });
            let (refusal, path) = (texts::AGENT_HIDE_UNSUPPORTED, route::HIDDEN_AGENTS_SET);
            remote.checked(capability::AGENT_HIDDEN, refusal, path, body, decode_hidden_agents)
        }),
        // `remoteServers.notificationLevels(serverId)` and `.setAgentNotificationLevel(serverId, input)`: the server
        // client keeps the levels (capability, cache and fallback are its own).
        "agent:notification-levels:list" => wait(remote.servers.notification_levels(&server)).map_err(Failure::from),
        "agent:notification-levels:set" => decoded(parse_set_agent_notification_level, &payload).and_then(|input| {
            let level = input.level.as_deref();
            wait(remote.servers.set_agent_notification_level(&server, &input.agent_id, level)).map_err(Failure::from)
        }),
        _ => return None,
    })
}

/// [`answer`] as the bridge answers a call: `None` for the local server (the group's own handler answers it).
pub async fn call(services: AppServices, method: String, params: Value) -> Option<Result<Value, RpcError>> {
    let outcome = tokio::task::spawn_blocking(move || answer(&services, &method, &params)).await;
    match outcome {
        Ok(answer) => answer.map(|outcome| outcome.map_err(Failure::into_rpc)),
        Err(error) => Some(Err(RpcError::internal(format!("The remote agent task failed: {error}")))),
    }
}

// ---- request bodies ------------------------------------------------------------------------------------------------

/// The object that `parseSidebarFolderAction` gives (the payload is already accepted): the action's own fields only,
/// in the same form.
fn folder_action(payload: &Value) -> Value {
    let field = |name: &str| payload.get(name).cloned().unwrap_or(Value::Null);
    let mut action = Map::new();
    let kind = payload["type"].as_str().unwrap_or_default();
    action.insert("type".to_owned(), json!(kind));
    let mut copy = |name: &str| {
        action.insert(name.to_owned(), field(name));
    };
    match kind {
        "nest" => ["sectionId", "parentId", "beforeSectionId"].into_iter().for_each(&mut copy),
        "create" => {
            copy("name");
            for optional in ["agentId", "parentId"] {
                if payload.get(optional).is_some() {
                    copy(optional);
                }
            }
        }
        "rename" => ["sectionId", "name"].into_iter().for_each(&mut copy),
        "delete" => copy("sectionId"),
        "move" => {
            ["sectionId", "direction"].into_iter().for_each(&mut copy);
            if payload.get("steps").is_some() {
                copy("steps");
            }
        }
        "assign" => ["agentId", "sectionId"].into_iter().for_each(&mut copy),
        "move-agent" => ["agentId", "sectionId", "beforeAgentId"].into_iter().for_each(&mut copy),
        _ => {}
    }
    Value::Object(action)
}

// ---- answer decoders -----------------------------------------------------------------------------------------------

type Decoded = Result<Value, String>;

/// `guardedDecoder(guard, label)` and the plain `if (!isX(value)) throw` decoders: the answer itself when accepted.
fn guarded(value: &Value, accepted: bool, message: &str) -> Decoded {
    if accepted { Ok(value.clone()) } else { Err(message.to_owned()) }
}

/// `decodeSidebarLayoutSnapshot`.
fn decode_sidebar_layout(value: &Value) -> Decoded {
    guarded(value, is_sidebar_layout_snapshot(Some(value)), "Invalid sidebar layout response.")
}

/// `isSidebarPin`: only `kind` and `id`; `kind` is `agent` or `channel`; `id` an identifier.
fn is_sidebar_pin(value: &Value) -> bool {
    value.as_object().is_some_and(|pin| {
        pin.keys().all(|key| key == "kind" || key == "id")
            && matches!(pin.get("kind").and_then(Value::as_str), Some("agent" | "channel"))
            && is_identifier(pin.get("id"))
    })
}

/// `SIDEBAR_PIN_LIMIT`.
const SIDEBAR_PIN_LIMIT: usize = 1000;

/// `isSidebarPinsSnapshot`: at most 1000 different pins and `updatedAt` (null, or a date of 1 to 64 units).
fn is_sidebar_pins_snapshot(value: &Value) -> bool {
    let Some(snapshot) = value.as_object() else { return false };
    let pins_ok = snapshot.get("items").and_then(Value::as_array).is_some_and(|items| {
        let keys: std::collections::HashSet<String> =
            items.iter().map(|pin| format!("{}:{}", pin["kind"].as_str().unwrap_or(""), pin["id"])).collect();
        items.len() <= SIDEBAR_PIN_LIMIT && items.iter().all(is_sidebar_pin) && keys.len() == items.len()
    });
    let updated = snapshot.get("updatedAt");
    pins_ok && (updated == Some(&Value::Null) || is_hidden_at(updated))
}

/// `decodeSidebarPinsFromHost`.
fn decode_sidebar_pins(value: &Value) -> Decoded {
    guarded(value, is_sidebar_pins_snapshot(value), "Invalid pinned chats response.")
}

/// `isHiddenAgentsSnapshot`: at most `INPUT_LIMITS.agents` agents, each `{ agentId, hiddenAt }` once.
fn is_hidden_agents_snapshot(value: &Value) -> bool {
    value.get("agents").and_then(Value::as_array).is_some_and(|agents| {
        let ids: std::collections::HashSet<String> = agents.iter().map(|agent| agent["agentId"].to_string()).collect();
        value.is_object()
            && agents.len() <= AGENTS_LIMIT
            && agents.iter().all(|agent| {
                agent.as_object().is_some_and(|hidden| {
                    hidden.keys().all(|key| key == "agentId" || key == "hiddenAt")
                        && is_identifier(hidden.get("agentId"))
                        && is_hidden_at(hidden.get("hiddenAt"))
                })
            })
            && ids.len() == agents.len()
    })
}

/// `decodeHiddenAgentsFromHost`.
fn decode_hidden_agents(value: &Value) -> Decoded {
    guarded(value, is_hidden_agents_snapshot(value), "Invalid hidden agents response.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::agents::memory::MemoryServers;
    use std::sync::{Arc, Mutex};

    /// Replays `crates/core/tests/fixtures/agent-remote.json` (recorded by `agent-remote-parity.test.ts` from the
    /// real `agentIpcHandlers`): each answer or error, and each call to the joined server, as TypeScript gave them.
    /// A step that [`answer`] leaves to the local path must be one that the envelope refuses there.
    #[test]
    fn the_remote_branches_do_what_the_typescript_handlers_do() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/agent-remote.json");
        let fixture: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let mut differences = Vec::new();
        let mut steps = 0;
        for (name, case) in fixture.as_object().unwrap() {
            let calls = Arc::new(Mutex::new(Vec::new()));
            let services = AppServices::not_ready();
            services.install_servers(Arc::new(MemoryServers { remote: case["remote"].clone(), calls: Arc::clone(&calls) }));
            for (index, step) in case["steps"].as_array().unwrap().iter().enumerate() {
                steps += 1;
                let channel = step["channel"].as_str().unwrap();
                let at = format!("{name}, step {index} ({channel} {})", step["params"]);
                calls.lock().unwrap().clear();
                let params = step.get("params").cloned().unwrap_or(Value::Null);
                let answer = answer(&services, channel, &params).unwrap_or_else(|| {
                    inputs::envelope(&params).map(|_| panic!("{at}: not answered, but the envelope is accepted"))
                });
                let seen = match answer {
                    Ok(value) => json!({ "ok": value }),
                    Err(failure) => json!({ "error": failure.message, "reference": failure.reference }),
                };
                let wanted = match step.get("error") {
                    Some(error) => json!({ "error": error, "reference": step["reference"] }),
                    None => json!({ "ok": step["ok"] }),
                };
                if seen != wanted {
                    differences.push(format!("{at}: outcome\n  rust:       {seen}\n  typescript: {wanted}"));
                }
                let seen_calls = Value::Array(calls.lock().unwrap().clone());
                if seen_calls != step["calls"] {
                    differences.push(format!("{at}: calls\n  rust:       {seen_calls}\n  typescript: {}", step["calls"]));
                }
            }
        }
        assert!(steps > 40, "the fixture has {steps} steps");
        assert!(differences.is_empty(), "{} differences:\n{}", differences.len(), differences.join("\n"));
    }

    /// Every route of the module is a Team API route with a codec, and the bodies that the replay sent pass it.
    #[test]
    fn the_requests_pass_the_team_api_codecs() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/agent-remote.json");
        let fixture: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        // The old `TEAM_API_ROUTES.sidebarLayout` routes have no ported body codec (`wire-schemas.json`): the
        // contract guard of the answer (`isSidebarLayoutSnapshot`) is their only check, on both sides.
        let legacy = [route::SIDEBAR_LAYOUT, route::SIDEBAR_LAYOUT_ACTIONS];
        let mut refused = Vec::new();
        for case in fixture.as_object().unwrap().values() {
            for step in case["steps"].as_array().unwrap() {
                for call in step["calls"].as_array().unwrap() {
                    let Some(request) = call.get("request") else { continue };
                    let path = request[1].as_str().unwrap();
                    if legacy.contains(&path) {
                        continue;
                    }
                    let Some(codec) = codebot_team::wire::route_codec(path) else {
                        refused.push(format!("{path}: no codec"));
                        continue;
                    };
                    let body = request[2].get("body").cloned().unwrap_or(Value::Null);
                    if request[2].is_object() && let Err(error) = codec.decode_request(&body) {
                        refused.push(format!("{path} {body}: {error}"));
                    }
                }
            }
        }
        // The answers that the replay accepts are answers that the codecs accept.
        let answers = fixture["joined servers"]["remote"]["answers"].as_object().unwrap();
        for (path, answer) in answers.iter().filter(|(path, _)| !legacy.contains(&path.as_str())) {
            match codebot_team::wire::route_codec(path) {
                None => refused.push(format!("{path}: no codec")),
                Some(codec) => {
                    if let Err(error) = codec.decode_response(200, answer) {
                        refused.push(format!("{path} answer: {error:?}"));
                    }
                }
            }
        }
        assert!(refused.is_empty(), "{}", refused.join("\n"));
    }

    #[test]
    fn the_folder_action_keeps_only_the_fields_of_its_type() {
        let action = folder_action(&json!({ "type": "create", "name": "N", "parentId": "p", "x": 1 }));
        assert_eq!(action, json!({ "type": "create", "name": "N", "parentId": "p" }));
        let action = folder_action(&json!({ "type": "move", "sectionId": "s", "direction": "up", "steps": 2 }));
        assert_eq!(action, json!({ "type": "move", "sectionId": "s", "direction": "up", "steps": 2 }));
        let action = folder_action(&json!({ "type": "assign", "agentId": "a", "sectionId": null, "name": "x" }));
        assert_eq!(action, json!({ "type": "assign", "agentId": "a", "sectionId": null }));
    }

    #[test]
    fn the_decoders_refuse_what_the_contract_guards_refuse() {
        let pins = json!({ "items": [{ "kind": "agent", "id": "a1" }], "updatedAt": null });
        assert!(decode_sidebar_pins(&pins).is_ok());
        let twice = json!({ "items": [{ "kind": "agent", "id": "a1" }, { "kind": "agent", "id": "a1" }], "updatedAt": null });
        assert!(decode_sidebar_pins(&twice).is_err());
        let extra = json!({ "items": [{ "kind": "agent", "id": "a1", "x": 1 }], "updatedAt": null });
        assert!(decode_sidebar_pins(&extra).is_err());
        assert!(decode_sidebar_pins(&json!({ "items": [], "updatedAt": "nope" })).is_err());
        let hidden = json!({ "agents": [{ "agentId": "a1", "hiddenAt": "2026-01-01T00:00:00Z" }] });
        assert!(decode_hidden_agents(&hidden).is_ok());
        assert!(decode_hidden_agents(&json!({ "agents": [{ "agentId": "a1" }] })).is_err());
    }
}
