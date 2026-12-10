//! The agent service as the project service and the workflows see it (`ProjectAgentHost`, a `Pick` of `AgentService`
//! in src/backend/projects/project-service.ts). [`ServiceAgents`] reads the shared services of the app
//! (`codebot_app_services::AppServices`) at each call: the agent service and the host (`conversationSender`).
//!
//! Values travel as the JSON of the TypeScript types: `AgentSummary`, `AgentTask`, `ConversationReadState`.
//!
//! Agent events: the TypeScript service calls the project service's listeners synchronously, inside the call that
//! caused them. Here the listener of the event hub queues them ([`AgentNotice`]) and calls the wake function; the
//! project service takes them after each call of the agent service that can raise one (the points where the
//! TypeScript code would have handled them) and when it wakes.
use crate::fail::{Failure, Outcome};
use codebot_app_services::{AppServices, ServiceError, Subscription};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

/// An event of the agent service for the project service (`agents.on("event")`, `agents.on("taskRead")`).
#[derive(Debug, Clone, PartialEq)]
pub enum AgentNotice {
    /// An `AgentEvent` (`{ type, ... }`).
    Event(Value),
    /// `taskRead(agentId, taskId, unreadCount)`.
    TaskRead { agent_id: String, task_id: String, unread_count: u64 },
}

pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// The calls of the project service on the agent service and the host. Every method blocks: the project service runs
/// on a blocking thread.
pub trait ProjectAgents: Send + Sync {
    /// True when `listAgents` is the whole list of the app's agents (see `AgentService::agents_loaded`).
    fn agents_loaded(&self) -> bool;
    /// `sharedRoot`: the shared folder of the agents.
    fn shared_root(&self) -> String;
    /// `listAgents()`: the visible `AgentSummary` values.
    fn list_agents(&self) -> Vec<Value>;
    /// `createProjectAgent(input)`.
    fn create_project_agent(&self, input: &Value) -> Outcome<Value>;
    /// `updateAgent(update)`.
    fn update_agent(&self, update: &Value) -> Outcome<Value>;
    /// `deleteAgent(agentId)`.
    fn delete_agent(&self, agent_id: &str) -> Outcome<()>;
    /// `agentProjectChanged(agentIds)`.
    fn agent_project_changed(&self, agent_ids: &[String]);
    /// `startTask(input, sender)`: the new `AgentTask`.
    fn start_task(&self, input: &Value, sender: Option<&Value>) -> Outcome<Value>;
    /// `listTasks(agentId).tasks`.
    fn list_tasks(&self, agent_id: &str) -> Vec<Value>;
    /// `closeTask({ agentId, taskId })`.
    fn close_task(&self, agent_id: &str, task_id: &str) -> Outcome<()>;
    /// `reopenTask({ agentId, taskId })`.
    fn reopen_task(&self, agent_id: &str, task_id: &str) -> Outcome<()>;
    /// `taskReadStates(memberId, threadIds)`: thread id to `ConversationReadState`.
    fn task_read_states(&self, reader_id: &str, thread_ids: &[String]) -> HashMap<String, Value>;
    /// `attentionThreadIds()`.
    fn attention_thread_ids(&self) -> HashSet<String>;
    /// `setProjectProvidersOn(providers)`.
    fn set_project_providers_on(&self, providers: &BTreeSet<String>) -> Outcome<()>;
    /// `providerGloballyOn(provider)`.
    fn provider_globally_on(&self, provider: &str) -> bool;
    /// `host.conversationSender()`: the `ConversationMessageSender` of the person at this app, if any.
    fn sender(&self) -> Option<Value>;
    /// The events queued since the last take.
    fn take_notices(&self) -> Vec<AgentNotice>;
}

impl From<ServiceError> for Failure {
    fn from(error: ServiceError) -> Self {
        Failure { message: error.message, reference: error.reference }
    }
}

/// `<home>/CodeBot`, the root of the TypeScript `AgentStore` (the shared folder while the agent service is not ready).
pub fn default_codebot_root() -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    home.unwrap_or_default().join("CodeBot")
}

/// The `AgentService` and `HostService` of the app's shared services.
pub struct ServiceAgents {
    services: AppServices,
    runtime: tokio::runtime::Handle,
    notices: Arc<Mutex<VecDeque<AgentNotice>>>,
    wake: Arc<Mutex<Option<Wake>>>,
    _subscription: Subscription,
}

