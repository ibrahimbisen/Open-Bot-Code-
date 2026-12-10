//! The apply of the app settings in a transfer file (`#applyProviders` and `#applyLayout` of
//! `instance-transfer-service.ts`). Nothing secret comes back from a file: custom providers are saved without a
//! key (`apiKey: null`, no headers), MCP servers are saved turned off with an empty `id`, and custom agents (they run
//! a command) are never created, only named in a warning.
use std::collections::HashSet;

use codebot_app_catalog::agent_text::source_text;
use codebot_app_services::AgentService;
use serde_json::{Map, Value, json};

fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

const UNREADABLE_PROVIDERS: &str = "Custom providers";
const UNREADABLE_AGENTS: &str = "Custom agents";
const UNREADABLE_MCP: &str = "MCP servers";
const UNREADABLE: &str = "The saved list could not be read, so nothing was imported over it.";

fn named(name: &str, reason: &str) -> String {
    source_text("error.import.transferSettingSkipped", &[("name", name), ("reason", reason)])
}

fn is_integer_in(value: Option<&Value>, low: i64, high: i64) -> bool {
    value.is_some_and(|value| match (value.as_i64(), value.as_f64()) {
        (Some(number), _) => (low..=high).contains(&number),
        (None, Some(number)) => number.fract() == 0.0 && number >= low as f64 && number <= high as f64,
        _ => false,
    })
}

/// `isOrderedSubset(known, value)`: not empty, each item known and after the one before.
fn ordered_subset(known: &[&str], value: &Value) -> bool {
    let Some(items) = value.as_array().filter(|items| !items.is_empty()) else { return false };
    let mut previous: Option<usize> = None;
    for item in items {
        let Some(index) = item.as_str().and_then(|name| known.iter().position(|candidate| *candidate == name)) else {
            return false;
        };
        if previous.is_some_and(|before| index <= before) {
            return false;
        }
        previous = Some(index);
    }
    true
}

fn empty_or_subset(known: &[&str], value: Option<&Value>) -> bool {
    value.is_some_and(|value| value.as_array().is_some_and(Vec::is_empty) || ordered_subset(known, value))
}

const EFFORTS: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];
const INPUTS: [&str; 2] = ["image", "pdf"];

/// One model of `saveCustomProvider`: the options that are not valid values are left out.
fn provider_model(model: &Value) -> Value {
    let mut out = Map::new();
    out.insert("id".to_owned(), model["id"].clone());
    out.insert("name".to_owned(), model["name"].clone());
    if is_integer_in(model.get("contextWindow"), 1_024, 100_000_000) {
        out.insert("contextWindow".to_owned(), model["contextWindow"].clone());
    }
    if is_integer_in(model.get("maxOutput"), 256, 1_000_000) {
        out.insert("maxOutput".to_owned(), model["maxOutput"].clone());
    }
    if empty_or_subset(&EFFORTS, model.get("reasoningEfforts")) {
        out.insert("reasoningEfforts".to_owned(), model["reasoningEfforts"].clone());
    }
    if empty_or_subset(&INPUTS, model.get("inputs")) {
        out.insert("inputs".to_owned(), model["inputs"].clone());
    }
    Value::Object(out)
}

/// The input of the port's `saveCustomProvider` for a provider of the file: no key, no headers.
pub fn provider_input(provider: &Value) -> Value {
    let models: Vec<Value> = provider["models"].as_array().into_iter().flatten().map(provider_model).collect();
    let mut input = json!({
        "id": provider["id"], "name": provider["name"], "baseUrl": provider["baseUrl"],
        "apiKey": null, "models": models, "headers": [],
    });
    if matches!(provider.get("harness").and_then(Value::as_str), Some("opencode" | "pi")) {
        input["harness"] = provider["harness"].clone();
    }
    input
}

