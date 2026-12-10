use super::*;
use crate::domain_endpoints::{
    RENDERER_METHODS, contract_event_channels, contract_file, contract_request_channels,
    renderer_may_receive as any_event,
};
use crate::{Services, ServicesConfig};
use std::collections::{BTreeMap, BTreeSet};

/// The groups of `IPC_ENDPOINTS` in their order, each with its request and event channels and its scoped requests.
struct ContractGroup {
    requests: BTreeSet<String>,
    events: BTreeSet<String>,
    scoped: BTreeSet<String>,
}

fn contract_groups() -> (Vec<String>, BTreeMap<String, ContractGroup>) {
    let contract = std::fs::read_to_string(contract_file()).unwrap();
    let start = contract.find("export const IPC_ENDPOINTS = {").expect("IPC_ENDPOINTS");
    let body = &contract[start..];
    let body = &body[..body.find("\n};").expect("the end of IPC_ENDPOINTS")];
    let mut order = Vec::new();
    let mut groups = BTreeMap::new();
    let lines: Vec<(usize, &str)> = body.match_indices('\n').map(|(at, _)| (at + 1, &body[at + 1..])).collect();
    for (index, (at, rest)) in lines.iter().enumerate() {
        let line = rest.split('\n').next().unwrap_or_default();
        let Some(name) = line.strip_prefix("  ").and_then(|line| line.strip_suffix(": {")) else { continue };
        if !name.chars().all(char::is_alphanumeric) {
            continue;
        }
        let end = lines[index..]
            .iter()
            .find(|(_, rest)| rest.starts_with("  },"))
            .map(|(end, _)| *end)
            .expect("the end of a group");
        let block = &body[*at..end];
        let requests = contract_request_channels(block);
        let scoped = requests
            .iter()
            .filter(|channel| {
                let call = format!("(\"{channel}\")");
                let at = block.find(&call).unwrap();
                let from = block[..at].rfind(",\n").max(block[..at].rfind("{\n")).unwrap_or(0);
                block[from..at].contains("scopedRequest") || block[from..at].contains("scopedQuery")
            })
            .cloned()
            .collect();
        order.push(name.to_owned());
        groups.insert(name.to_owned(), ContractGroup { requests, events: contract_event_channels(block), scoped });
    }
    (order, groups)
}

fn snake(name: &str) -> String {
    name.chars().fold(String::new(), |mut out, c| {
        if c.is_ascii_uppercase() {
            out.push('_');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
        out
    })
}

#[test]
fn every_module_is_in_the_table_once_in_the_order_of_the_contract() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/channels");
    let mut files: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter_map(|name| name.strip_suffix(".rs").map(str::to_owned))
        .filter(|name| name != "mod" && name != "tests")
        .collect();
    files.sort();
    let mut modules: Vec<String> = GROUPS.iter().map(|group| snake(group.name)).collect();
    modules.sort();
    assert_eq!(modules, files, "one module file per entry of GROUPS");
    let names: Vec<&str> = GROUPS.iter().map(|group| group.name).collect();
    let (order, _) = contract_groups();
    let in_order: Vec<&str> = order.iter().map(String::as_str).filter(|name| names.contains(name)).collect();
    assert_eq!(names, in_order, "GROUPS is in the order of IPC_ENDPOINTS, each group once");
    assert_eq!(order.len(), 71, "the contract has {} groups; check the groups without a module", order.len());
}

#[test]
fn every_name_is_a_channel_of_the_contract() {
    let (_, contract) = contract_groups();
    let all_events: BTreeSet<&String> = contract.values().flat_map(|group| &group.events).collect();
    for group in GROUPS {
        let own = contract.get(group.name).unwrap_or_else(|| panic!("{} is not a group of IPC_ENDPOINTS", group.name));
        for channel in group.requests {
            assert!(own.requests.contains(*channel), "{channel} is not a request of IPC_ENDPOINTS.{}", group.name);
        }
        for channel in group.remote {
            assert!(group.requests.contains(channel), "{channel} of `remote` is not in `requests` of {}", group.name);
            assert!(own.scoped.contains(*channel), "{channel} is not a scoped request");
        }
        // A group may send an event of another group (memories send `agent:event`).
        for event in group.events {
            assert!(all_events.contains(&event.to_string()), "{event} is not an event of IPC_ENDPOINTS");
        }
    }
}

