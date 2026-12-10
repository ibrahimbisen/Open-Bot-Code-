//! The `agentRoutines` and `channelRoutines` channels (`src/main/ipc/routine-handlers.ts`,
//! `channel-routine-handlers.ts`) for this computer's server: the payload checks of `agent-inputs.ts`
//! ([`routine_inputs`](super::routine_inputs)), then the agent service (`codebot_app_services::AgentService`, the
//! routine part of the agent host). `agent:routine-calendar` builds `buildRoutineCalendar` over
//! `localRoutineCalendarSource(service)`.
use super::routine_inputs::{self as parse, Owner};
use super::{Failure, local};
use codebot_app_services::{AppServices, ServiceError};
use codebot_workflow_app::db::Database;
use codebot_workflow_app::routine_feed::AppFeedSource;
use codebot_workflow_app::routine_feed::calendar::{CalendarSource, FeedSource, Owner as CalendarOwner, build_routine_calendar};
use serde_json::{Value, json};

/// `IPC_ENDPOINTS.agentRoutines`.
pub const AGENT_METHODS: &[&str] = &[
    "agent:list-routines",
    "agent:create-routine",
    "agent:update-routine",
    "agent:delete-routine",
    "agent:test-routine",
    "agent:list-routine-runs",
    "agent:automation-run-command",
    "agent:routine-calendar",
];

/// `IPC_ENDPOINTS.channelRoutines`.
pub const CHANNEL_METHODS: &[&str] = &[
    "agent:channel-routines:list",
    "agent:channel-routines:create",
    "agent:channel-routines:update",
    "agent:channel-routines:delete",
    "agent:channel-routines:test",
    "agent:channel-routines:runs",
];

impl From<ServiceError> for Failure {
    /// A failed service call: its text and reference as the service gave them.
    fn from(error: ServiceError) -> Self {
        Self { message: error.message, reference: error.reference }
    }
}

/// The routine channels of one app: the agent service, and the app database for the calendar's channel list.
pub struct RoutineChannels {
    services: AppServices,
    db: Database,
}

fn list(values: Vec<Value>) -> Value {
    Value::Array(values)
}

impl RoutineChannels {
    pub fn new(services: AppServices, db: Database) -> Self {
        Self { services, db }
    }

    /// Answers one routine channel; `None` for a name that is not one.
    pub async fn call(&self, method: &str, params: &Value) -> Option<Result<Value, Failure>> {
        // A call for another server goes to its team API (`remote` of the TypeScript handlers).
        if let Some(answer) = super::remote_routines::RemoteRoutines::new(self.services.clone()).call(method, params).await {
            return Some(answer);
        }
        Some(match method {
            "agent:routine-calendar" => self.calendar(params).await,
            _ if AGENT_METHODS.contains(&method) => self.agent(method, params).await,
            _ if CHANNEL_METHODS.contains(&method) => self.channel(method, params).await,
            _ => return None,
        })
    }

    async fn agent(&self, method: &str, params: &Value) -> Result<Value, Failure> {
        let agents = self.services.agents();
        Ok(match method {
            "agent:list-routines" => list(agents.list_routines(&local(params, super::inputs::agent_id)?).await?),
            "agent:create-routine" => {
                agents.create_routine(local(params, |value| parse::create(value, Owner::Agent))?, Value::Null).await?
            }
            "agent:update-routine" => {
                agents.update_routine(local(params, |value| parse::update(value, Owner::Agent))?, Value::Null).await?
            }
            "agent:delete-routine" => {
                let input = local(params, |value| parse::reference(value, Owner::Agent))?;
                agents.delete_routine(input, Value::Null).await?;
                Value::Null
            }
            "agent:test-routine" => {
                agents.test_routine(local(params, |value| parse::reference(value, Owner::Agent))?).await?
            }
            "agent:list-routine-runs" => {
                let input = local(params, |value| parse::list_runs(value, Owner::Agent))?;
                list(agents.list_routine_runs(input, true).await?)
            }
            "agent:automation-run-command" => {
                let input = local(params, |value| parse::reference(value, Owner::Agent))?;
                Value::String(agents.automation_run_command(input).await?)
            }
            _ => return Err(Failure::plain(format!("Unknown routine channel: {method}"))),
        })
    }

