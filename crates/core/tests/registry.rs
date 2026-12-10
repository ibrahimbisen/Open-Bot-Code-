//! The sidecar registers every service group (Velm included), and the renderer filter hides main-process names.
use codebot_core::domain_endpoints::renderer_may_call;
use codebot_core::{Services, ServicesConfig};

#[tokio::test]
async fn registry_has_every_group() {
    let services = Services::register_with(ServicesConfig::with_shared_folders(vec![]));
    let methods = services.registry.methods();
    for prefix in [
        "explorer:",
        "catalog:",
        "os:",
        "runtime:",
        "workflows:",
        "services:",
        "team:",
        "messaging:",
        "whatsapp:",
        "velm:",
    ] {
        assert!(methods.iter().any(|m| m.starts_with(prefix)), "no {prefix} methods");
    }
    // `db:*` stays unregistered while every CODEBOT_RUST_DB_<AREA> switch is off.
    if !codebot_db::endpoints::Areas::from_env().any() {
        assert!(!methods.iter().any(|m| m.starts_with("db:")));
    }
    let visible: Vec<_> = methods.iter().filter(|m| renderer_may_call(m)).collect();
    // Nothing internal reaches the renderer: no db, runtime or os name (this includes every os:* method).
    assert!(visible.iter().all(|m| !["db:", "runtime:", "os:"].iter().any(|p| m.starts_with(p))));
    assert!(methods.iter().filter(|m| m.starts_with("os:")).all(|m| !renderer_may_call(m)));
    assert!(!renderer_may_call("db:memory.list"));
    // Only the app IPC channels stay visible (the explorer and Velm groups); every internal helper group is hidden, and
    // so are the workspace internals (local servers start processes, ports open sockets).
    assert!(visible.iter().any(|m| m.starts_with("explorer:")));
    assert!(visible.iter().all(|m| m.starts_with("explorer:") || m.starts_with("velm:")), "{visible:?}");
    assert!(
        visible.iter().all(|m| !codebot_core::domain_endpoints::MAIN_ONLY_PREFIXES.iter().any(|p| m.starts_with(p)))
    );
    assert!(methods.iter().any(|m| m == "workspace:local-server.start"));
    assert!(!renderer_may_call("workspace:local-server.start"));
    // The local server processes (they start programs) are registered for the main process only, and their output
    // events never reach a renderer.
    for name in codebot_workspace::children::METHODS {
        assert!(methods.iter().any(|m| m == name), "{name} not registered");
        assert!(!renderer_may_call(name), "{name} must stay hidden from the renderer");
    }
    for event in [codebot_workspace::children::LINE_EVENT, codebot_workspace::children::EXIT_EVENT] {
        assert!(!codebot_core::domain_endpoints::renderer_may_receive(event), "{event} must stay in the main process");
    }
    // Every allowed name is really registered; the app's preference channels need a data folder (the next test).
    for name in codebot_core::domain_endpoints::RENDERER_METHODS {
        if codebot_core::app_prefs::METHODS.contains(name) {
            assert!(!methods.iter().any(|m| m == name), "{name} is registered without a data folder");
            continue;
        }
        assert!(methods.iter().any(|m| m == name), "{name} is allowed but not registered");
    }
}

/// With a data folder (the Tauri app), the app's preference channels are registered too: every allowed name is.
#[tokio::test]
async fn with_a_data_folder_every_allowed_name_is_registered() {
    let data = tempfile::tempdir().unwrap();
    let services =
        Services::register_with(ServicesConfig::with_shared_folders(vec![]).with_user_data(data.path().to_path_buf()));
    let methods = services.registry.methods();
    for name in codebot_core::domain_endpoints::RENDERER_METHODS {
        assert!(methods.iter().any(|m| m == name), "{name} is allowed but not registered");
    }
}

/// The Bitwarden host (`codebot_services::bw_host::METHODS`, 8 names) is registered for the main process only, and its
/// events (`services:bw.changed`, `services:bw.log`, `services:bw.keyFileMade`) never reach a renderer.
#[tokio::test]
async fn every_bitwarden_host_method_is_registered_and_hidden() {
    use codebot_services::bw_host::{EVENT_PREFIX, METHODS};
    assert_eq!(METHODS.len(), 8, "{METHODS:?}");
    let services = Services::register_with(ServicesConfig::with_shared_folders(vec![]));
    let methods = services.registry.methods();
    for name in METHODS {
        assert!(methods.iter().any(|m| m == name), "{name} not registered");
        assert!(!renderer_may_call(name), "{name} must stay hidden from the renderer");
    }
    for event in ["changed", "log", "keyFileMade"] {
        let name = format!("{EVENT_PREFIX}{event}");
        assert!(!codebot_core::domain_endpoints::renderer_may_receive(&name), "{name} must stay in the main process");
    }
}