#[tokio::test]
async fn no_request_is_in_two_places_or_an_internal_method() {
    let mut seen = BTreeSet::new();
    for group in GROUPS {
        for channel in group.requests {
            assert!(seen.insert(*channel), "{channel} is in two groups");
            assert!(!RENDERER_METHODS.contains(channel), "{channel} is also in RENDERER_METHODS");
        }
    }
    // The sidecar of the Electron app registers every internal method and no group.
    let sidecar: BTreeSet<String> = Services::register_with(ServicesConfig::with_shared_folders(Vec::new()))
        .registry
        .methods()
        .into_iter()
        .collect();
    for channel in &seen {
        assert!(!sidecar.contains(*channel), "{channel} is also an internal method");
    }
}

#[tokio::test]
async fn the_app_answers_every_request_of_the_lists() {
    let folder = tempfile::tempdir().unwrap();
    let services = Services::register_with(
        ServicesConfig::with_shared_folders(Vec::new()).with_user_data(folder.path().to_path_buf()),
    );
    let methods: BTreeSet<String> = services.registry.methods().into_iter().collect();
    for group in GROUPS {
        for channel in group.requests {
            assert!(methods.contains(*channel), "{channel} of {} is not registered", group.name);
            assert!(crate::domain_endpoints::renderer_may_call(channel), "{channel} is not allowed");
            assert_eq!(group_of(channel).map(|found| found.name), Some(group.name));
        }
        for event in group.events {
            assert!(any_event(event), "{event} does not reach the renderer");
        }
    }
    for channel in ["db:init", "runtime:planContinuation.init", "os:secrets.keyring.get", "workflows:cron.next"] {
        assert!(!renderer_may_call(channel) && !routes_remote(channel), "{channel}");
    }
}

#[tokio::test]
async fn the_stop_steps_run_once_in_the_teardown_order() {
    let teardown = Teardown::default();
    let ran = Arc::new(Mutex::new(Vec::new()));
    for (order, name) in [(90.0, "host"), (60.0, "remote servers"), (115.0, "account"), (60.0, "second at 60")] {
        let ran = Arc::clone(&ran);
        teardown.add(order, name, Box::new(move || Box::pin(async move { ran.lock().unwrap().push(name) })));
    }
    assert_eq!(teardown.len(), 4);
    teardown.run().await;
    teardown.run().await;
    assert_eq!(*ran.lock().unwrap(), ["remote servers", "second at 60", "host", "account"]);
    assert!(teardown.is_empty());
}

#[tokio::test]
async fn only_declared_events_reach_the_renderer_and_shutdown_runs_the_steps() {
    let folder = tempfile::tempdir().unwrap();
    let services = Services::register_with(
        ServicesConfig::with_shared_folders(Vec::new()).with_user_data(folder.path().to_path_buf()),
    );
    let sent = Arc::new(Mutex::new(Vec::new()));
    let record = Arc::clone(&sent);
    let emit: Emit = Arc::new(move |event, payload| record.lock().unwrap().push((event, payload)));
    let preferences = services.background.app.clone().expect("the app's preference files");
    let context = Context::new(
        folder.path().to_path_buf(),
        None,
        Arc::new(MainDb::new(Some(folder.path().to_path_buf()))),
        preferences,
        services.background.clone(),
        Some(emit),
    );
    context.emit("app:language-preference", serde_json::json!({ "language": "en" }));
    context.emit("runtime:host.call", serde_json::json!({}));
    assert_eq!(sent.lock().unwrap().len(), 1);
    assert_eq!(sent.lock().unwrap()[0].0, "app:language-preference");
    let stopped = Arc::new(Mutex::new(false));
    let flag = Arc::clone(&stopped);
    context.on_shutdown(60.0, "test", move || async move { *flag.lock().unwrap() = true });
    services.background.shutdown().await;
    assert!(*stopped.lock().unwrap(), "the core's shutdown runs the groups' stop steps");
}