    async fn channel(&self, method: &str, params: &Value) -> Result<Value, Failure> {
        let agents = self.services.agents();
        Ok(match method {
            "agent:channel-routines:list" => {
                list(agents.list_channel_routines(&local(params, super::inputs::channel_id)?).await?)
            }
            "agent:channel-routines:create" => {
                agents.create_channel_routine(local(params, |value| parse::create(value, Owner::Channel))?).await?
            }
            "agent:channel-routines:update" => {
                agents.update_channel_routine(local(params, |value| parse::update(value, Owner::Channel))?).await?
            }
            "agent:channel-routines:delete" => {
                agents.delete_channel_routine(local(params, |value| parse::reference(value, Owner::Channel))?).await?;
                Value::Null
            }
            "agent:channel-routines:test" => {
                agents.test_channel_routine(local(params, |value| parse::reference(value, Owner::Channel))?).await?
            }
            "agent:channel-routines:runs" => {
                let input = local(params, |value| parse::list_runs(value, Owner::Channel))?;
                list(agents.list_channel_routine_runs(input, true).await?)
            }
            _ => return Err(Failure::plain(format!("Unknown routine channel: {method}"))),
        })
    }

    /// `routineCalendar`: `buildRoutineCalendar({ from, to }, new Date(), localRoutineCalendarSource(service))`. The
    /// source reads the agent service synchronously (as in TypeScript), so the build runs on a blocking thread.
    async fn calendar(&self, params: &Value) -> Result<Value, Failure> {
        let (from, to) = local(params, parse::calendar)?;
        let source = LocalCalendar {
            feed: AppFeedSource::new(self.db.clone(), self.services.clone()),
            services: self.services.clone(),
            runtime: tokio::runtime::Handle::current(),
        };
        let now = codebot_workflow_app::js::now_ms();
        tokio::task::spawn_blocking(move || build_routine_calendar(from, to, now, &source))
            .await
            .map_err(|error| Failure::plain(format!("The routine calendar task failed: {error}")))?
            .map_err(|failure| Failure { message: failure.message, reference: failure.reference })
    }
}

/// `localRoutineCalendarSource(service)`: every agent and every channel that is not archived, their routines, and
/// their runs (`listRoutineRuns` / `listChannelRoutineRuns` without the skipped runs).
struct LocalCalendar {
    feed: AppFeedSource,
    services: AppServices,
    runtime: tokio::runtime::Handle,
}

type CalendarOutcome<T> = codebot_workflow_app::fail::Outcome<T>;

fn calendar_failure(error: ServiceError) -> codebot_workflow_app::fail::Failure {
    codebot_workflow_app::fail::Failure { message: error.message, reference: error.reference }
}

impl CalendarSource for LocalCalendar {
    fn owners(&self) -> CalendarOutcome<Vec<CalendarOwner>> {
        let mut owners: Vec<CalendarOwner> = self
            .feed
            .agents()?
            .iter()
            .filter_map(|agent| agent["id"].as_str())
            .map(|id| CalendarOwner::Agent(id.to_owned()))
            .collect();
        owners.extend(self.feed.open_channel_ids()?.into_iter().map(CalendarOwner::Channel));
        Ok(owners)
    }

    fn routines(&self, owner: &CalendarOwner) -> CalendarOutcome<Vec<Value>> {
        match owner {
            CalendarOwner::Agent(agent_id) => self.feed.agent_routines(agent_id),
            CalendarOwner::Channel(channel_id) => self.feed.channel_routines(channel_id),
        }
    }