/// Core serves the whole catalog (`codebot_catalog::endpoints::register`): the sync functions and the two password
/// runners, all hidden from the renderer. The TS catalog adapter asks the core first (`useRustCatalog`).
#[tokio::test]
async fn every_catalog_method_is_registered_and_hidden() {
    let services = Services::register_with(ServicesConfig::with_shared_folders(vec![]));
    let methods = services.registry.methods();
    let catalog: Vec<_> = methods.iter().filter(|m| m.starts_with("catalog:")).collect();
    let expected = codebot_catalog::dispatch::METHODS.len() + codebot_catalog::endpoints::ASYNC_METHODS.len();
    assert_eq!(catalog.len(), expected, "{catalog:?}");
    for name in codebot_catalog::dispatch::METHODS.iter().chain(codebot_catalog::endpoints::ASYNC_METHODS) {
        assert!(methods.iter().any(|m| m == name), "{name} not registered");
        assert!(!renderer_may_call(name), "{name} must stay hidden from the renderer");
    }
}

#[tokio::test]
async fn messaging_methods_are_registered_hidden_and_answer() {
    use codebot_messaging::dispatch::METHODS as MESSAGING_METHODS;
    assert!(!MESSAGING_METHODS.is_empty());
    let services = Services::register_with(ServicesConfig::with_shared_folders(vec![]));
    let methods = services.registry.methods();
    // The direct-mode host names are registered and hidden as well.
    for name in codebot_messaging::host::METHODS {
        assert!(methods.iter().any(|m| m == name), "{name} not registered");
        assert!(!renderer_may_call(name), "{name} must stay hidden from the renderer");
    }
    for name in MESSAGING_METHODS {
        assert!(methods.iter().any(|m| m == name), "{name} not registered");
        assert!(!renderer_may_call(name), "{name} must stay hidden from the renderer");
        match codebot_messaging::dispatch::call(name, &serde_json::json!({})) {
            Ok(_) => {}
            Err(e) => assert_ne!(e.code, -32601, "{name}: {}", e.message),
        }
    }
}

#[tokio::test]
async fn team_methods_are_registered_and_answer() {
    use codebot_team::dispatch::METHODS as TEAM_METHODS;
    assert!(!TEAM_METHODS.is_empty());
    let services = Services::register_with(ServicesConfig::with_shared_folders(vec![]));
    let methods = services.registry.methods();
    for name in TEAM_METHODS {
        assert!(methods.iter().any(|m| m == name), "{name} not registered");
        assert!(!renderer_may_call(name), "{name} must stay hidden from the renderer");
        // Every listed name is one the team crate really answers (an unknown name is code -32601).
        match codebot_team::dispatch::call(name, &serde_json::json!({})) {
            Ok(_) => {}
            Err(e) => assert_ne!(e.code, -32601, "{name}: {}", e.message),
        }
    }
    // The egress links (core owns them, `egress_endpoints`) are registered and hidden as well.
    for name in codebot_core::egress_endpoints::METHODS {
        assert!(methods.iter().any(|m| m == name), "{name} not registered");
        assert!(!renderer_may_call(name), "{name} must stay hidden from the renderer");
    }
    let negotiated = codebot_team::dispatch::call(
        "team:protocol.negotiate",
        &serde_json::json!({"local": {"minimum": 1, "maximum": 5}, "remote": {"minimum": 3, "maximum": 9}}),
    )
    .unwrap();
    assert_eq!(negotiated["protocol"], 5);
}

#[tokio::test]
async fn velm_methods_are_registered_and_velm_stops_with_the_background() {
    let services = Services::register_with(ServicesConfig::with_shared_folders(vec![]));
    let methods = services.registry.methods();
    for name in codebot_velm_host::METHODS {
        assert!(methods.iter().any(|m| m == name), "{name} not registered");
    }
    // The renderer methods pass the shell's allow-list; folders and process control stay with the main process.
    for name in codebot_velm_host::RENDERER_METHODS {
        assert!(renderer_may_call(name), "{name} must be callable from the renderer");
    }
    for name in codebot_velm_host::MAIN_METHODS {
        assert!(!renderer_may_call(name), "{name} must stay hidden from the renderer");
    }
    // The agents' board tools: the main process and the tool routers call them, never a renderer.
    for name in codebot_velm_tools::dispatch::METHODS {
        assert!(methods.iter().any(|m| m == name), "{name} not registered");
        assert!(!renderer_may_call(name), "{name} must stay hidden from the renderer");
    }
    let velm = services.background.velm.clone();
    if std::env::var_os("CODEBOT_VELM").is_none() {
        // Off by default: the status says so and nothing starts.
        let status = velm.call("velm:status", serde_json::json!({})).await.unwrap();
        assert_eq!(status["state"], "disabled");
        assert_eq!(status["code"], "VELM_DISABLED");
        let refused = velm.call("velm:connect-info", serde_json::json!({})).await.unwrap_err();
        assert_eq!(serde_json::json!(refused.code), "VELM_DISABLED");
    }
    // The supervisor runs until the background stops; then it takes no more commands.
    velm.call("velm:stop", serde_json::json!({ "flush": false })).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), services.background.shutdown())
        .await
        .expect("the background stops in time");
    let after = velm.call("velm:stop", serde_json::json!({ "flush": false })).await.unwrap_err();
    assert_eq!(serde_json::json!(after.code), "VELM_SHUTTING_DOWN");
}
