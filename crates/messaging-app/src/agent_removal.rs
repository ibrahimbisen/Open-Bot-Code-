//! Stage "messaging" of the agent removal (`agent-removal.ts`, `MessagingThreads.deleteForAgent` and
//! `MessagingStore.restoreOrchestrator`), for the agent host's `agent:delete`.
//!
//! The order the agent host keeps (the TS one):
//! 1. for each id of [`MessagingApp::agent_thread_ids`]: the agent host forgets its own execution thread
//!    (`hooks.forgetThread`, `#forgetExecutionThread` of the agent service);
//! 2. [`MessagingApp::delete_agent`]: one transaction removes the agent's links, their threads, events, receipts and
//!    attachments, the pings of those conversations and the agent's pings with no conversation left, and clears the
//!    orchestrator role. It answers the connections the agent orchestrated; an error stops the removal;
//! 3. when a later stage fails and the agent still exists: [`MessagingApp::restore_orchestrator`] with that list.
//!
//! The history (per connection) and the WhatsApp state (per number, orchestrator in the connection row) are not the
//! agent's: they stay, like in the TS app. The loop keeps no per-link cache (the TS `#lastOrigins` map), so there is
//! nothing else to forget.
use crate::app::MessagingApp;
use crate::error::AppResult;

impl MessagingApp {
    /// `store.threadIdsForAgent(agentId)`: the execution threads of the agent's messaging conversations.
    pub fn agent_thread_ids(&self, agent_id: &str) -> Vec<String> {
        self.store().thread_ids_for_agent(agent_id)
    }

    /// `store.deleteForAgent(agentId)`: the connections the agent orchestrated.
    pub fn delete_agent(&self, agent_id: &str) -> AppResult<Vec<String>> {
        self.store().delete_for_agent(agent_id).map_err(|error| crate::error::AppError::new(error.to_string()))
    }

    /// `store.restoreOrchestrator(agentId, connectionIds)`: gives the role back where no other agent took it.
    pub fn restore_orchestrator(&self, agent_id: &str, connection_ids: &[String]) {
        self.store().restore_orchestrator(agent_id, connection_ids);
    }
}

#[cfg(test)]
mod tests {
    use crate::app::{MessagingApp, MessagingAppConfig};
    use codebot_db::endpoints::MainDb;
    use codebot_messaging::host::MessagingHost;
    use codebot_messaging::direct::vault::{MemoryVault, TokenVault};
    use codebot_messaging::store::{ConnectionChanges, LinkInput, PingInput};
    use codebot_messaging::types::Platform;
    use std::sync::Arc;

    fn app(folder: &std::path::Path) -> (Arc<MessagingApp>, Arc<MainDb>) {
        let (events, _host_events) = tokio::sync::mpsc::channel(8);
        let host = Arc::new(MessagingHost::new(events, Arc::new(MemoryVault::default()) as Arc<dyn TokenVault>, None));
        let db = Arc::new(MainDb::new(Some(folder.to_path_buf())));
        let app = MessagingApp::new(MessagingAppConfig {
            user_data: folder.to_path_buf(),
            services: codebot_app_services::AppServices::default(),
            db: Arc::clone(&db),
            host,
            whatsapp: None,
            cipher: Arc::new(codebot_services::FakeCipher { persist: true }),
        });
        (app, db)
    }

    fn count(db: &MainDb, sql: &str) -> i64 {
        db.with_db(|db| db.connection().query_row(sql, [], |row| row.get(0)).unwrap()).unwrap()
    }

    /// The TS removal over the app's real database: thread ids, delete (rows gone, role cleared, other agents
    /// kept), then the role given back where it is still free. The SQL itself is checked against the TS store by
    /// the recorded fixture `crates/db/tests/slices_msg` (`deleteForAgent`).
    #[tokio::test]
    async fn an_agent_removal_removes_its_conversations_and_gives_the_role_back_on_failure() {
        let folder = tempfile::tempdir().unwrap();
        let (app, db) = app(folder.path());
        let store = app.store();
        let slack = store.ensure_connection(Platform::Slack, "T1", "Work").unwrap();
        let discord = store.ensure_connection(Platform::Discord, "G1", "Guild").unwrap();
        for (connection, agent) in [(&slack.connection_id, "agent-a"), (&discord.connection_id, "agent-a")] {
            let changes =
                ConnectionChanges { orchestrator_agent_id: Some(Some(agent.into())), ..ConnectionChanges::default() };
            store.update_connection(connection, changes);
        }
        let link = |connection: &str, agent: &str, channel: &str| {
            store
                .ensure_link(&LinkInput {
                    connection_id: connection.into(),
                    agent_id: agent.into(),
                    platform_channel_id: channel.into(),
                    thread_key: "t".into(),
                    is_direct: false,
                    title: "Chat".into(),
                })
                .unwrap()
        };
        let mine = link(&slack.connection_id, "agent-a", "C1");
        let other = link(&slack.connection_id, "agent-b", "C2");
        let ping = |channel: &str, agent: &str| PingInput {
            connection_id: slack.connection_id.clone(),
            platform_channel_id: channel.into(),
            thread_key: "t".into(),
            user_ids: vec!["U1".into()],
            agent_id: agent.into(),
            text: "hi".into(),
        };
        store.save_pings(&ping("C1", "agent-b"));
        store.save_pings(&ping("C2", "agent-b"));
        store.save_pings(&ping("C9", "agent-a"));

        assert_eq!(app.agent_thread_ids("agent-a"), std::slice::from_ref(&mine.thread_id));
        let mut orchestrated = app.delete_agent("agent-a").unwrap();
        orchestrated.sort();
        let mut expected = vec![slack.connection_id.clone(), discord.connection_id.clone()];
        expected.sort();
        assert_eq!(orchestrated, expected);
        assert!(app.agent_thread_ids("agent-a").is_empty());
        assert!(store.link(&mine.link_id).is_none() && store.link(&other.link_id).is_some());
        let threads = format!("SELECT COUNT(*) FROM projection_threads WHERE thread_id = '{}'", mine.thread_id);
        assert_eq!(count(&db, &threads), 0);
        // The pings of the removed conversation and the agent's pings without a conversation go; agent-b's stay.
        assert_eq!(count(&db, "SELECT COUNT(*) FROM projection_messaging_pings"), 1);
        assert!(store.connections().iter().all(|record| record.orchestrator_agent_id.is_none()));

        // A later stage failed: the role comes back, but not where another agent took it meanwhile.
        let taken =
            ConnectionChanges { orchestrator_agent_id: Some(Some("agent-c".into())), ..ConnectionChanges::default() };
        store.update_connection(&discord.connection_id, taken);
        app.restore_orchestrator("agent-a", &orchestrated);
        let role = |id: &str| store.connection(id).unwrap().orchestrator_agent_id;
        assert_eq!(role(&slack.connection_id).as_deref(), Some("agent-a"));
        assert_eq!(role(&discord.connection_id).as_deref(), Some("agent-c"));
        // An agent with nothing: no rows, no role.
        assert!(app.delete_agent("agent-none").unwrap().is_empty());
    }
}