    fn runs(&self, owner: &CalendarOwner, routine_id: &str, limit: usize) -> CalendarOutcome<Vec<Value>> {
        let agents = self.services.agents();
        let runs = match owner {
            CalendarOwner::Agent(agent_id) => self.runtime.block_on(
                agents.list_routine_runs(json!({ "agentId": agent_id, "routineId": routine_id, "limit": limit }), false),
            ),
            CalendarOwner::Channel(channel_id) => self.runtime.block_on(agents.list_channel_routine_runs(
                json!({ "channelId": channel_id, "routineId": routine_id, "limit": limit }),
                false,
            )),
        };
        runs.map_err(calendar_failure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use codebot_app_services::AgentService;
    use codebot_db::endpoints::MainDb;
    use std::sync::{Arc, Mutex};

    /// An agent service that keeps the routine calls it gets.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<(String, Value)>>);

    impl Recorder {
        fn note(&self, name: &str, value: Value) {
            self.0.lock().unwrap().push((name.to_owned(), value));
        }
    }

    #[async_trait]
    impl AgentService for Recorder {
        async fn list_agents(&self) -> Result<Vec<Value>, ServiceError> {
            Ok(vec![json!({ "id": "a1", "name": "Ada" })])
        }
        async fn list_routines(&self, agent_id: &str) -> Result<Vec<Value>, ServiceError> {
            self.note("listRoutines", json!(agent_id));
            Ok(vec![json!({
                "id": "r1", "name": "Daily", "active": true, "timezone": "UTC",
                "trigger": { "kind": "schedule", "schedule": { "kind": "daily", "time": "09:00" } },
            })])
        }
        async fn create_routine(&self, input: Value, options: Value) -> Result<Value, ServiceError> {
            self.note("createRoutine", json!([input, options]));
            Ok(json!({ "id": "r2" }))
        }
        async fn delete_routine(&self, input: Value, _options: Value) -> Result<(), ServiceError> {
            self.note("deleteRoutine", input);
            Err(ServiceError::with_reference("This routine no longer exists.", "error/RoutineInputError"))
        }
        async fn list_routine_runs(&self, input: Value, with_skipped: bool) -> Result<Vec<Value>, ServiceError> {
            self.note("listRoutineRuns", json!([input, with_skipped]));
            Ok(Vec::new())
        }
        async fn list_channel_routine_runs(&self, input: Value, with_skipped: bool) -> Result<Vec<Value>, ServiceError> {
            self.note("listChannelRoutineRuns", json!([input, with_skipped]));
            Ok(Vec::new())
        }
    }

    fn channels(recorder: Arc<Recorder>) -> (tempfile::TempDir, RoutineChannels) {
        let folder = tempfile::tempdir().expect("temp");
        let services = AppServices::not_ready();
        services.install_agents(recorder);
        let main = Arc::new(MainDb::new(Some(folder.path().to_path_buf())));
        let db = Database::new(main, folder.path().to_path_buf(), None);
        (folder, RoutineChannels::new(services, db))
    }

    fn scoped(payload: Value) -> Value {
        json!({ "serverId": "local", "payload": payload })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_channels_check_the_payload_then_call_the_agent_service() {
        let recorder = Arc::new(Recorder::default());
        let (_folder, routines) = channels(Arc::clone(&recorder));
        let create = json!({ "agentId": "a1", "name": "n", "instruction": "i", "active": true, "timezone": "UTC",
            "schedule": { "kind": "hourly", "minute": 5 } });
        assert_eq!(routines.call("agent:create-routine", &scoped(create.clone())).await, Some(Ok(json!({ "id": "r2" }))));
        let failed = routines.call("agent:delete-routine", &scoped(json!({ "agentId": "a1", "routineId": "r9" }))).await;
        assert_eq!(
            failed,
            Some(Err(Failure { message: "This routine no longer exists.".into(), reference: Some("error/RoutineInputError".into()) }))
        );
        let runs = routines.call("agent:channel-routines:runs", &scoped(json!({ "channelId": "c1", "routineId": "r1" }))).await;
        assert_eq!(runs, Some(Ok(json!([]))));
        let bad = routines.call("agent:update-routine", &scoped(json!({ "agentId": "a1", "routineId": "r1" }))).await;
        assert_eq!(bad, Some(Err(Failure::plain("A routine update is required."))));
        let other = routines.call("agent:list-routines", &json!({ "serverId": "s2", "payload": "a1" })).await;
        assert_eq!(other, Some(Err(Failure::plain(super::super::REMOTE_SERVER_NOT_FOUND))));
        assert_eq!(routines.call("agent:list-memories", &scoped(json!("a1"))).await, None);
        let calls = recorder.0.lock().unwrap().clone();
        assert_eq!(
            calls,
            vec![
                ("createRoutine".into(), json!([create, null])),
                ("deleteRoutine".into(), json!({ "agentId": "a1", "routineId": "r9" })),
                ("listChannelRoutineRuns".into(), json!([{ "channelId": "c1", "routineId": "r1", "limit": 50 }, true])),
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_calendar_reads_every_agent_and_the_runs_of_a_past_range() {
        let recorder = Arc::new(Recorder::default());
        let (_folder, routines) = channels(Arc::clone(&recorder));
        let range = json!({ "from": "2020-01-01T00:00:00.000Z", "to": "2020-01-03T00:00:00.000Z" });
        let calendar = routines.call("agent:routine-calendar", &scoped(range)).await.expect("a channel").expect("built");
        assert_eq!(calendar["routines"][0]["owner"], json!({ "kind": "agent", "agentId": "a1" }));
        assert_eq!(calendar["routines"][0]["schedule"], json!({ "kind": "daily", "time": "09:00" }));
        assert_eq!(calendar["runs"], json!([]), "a past range has only the runs of the history");
        let calls = recorder.0.lock().unwrap().clone();
        assert_eq!(
            calls,
            vec![
                ("listRoutines".into(), json!("a1")),
                ("listRoutineRuns".into(), json!([{ "agentId": "a1", "routineId": "r1", "limit": 100 }, false])),
            ]
        );
    }
}
