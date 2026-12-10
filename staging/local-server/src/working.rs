//! `reportLocalServerWorkingAgents`: after an agent event the child waits 100 ms, reads the working agents and writes
//! a WORKING line when their JSON differs from the last line (the first list compared is `[]`, so an empty list is not
//! written at the start). Events during the wait add nothing; an event after it starts a new wait.
use crate::protocol::{WORKING_DELAY, format_working};
use codebot_app_services::{AppServices, Subscription};
use codebot_team::js::stringify;
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::runtime::Handle;

struct Reporter {
    services: AppServices,
    write: Box<dyn Fn(String) + Send + Sync>,
    delay: Duration,
    /// `timer !== null`.
    waiting: AtomicBool,
    /// `last`, and the order of the reads: a read and its write finish before the next read starts.
    last: tokio::sync::Mutex<String>,
}

impl Reporter {
    async fn tick(self: Arc<Self>) {
        tokio::time::sleep(self.delay).await;
        self.waiting.store(false, Ordering::SeqCst);
        let mut last = self.last.lock().await;
        let agents = self.services.agents().working_agents().await;
        let text = stringify(&Value::Array(agents.clone()));
        if text == *last {
            return;
        }
        *last = text;
        (self.write)(format_working(&agents));
    }
}

/// Starts the reports: every `("event", ...)` of the agent service (`service.on("event", listener)`) counts. The
/// reports stop when the returned subscription is dropped. `runtime` runs the waits (the listener runs on the thread
/// that publishes the event).
pub fn report_working_agents(
    services: &AppServices,
    runtime: Handle,
    write: impl Fn(String) + Send + Sync + 'static,
) -> Subscription {
    report_working_agents_after(services, runtime, WORKING_DELAY, write)
}

/// The same with another wait (tests).
pub fn report_working_agents_after(
    services: &AppServices,
    runtime: Handle,
    delay: Duration,
    write: impl Fn(String) + Send + Sync + 'static,
) -> Subscription {
    let reporter = Arc::new(Reporter {
        services: services.clone(),
        write: Box::new(write),
        delay,
        waiting: AtomicBool::new(false),
        last: tokio::sync::Mutex::new("[]".to_owned()),
    });
    services.agent_events().subscribe(move |name, _| {
        if name != "event" || reporter.waiting.swap(true, Ordering::SeqCst) {
            return;
        }
        runtime.spawn(Arc::clone(&reporter).tick());
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use codebot_app_services::AgentService;
    use serde_json::json;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Agents {
        working: Mutex<Vec<Value>>,
        reads: Mutex<usize>,
    }

    #[async_trait]
    impl AgentService for Agents {
        async fn working_agents(&self) -> Vec<Value> {
            *self.reads.lock().unwrap() += 1;
            self.working.lock().unwrap().clone()
        }
    }

    #[tokio::test]
    async fn one_read_per_wait_and_a_line_only_when_the_list_changed() {
        let services = AppServices::not_ready();
        let agents = Arc::new(Agents::default());
        services.install_agents(agents.clone());
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&lines);
        let _reports = report_working_agents_after(&services, Handle::current(), Duration::from_millis(40), move |line| {
            sink.lock().unwrap().push(line);
        });
        let event = || services.agent_events().publish("event", &json!([{ "type": "agents-changed" }]));
        event();
        services.agent_events().publish("failure", &json!([]));
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(*agents.reads.lock().unwrap(), 1);
        assert!(lines.lock().unwrap().is_empty(), "[] is the start value");
        *agents.working.lock().unwrap() = vec![json!({ "id": "a" })];
        event();
        event();
        tokio::time::sleep(Duration::from_millis(10)).await;
        event();
        assert!(lines.lock().unwrap().is_empty(), "the read waits");
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(*agents.reads.lock().unwrap(), 2);
        assert_eq!(*lines.lock().unwrap(), ["CODEBOT_LOCAL_SERVER_WORKING [{\"id\":\"a\"}]\n"]);
        event();
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(lines.lock().unwrap().len(), 1, "same list, no line");
        agents.working.lock().unwrap().clear();
        event();
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(lines.lock().unwrap()[1], "CODEBOT_LOCAL_SERVER_WORKING []\n");
    }
}