impl ServiceAgents {
    /// Listens on the agent events of `services` from now on. Must be called inside a tokio runtime.
    pub fn new(services: AppServices) -> Self {
        let notices: Arc<Mutex<VecDeque<AgentNotice>>> = Arc::default();
        let wake: Arc<Mutex<Option<Wake>>> = Arc::default();
        let (queue, waker) = (Arc::clone(&notices), Arc::clone(&wake));
        let subscription = services.agent_events().subscribe(move |name, args| {
            let notice = match name {
                "event" => AgentNotice::Event(args.get(0).cloned().unwrap_or(Value::Null)),
                "taskRead" => AgentNotice::TaskRead {
                    agent_id: args[0].as_str().unwrap_or_default().to_owned(),
                    task_id: args[1].as_str().unwrap_or_default().to_owned(),
                    unread_count: args[2].as_f64().map_or(0, |count| count as u64),
                },
                _ => return,
            };
            queue.lock().unwrap_or_else(PoisonError::into_inner).push_back(notice);
            let wake = waker.lock().unwrap_or_else(PoisonError::into_inner).clone();
            if let Some(wake) = wake {
                wake();
            }
        });
        Self { services, runtime: tokio::runtime::Handle::current(), notices, wake, _subscription: subscription }
    }

    /// The function to call when an event is queued.
    pub fn set_wake(&self, wake: Wake) {
        *self.wake.lock().unwrap_or_else(PoisonError::into_inner) = Some(wake);
    }

    fn block<F: Future>(&self, future: F) -> F::Output {
        self.runtime.block_on(future)
    }
}

impl ProjectAgents for ServiceAgents {
    fn agents_loaded(&self) -> bool {
        self.services.agents().agents_loaded()
    }

    fn shared_root(&self) -> String {
        let agents = self.services.agents();
        let root = self.block(agents.shared_root()).unwrap_or_else(|_| default_codebot_root().join("Shared"));
        root.to_string_lossy().into_owned()
    }

    fn list_agents(&self) -> Vec<Value> {
        let agents = self.services.agents();
        self.block(agents.list_agents()).unwrap_or_default()
    }

    fn create_project_agent(&self, input: &Value) -> Outcome<Value> {
        let agents = self.services.agents();
        Ok(self.block(agents.create_project_agent(input.clone()))?)
    }

    fn update_agent(&self, update: &Value) -> Outcome<Value> {
        let agents = self.services.agents();
        Ok(self.block(agents.update_agent(update.clone(), None, true))?)
    }

    fn delete_agent(&self, agent_id: &str) -> Outcome<()> {
        let agents = self.services.agents();
        Ok(self.block(agents.delete_agent(agent_id))?)
    }

    fn agent_project_changed(&self, agent_ids: &[String]) {
        let agents = self.services.agents();
        if let Err(error) = self.block(agents.agent_project_changed(agent_ids.to_vec())) {
            tracing::warn!(%error, "the agents of a changed project did not reload");
        }
    }

    fn start_task(&self, input: &Value, sender: Option<&Value>) -> Outcome<Value> {
        let agents = self.services.agents();
        Ok(self.block(agents.start_task(input.clone(), sender.cloned().unwrap_or(Value::Null), None))?)
    }

    fn list_tasks(&self, agent_id: &str) -> Vec<Value> {
        let agents = self.services.agents();
        let snapshot = self.block(agents.list_tasks(agent_id)).unwrap_or(Value::Null);
        snapshot["tasks"].as_array().cloned().unwrap_or_default()
    }

    fn close_task(&self, agent_id: &str, task_id: &str) -> Outcome<()> {
        let agents = self.services.agents();
        Ok(self.block(agents.close_task(json!({ "agentId": agent_id, "taskId": task_id })))?)
    }

    fn reopen_task(&self, agent_id: &str, task_id: &str) -> Outcome<()> {
        let agents = self.services.agents();
        Ok(self.block(agents.reopen_task(json!({ "agentId": agent_id, "taskId": task_id })))?)
    }

    fn task_read_states(&self, reader_id: &str, thread_ids: &[String]) -> HashMap<String, Value> {
        let agents = self.services.agents();
        let states = self.block(agents.task_read_states(reader_id, thread_ids.to_vec(), Value::Null));
        states.unwrap_or_default().into_iter().collect()
    }

    fn attention_thread_ids(&self) -> HashSet<String> {
        let agents = self.services.agents();
        self.block(agents.attention_thread_ids()).unwrap_or_default().into_iter().collect()
    }

    fn set_project_providers_on(&self, providers: &BTreeSet<String>) -> Outcome<()> {
        let agents = self.services.agents();
        Ok(self.block(agents.set_project_providers_on(providers.iter().cloned().collect()))?)
    }

    fn provider_globally_on(&self, provider: &str) -> bool {
        let agents = self.services.agents();
        self.block(agents.provider_globally_on(provider)).unwrap_or(false)
    }

    fn sender(&self) -> Option<Value> {
        let host = self.services.host();
        self.block(host.conversation_sender())
    }

    fn take_notices(&self) -> Vec<AgentNotice> {
        self.notices.lock().unwrap_or_else(PoisonError::into_inner).drain(..).collect()
    }
}
