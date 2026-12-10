//! The app's values behind the agent host's thread options (`codebot_agent_host::engine_routes::thread_ports`,
//! AGENT-ENGINES), owner CORE3. Electron passes them to the agent service in `src/main/application-services.ts`:
//! `replyRule: () => replyRule.rule()`, `workingStyle: () => workingStyle.get().style` (PREFS's stores, `crate::prefs`),
//! and to the agent store `agentDefaults: () => agentDefaults.get()` (the app's agent defaults preference).
//! RT-WIRE3's `channels::agent::host` calls [`connect`] once the host is made.
//!
//! Not set here yet (the host answers as an app without a value): `responseStyle` (the server personality store),
//! `skillLearning` (the skill learning store) and `computerUseInputRefused` (the Wayland computer-use driver) have no
//! Rust store; the other names of `OPTION_SOURCES` belong to other streams (AGENT-ATTN, CONN, AGENT-PROV, RT-WIRE3).
use std::sync::Arc;

use codebot_agent_host::AgentHost;
use codebot_agent_host::engine_routes::thread_ports::set_option_source;
use codebot_agent_host::providers::ProviderContext;
use codebot_agent_host::service_parts::mcp::set_agent_access;
use codebot_connectors::github::tools::GitConfigForm;
use serde_json::Value;

use crate::channels::Context;
use crate::prefs::Prefs;
use crate::prefs::fail::Outcome;

/// Sets the option sources that come from the app's preference stores.
pub fn connect(host: &AgentHost, context: &Context) {
    let prefs = Prefs::shared(context);
    let reply = Arc::clone(&prefs);
    set_option_source(host, "replyRule", Arc::new(move |_| value(reply.reply_rule(), "replyRule")));
    let defaults = Arc::clone(&prefs);
    set_option_source(host, "workingStyle", Arc::new(move |_| value(prefs.working_style(), "workingStyle")));
    match host.store() {
        Ok(store) => store.set_agent_defaults_source(Arc::new(move || agent_defaults(&defaults))),
        Err(error) => tracing::warn!(%error, "The agent store has no agent defaults source."),
    }
    host.providers().set_context(Arc::new(AppProviderContext(context.clone())));
    // `mcpAgentAccess: (mcpServerId, agentId) => mcpAccessStore.allowsAgent(mcpServerId, agentId)`.
    let access = crate::channels::mcp_servers::mcp_access_store(context);
    set_agent_access(host, Arc::new(move |server, agent| access.allows_agent(server, Some(agent))));
}

/// The app's side of the provider runtime (`ProviderContext`): what Electron's agent service gets from
/// `application-services.ts`. The methods this app has no value for yet keep the trait's defaults (as `EmptyContext`).
struct AppProviderContext(Context);

impl ProviderContext for AppProviderContext {
    /// `context.agentEnvironment()`: `{ ...agentDisplayEnvironment(process.platform),
    /// ...githubConnector.agentEnvironment(process.env, "parameters") }` (CONN, `codebot_connectors::agent_environment`),
    /// read at each call as TS does.
    /// `customProviderChanges.save(input)`, create-only: an id that is saved already is refused, so an import never
    /// writes over a provider of the user.
    fn save_custom_provider(&self, input: Value) -> codebot_agent_host::providers::BoxFuture<Result<Value, String>> {
        let admin = crate::channels::provider_admin::provider_admin(&self.0);
        Box::pin(async move {
            let saved = admin.custom_providers().list();
            if saved.as_array().is_some_and(|list| list.iter().any(|provider| provider["id"] == input["id"])) {
                return Err("A custom provider with this id already exists.".to_owned());
            }
            let parsed = codebot_provider_admin::custom::parse_save(&input).map_err(|failure| failure.message)?;
            admin.custom_provider_changes().save(parsed).await.map_err(|failure| failure.message)
        })
    }

    fn agent_environment(&self) -> Vec<(String, String)> {
        crate::channels::vault::connectors(&self.0).agent_environment(None, GitConfigForm::Parameters)
    }
}

/// `agentDefaults.get()`: the app's agent defaults preference (`codebot-agent-defaults-v1.json`); a file that cannot be
/// read gives the defaults (`DEFAULT_AGENT_DEFAULTS`), as the store has no value without one.
fn agent_defaults(prefs: &Prefs) -> Value {
    prefs.agent_defaults().unwrap_or_else(|failure| {
        tracing::warn!(error = %failure.message, "The agent defaults could not be read.");
        codebot_agent_host::store::default_agent_defaults()
    })
}

