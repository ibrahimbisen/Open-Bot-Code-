//! `AgentService::save_custom_provider_settings` on the host: the call goes to the app's `customProviderChanges.save`
//! (the provider context) with the input as it is, and its answer or failure comes back; an app that has not set it
//! answers "not ready".
use codebot_agent_host::host::HostHooks;
use codebot_agent_host::providers::runtime::ProviderRuntimeOptions;
use codebot_agent_host::providers::{BoxFuture, ProviderContext};
use codebot_agent_host::{AgentHost, AgentHostConfig};
use codebot_app_services::{AgentService, AppServices};
use codebot_db::endpoints::MainDb;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

struct Saves(Mutex<Vec<Value>>);

impl ProviderContext for Saves {
    fn save_custom_provider(&self, input: Value) -> BoxFuture<Result<Value, String>> {
        let exists = input["id"] == "taken";
        self.0.lock().unwrap().push(input);
        Box::pin(async move {
            if exists { Err("A custom provider with this id already exists.".to_owned()) } else { Ok(json!({ "providers": [], "restart": "not-running" })) }
        })
    }
}

fn host(folder: &std::path::Path) -> Arc<AgentHost> {
    let hooks = HostHooks { providers: ProviderRuntimeOptions::default(), ..HostHooks::default() };
    AgentHost::with_hooks(
        AgentHostConfig {
            user_data: folder.join("userData"),
            home: folder.join("home"),
            app_version: "0.0.0".into(),
            db: Arc::new(MainDb::new(None)),
            services: AppServices::not_ready(),
        },
        hooks,
    )
}

#[tokio::test]
async fn the_host_saves_a_custom_provider_through_the_app() {
    let folder = tempfile::tempdir().unwrap();
    let host = host(folder.path());
    let input = json!({ "id": "local-llm", "name": "Local", "baseUrl": "http://localhost:1", "apiKey": null, "models": [], "headers": [] });
    let refused = host.save_custom_provider_settings(input.clone()).await.unwrap_err();
    assert_eq!(refused.message, "This part of the app is not ready yet.");
    let saves = Arc::new(Saves(Mutex::default()));
    host.providers().set_context(saves.clone());
    let saved = host.save_custom_provider_settings(input.clone()).await.unwrap();
    assert_eq!(saved, json!({ "providers": [], "restart": "not-running" }));
    assert_eq!(saves.0.lock().unwrap()[0], input, "the input goes unchanged: no key, no headers");
    let taken = host.save_custom_provider_settings(json!({ "id": "taken" })).await.unwrap_err();
    assert_eq!(taken.message, "A custom provider with this id already exists.");
}