/// `#applyProviders(settings, warnings)`.
pub async fn apply_providers(agents: &dyn AgentService, settings: &Value, warnings: &mut Vec<String>) {
    let cleared: HashSet<&str> = settings["cleared"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let list = |key: &str| settings[key].as_array().cloned().unwrap_or_default();

    // A list that cannot be read is not an empty list: the step is left out (nothing is saved over what may be
    // there) and one warning says so.
    let known: Option<HashSet<String>> = agents
        .custom_providers()
        .await
        .map(|list| list.iter().map(|provider| str_of(provider, "id").to_owned()).collect())
        .ok();
    if known.is_none() && !list("customProviders").is_empty() {
        warnings.push(named(UNREADABLE_PROVIDERS, UNREADABLE));
    }
    for provider in list("customProviders") {
        let Some(known) = &known else { break };
        if known.contains(str_of(&provider, "id")) {
            continue;
        }
        let name = str_of(&provider, "name");
        match agents.save_custom_provider_settings(provider_input(&provider)).await {
            Err(error) => warnings.push(named(name, &error.message)),
            Ok(_) => {
                if provider["needsApiKey"].as_bool().unwrap_or(false) || provider["needsApiKey"].as_str().is_some_and(|text| !text.is_empty()) {
                    warnings.push(source_text("error.import.transferProviderKey", &[("name", name)]));
                }
                if cleared.contains(name) {
                    warnings.push(source_text("error.import.transferValuesCleared", &[("name", name)]));
                }
            }
        }
    }

    let known: Option<HashSet<String>> = agents
        .custom_agents()
        .await
        .map(|list| list.iter().map(|agent| str_of(agent, "id").to_owned()).collect())
        .ok();
    if known.is_none() && !list("customAgents").is_empty() {
        warnings.push(named(UNREADABLE_AGENTS, UNREADABLE));
    }
    for agent in list("customAgents") {
        let Some(known) = &known else { break };
        if known.contains(str_of(&agent, "id")) {
            continue;
        }
        let name = str_of(&agent, "name");
        let parts: Vec<&str> = std::iter::once(str_of(&agent, "command"))
            .chain(agent["args"].as_array().into_iter().flatten().filter_map(Value::as_str))
            .collect();
        warnings.push(source_text("error.import.transferCustomAgentCommand", &[("name", name), ("command", &parts.join(" "))]));
        let names: Vec<&str> = agent["envNames"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if !names.is_empty() {
            warnings.push(source_text("error.import.transferAgentEnv", &[("name", name), ("names", &names.join(", "))]));
        }
    }

    let known: Option<HashSet<String>> = agents
        .list_mcp_servers()
        .await
        .map(|list| list.iter().map(|server| str_of(server, "name").to_lowercase()).collect())
        .ok();
    if known.is_none() && !list("mcpServers").is_empty() {
        warnings.push(named(UNREADABLE_MCP, UNREADABLE));
    }
    for server in list("mcpServers") {
        let Some(known) = &known else { break };
        let name = str_of(&server, "name");
        if known.contains(&name.to_lowercase()) {
            continue;
        }
        let mut input = server.clone();
        input["id"] = json!("");
        input["enabled"] = json!(false);
        match agents.save_mcp_server(input).await {
            Err(error) => warnings.push(named(name, &error.message)),
            Ok(_) => warnings.push(source_text("error.import.transferMcpValues", &[("name", name)])),
        }
    }
}

/// `#applyLayout(settings, agentIds, routineIds, warnings)`: the sidebar sections, the routine flows and the flow
/// positions, with the ids of the agents and routines that were made.
pub async fn apply_layout(
    agents: &dyn AgentService,
    settings: &Value,
    agent_ids: &std::collections::HashMap<String, String>,
    routine_ids: &std::collections::HashMap<String, String>,
    warnings: &mut Vec<String>,
) -> Result<(), String> {
    let mut layout = agents.sidebar_layout().await.map_err(|error| error.message)?;
    let sections_of = |layout: &Value| -> Vec<(String, String)> {
        layout["sections"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|section| (str_of(section, "id").to_owned(), str_of(section, "name").to_owned()))
            .collect()
    };
    for section in settings["sidebarSections"].as_array().into_iter().flatten() {
        let members: Vec<&String> = section["agentKeys"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|key| agent_ids.get(key))
            .collect();
        if members.is_empty() {
            continue;
        }
        let name = str_of(section, "name");
        let find = |layout: &Value| sections_of(layout).into_iter().find(|(_, candidate)| candidate.to_lowercase() == name.to_lowercase());
        let mut target = find(&layout);
        if target.is_none() {
            let before: HashSet<String> = sections_of(&layout).into_iter().map(|(id, _)| id).collect();
            match agents.mutate_sidebar_layout(json!({ "type": "create", "name": name })).await {
                Err(error) => {
                    warnings.push(named(name, &error.message));
                    continue;
                }
                Ok(created) => {
                    layout = created;
                    target = sections_of(&layout).into_iter().find(|(id, _)| !before.contains(id));
                }
            }
        }
        let Some((section_id, _)) = target else { continue };
        for agent_id in members {
            if let Ok(assigned) =
                agents.mutate_sidebar_layout(json!({ "type": "assign", "agentId": agent_id, "sectionId": section_id })).await
            {
                layout = assigned;
            }
        }
    }

    for link in settings["routineFlows"].as_array().into_iter().flatten() {
        let routine = routine_ids.get(str_of(link, "routineKey"));
        let from = agent_ids.get(str_of(link, "fromAgentKey"));
        let to = agent_ids.get(str_of(link, "toAgentKey"));
        let (Some(routine), Some(from), Some(to)) = (routine, from, to) else { continue };
        let input = json!({ "routineId": routine, "fromAgentId": from, "toAgentId": to, "instruction": link["instruction"] });
        if let Err(error) = agents.connect_routine_flow(input).await {
            warnings.push(source_text("error.import.transferRoutineFlowSkipped", &[("reason", &error.message)]));
        }
    }

    for position in settings["routineFlowPositions"].as_array().into_iter().flatten() {
        let node = str_of(position, "nodeKey");
        // `nodeKey.split(":", 2)`: the first two pieces, the rest is dropped.
        let mut pieces = node.split(':');
        let (kind, key) = (pieces.next().unwrap_or_default(), pieces.next().unwrap_or_default());
        let id = match kind {
            "agent" => agent_ids.get(key),
            "routine" => routine_ids.get(key),
            _ => None,
        };
        let (Some(agent_id), Some(id)) = (agent_ids.get(str_of(position, "agentKey")), id) else { continue };
        let _ = agents
            .save_routine_flow_position(json!({ "agentId": agent_id, "nodeKey": format!("{kind}:{id}"), "x": position["x"], "y": position["y"] }))
            .await;
    }
    Ok(())
}
