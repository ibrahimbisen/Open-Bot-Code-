//! `withCustomAgentRuntimeRemoval` (`src/backend/agent/provider-runtime.ts`): while a custom agent's files are removed
//! the ACP runtime is held and refuses work with `registryRemoveBusy`; afterwards it works again, and a failure of the
//! operation comes back unchanged.
use codebot_agent_host::host::HostHooks;
use codebot_agent_host::providers::runtime::{ProviderError, ProviderRuntimeOptions};
use codebot_agent_host::{AgentHost, AgentHostConfig};
use codebot_app_services::AppServices;
use codebot_db::endpoints::MainDb;
use std::sync::Arc;

const BUSY: &str = "Wait for the agent installation and active ACP work to finish before you remove it.";

fn open(folder: &std::path::Path) -> Arc<AgentHost> {
    AgentHost::with_hooks(
        AgentHostConfig {
            user_data: folder.join("userData"),
            home: folder.join("home"),
            app_version: "0.0.0".into(),
            db: Arc::new(MainDb::new(None)),
            services: AppServices::not_ready(),
        },
        HostHooks { providers: ProviderRuntimeOptions::default(), ..HostHooks::default() },
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_acp_runtime_is_held_while_the_removal_runs() {
    let folder = tempfile::tempdir().unwrap();
    let host = open(folder.path());
    let providers = Arc::clone(host.providers());
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (inside, log) = (Arc::clone(&providers), Arc::clone(&seen));
    let outcome = providers
        .with_custom_agent_runtime_removal(move || {
            Box::pin(async move {
                let first = inside.require_ready_client("acp").err().map(|error| error.message());
                let second = inside.ensure_provider("acp").await.err().map(|error| error.message());
                let third = Some(format!("replacing {}", inside.is_replacing_cli("acp")));
                log.lock().unwrap().extend([first, second, third]);
                Ok(7)
            })
        })
        .await;
    assert_eq!(outcome, Ok(7));
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen, vec![Some(BUSY.to_owned()), Some(BUSY.to_owned()), Some("replacing true".to_owned())]);
    assert!(!providers.is_replacing_cli("acp"));
    // Released: the runtime answers with its own errors again, not the removal text.
    let after = providers.require_ready_client("acp").err().map(|error| error.message());
    assert_ne!(after.as_deref(), Some(BUSY));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_removal_releases_the_runtime_and_keeps_its_error() {
    let folder = tempfile::tempdir().unwrap();
    let host = open(folder.path());
    let providers = Arc::clone(host.providers());
    let outcome: Result<(), ProviderError> = providers
        .with_custom_agent_runtime_removal(|| Box::pin(async { Err(ProviderError::Other("The files stayed.".into())) }))
        .await;
    assert_eq!(outcome, Err(ProviderError::Other("The files stayed.".into())));
    assert!(!providers.is_replacing_cli("acp"));
    assert_ne!(providers.require_ready_client("acp").err().map(|error| error.message()).as_deref(), Some(BUSY));
}
