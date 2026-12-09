//! The sidecar registers every service group, and the renderer filter hides main-process names.
use codebot_core::domain_endpoints::renderer_may_call;
use codebot_core::{Services, ServicesConfig};

#[tokio::test]
async fn registry_has_every_group() {
    let services = Services::register_with(ServicesConfig::with_shared_folders(vec![]));
    let methods = services.registry.methods();
    for prefix in ["explorer:", "catalog:", "os:", "runtime:", "workflows:", "services:"] {
        assert!(methods.iter().any(|m| m.starts_with(prefix)), "no {prefix} methods");
    }
    // `db:*` stays unregistered while every CODEBOT_RUST_DB_<AREA> switch is off.
    if ["MEMORY", "ROSTER", "USAGE", "THREADS"].iter().all(|a| std::env::var_os(format!("CODEBOT_RUST_DB_{a}")).is_none()) {
        assert!(!methods.iter().any(|m| m.starts_with("db:")));
    }
    let visible: Vec<_> = methods.iter().filter(|m| renderer_may_call(m)).collect();
    // Nothing internal reaches the renderer: no db, runtime or os name (this includes every os:* method).
    assert!(visible.iter().all(|m| !["db:", "runtime:", "os:"].iter().any(|p| m.starts_with(p))));
    assert!(methods.iter().filter(|m| m.starts_with("os:")).all(|m| !renderer_may_call(m)));
    assert!(!renderer_may_call("db:memory.list"));
    // Only the app IPC groups stay visible (explorer, workspace); every internal helper group is hidden.
    assert!(visible.iter().any(|m| m.starts_with("explorer:")));
    assert!(visible.iter().all(|m| !["catalog:", "workflows:", "services:", "team:"].iter().any(|p| m.starts_with(p))));
}