/// Electron's stores keep the loaded value in memory and never fail here; a store that cannot be read counts as no
/// value (the host's default), with a log line.
fn value(read: Outcome<Value>, name: &str) -> Value {
    read.unwrap_or_else(|failure| {
        tracing::warn!(name, error = %failure.message, "An agent option could not be read.");
        Value::Null
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channels::{App, Renderer};
    use crate::{Services, ServicesConfig};
    use codebot_agent_host::engine_routes::thread_ports::{DEFAULT_WORKING_STYLE, reply_rule, working_style};
    use codebot_db::endpoints::MainDb;

    /// `options.replyRule` and `options.workingStyle` of the thread lifecycle read the app's two preference files once
    /// connected, as Electron's `replyRule.rule()` and `workingStyle.get().style`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_host_reads_the_reply_rule_and_the_working_style_of_the_app() {
        let folder = tempfile::tempdir().unwrap();
        let data = folder.path().to_path_buf();
        std::fs::write(data.join("codebot-reply-rule-v1.json"), r#"{"version":1,"rule":"Reply in French."}"#).unwrap();
        std::fs::write(data.join("codebot-working-style-v1.json"), r#"{"version":1,"style":" Be brief. "}"#).unwrap();
        let services =
            Services::register_with(ServicesConfig::with_shared_folders(Vec::new()).with_user_data(data.clone()));
        let context = Context::new(
            App { user_data: data.clone(), ..App::default() },
            Arc::new(MainDb::new(Some(data))),
            services.background.app.clone().expect("the app's preference files"),
            services.background.clone(),
            Renderer::default(),
        );
        let host = crate::channels::agent::host(&context);
        // `channels::agent::host` connects the host when it makes it.
        assert_ne!(working_style(&host), DEFAULT_WORKING_STYLE);
        assert_eq!(working_style(&host), "Be brief.");
        // The provider runtime's context (installed by `connect`) gives the connectors' agent environment: no GitHub
        // connection here, so no GitHub variable.
        let environment = AppProviderContext(context.clone()).agent_environment();
        let expected =
            crate::channels::vault::connectors(&context).agent_environment(None, GitConfigForm::Parameters);
        assert_eq!(environment, expected);
        assert!(environment.iter().all(|(name, _)| !name.starts_with("GIT_CONFIG")), "{environment:?}");
        assert_eq!(reply_rule(&host, "agent-1"), "Reply in French.");
        tokio::time::timeout(std::time::Duration::from_secs(10), services.background.shutdown()).await.unwrap();
    }

    /// The agent store's `agentDefaults()` reads the app's agent defaults preference once connected (TS
    /// `agentDefaults: () => agentDefaults.get()`); before, the TypeScript defaults.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_agent_store_reads_the_agent_defaults_of_the_app() {
        let folder = tempfile::tempdir().unwrap();
        let data = folder.path().to_path_buf();
        let file = r#"{"version":1,"allowNewChat":true,"automationRunsPerHour":12,"planStartAfterMs":7}"#;
        std::fs::write(data.join(crate::app_prefs::AGENT_DEFAULTS_FILE), file).unwrap();
        let services =
            Services::register_with(ServicesConfig::with_shared_folders(Vec::new()).with_user_data(data.clone()));
        let context = Context::new(
            App { user_data: data.clone(), ..App::default() },
            Arc::new(MainDb::new(Some(data))),
            services.background.app.clone().expect("the app's preference files"),
            services.background.clone(),
            Renderer::default(),
        );
        let host = crate::channels::agent::host(&context);
        let store = host.store().expect("the agent store");
        // A bad `planStartAfterMs` (not whole seconds) keeps its default, as `createAgentDefaultsPreferenceStore`.
        let mut expected = codebot_agent_host::store::default_agent_defaults();
        expected["allowNewChat"] = serde_json::json!(true);
        expected["automationRunsPerHour"] = serde_json::json!(12);
        assert_eq!(store.agent_defaults(), expected);
        tokio::time::timeout(std::time::Duration::from_secs(10), services.background.shutdown()).await.unwrap();
    }

    /// `mcpAgentAccess` of the host is the access store's `allowsAgent` once connected: an agent sees exactly the saved
    /// servers granted to it, and no other saved one (a change in the store shows at once).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_agent_gets_exactly_the_mcp_servers_granted_to_it() {
        use crate::agent_groups::mcp_access::{Access, SetAccess};
        use codebot_agent_host::service_parts::mcp::{enabled_mcp_servers, save_mcp_server};
        let folder = tempfile::tempdir().unwrap();
        let data = folder.path().to_path_buf();
        let services =
            Services::register_with(ServicesConfig::with_shared_folders(Vec::new()).with_user_data(data.clone()));
        let context = Context::new(
            App { user_data: data.clone(), ..App::default() },
            Arc::new(MainDb::new(Some(data))),
            services.background.app.clone().expect("the app's preference files"),
            services.background.clone(),
            Renderer::default(),
        );
        let host = crate::channels::agent::host(&context);
        // A new server is saved with an empty id and gets one from the store (`mcp-server-store.ts`: a given id that is
        // not stored is "no longer exists"), so the test reads the ids back.
        let mut saved: Vec<String> = Vec::new();
        for name in ["s1", "s2", "s3"] {
            let config = serde_json::json!({
                "id": "", "name": name, "transport": "stdio", "enabled": true, "command": "c", "args": [], "env": [],
                "envPassthrough": [], "workingDirectory": "", "url": "", "headers": [],
            });
            let all = save_mcp_server(&host, &serde_json::json!({ "config": config })).await.expect("save");
            let id = all.iter().find(|server| server["name"] == name).expect("saved")["id"].as_str().unwrap().to_owned();
            saved.push(id);
        }
        let [s1, s2, s3] = <[String; 3]>::try_from(saved).expect("three servers");
        let ids = |agent: &str| -> Vec<String> {
            let mut ids: Vec<String> = enabled_mcp_servers(&host, Some(agent))
                .expect("servers")
                .iter()
                .map(|server| server["id"].as_str().unwrap().to_owned())
                .collect();
            ids.sort();
            ids
        };
        let sorted = |pair: [&String; 2]| -> Vec<String> {
            let mut ids: Vec<String> = pair.iter().map(|id| (*id).clone()).collect();
            ids.sort();
            ids
        };
        // The host is connected when it is made; a server with no saved access is open to every agent.
        assert_eq!(ids("agent-a").len(), 3);

        let store = crate::channels::mcp_servers::mcp_access_store(&context);
        let existing = vec![s1.clone(), s2.clone(), s3.clone()];
        let grant = |store: &crate::agent_groups::mcp_access::McpAccessStore, id: &str, agents: Option<Vec<&str>>| {
            let access = Access {
                agents: agents.map(|agents| agents.into_iter().map(str::to_owned).collect()),
                ..Access::default_access()
            };
            let change = SetAccess { revision: store.revision(), mcp_server_id: id.to_owned(), access };
            store.set(&change, &existing).expect("set access");
        };
        grant(&store, &s1, Some(vec!["agent-a"]));
        grant(&store, &s2, Some(vec!["agent-a", "agent-b"]));
        grant(&store, &s3, Some(vec![]));
        assert_eq!(ids("agent-a"), sorted([&s1, &s2]));
        assert_eq!(ids("agent-b"), [s2.clone()]);
        assert!(ids("agent-c").is_empty());
        // Every agent gets every server when no agent is asked for.
        assert_eq!(enabled_mcp_servers(&host, None).expect("all").len(), 3);
        // A server open to everyone (`agents: null`) is for every agent.
        grant(&store, &s3, None);
        assert_eq!(ids("agent-c"), [s3.clone()]);
        tokio::time::timeout(std::time::Duration::from_secs(10), services.background.shutdown()).await.unwrap();
    }

    /// The settings' `saveCustomProvider` of the transfer is create-only: an id that is saved already is refused and
    /// the saved provider stays as it is.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn saving_a_custom_provider_that_exists_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let data = folder.path().to_path_buf();
        let services =
            Services::register_with(ServicesConfig::with_shared_folders(Vec::new()).with_user_data(data.clone()));
        let context = Context::new(
            App { user_data: data.clone(), ..App::default() },
            Arc::new(MainDb::new(Some(data))),
            services.background.app.clone().expect("the app's preference files"),
            services.background.clone(),
            Renderer::default(),
        );
        let input = serde_json::json!({
            "id": "my-llm", "name": "Mine", "baseUrl": "http://localhost:1/v1", "apiKey": null,
            "models": [{ "id": "m1", "name": "M1" }], "headers": [],
        });
        let store = crate::channels::provider_admin::provider_admin(&context).custom_providers().clone();
        store.save(&codebot_provider_admin::custom::parse_save(&input).expect("a valid provider")).expect("saved first");
        let renamed = serde_json::json!({ "id": "my-llm", "name": "Other", "baseUrl": "http://localhost:2/v1", "apiKey": null, "models": [], "headers": [] });
        let refused = AppProviderContext(context.clone()).save_custom_provider(renamed).await;
        assert_eq!(refused, Err("A custom provider with this id already exists.".to_owned()));
        let kept = store.list();
        assert_eq!(kept.as_array().map(Vec::len), Some(1));
        assert_eq!(kept[0]["name"], "Mine");
    }
}
