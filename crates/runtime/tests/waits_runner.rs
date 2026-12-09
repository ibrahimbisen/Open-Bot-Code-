//! Replays `tests/fixtures/waits.json` (`tools/record-waits.ts`): random operations on the real `AgentWaits` class of the
//! TypeScript backend, with every call to the store, the mailbox and the hooks recorded in order. The Rust port gets the
//! same operations over fakes that play the recording back: each port call must come in the recorded order with the
//! recorded arguments, and every answer (return value, thrown error, tool text) must equal the recorded one.
//! The second part checks the tokio service around it: blocking calls, the channels, and the stop.
use codebot_runtime::waits_runner::{
    AgentWaits, DeliveryRef, OpenWaitInput, ProviderSignInWaits, ProviderState, ToolCall,
    WaitCaller, WaitError, WaitMailbox, WaitResult, WaitStore, WaitsHooks, WaitsService, WakeRun,
};
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

fn fixture() -> Value {
    let path = format!("{}/tests/fixtures/waits.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}")))
        .expect("json")
}

/// The recorded port calls of one operation, in order.
#[derive(Default)]
struct Script {
    queue: Mutex<VecDeque<Value>>,
    at: Mutex<String>,
}

impl Script {
    fn load(&self, at: String, log: &Value) {
        *self.queue.lock().unwrap() = log.as_array().unwrap().iter().cloned().collect();
        *self.at.lock().unwrap() = at;
    }

    /// Check the call against the next recorded one; give its answer.
    fn call(&self, p: &str, args: Value) -> Result<Value, (bool, String)> {
        let at = self.at.lock().unwrap().clone();
        let entry = self
            .queue
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("{at}: extra call {p} {args}"));
        assert_eq!(entry["p"], json!(p), "{at}: port call");
        assert_eq!(entry["a"], args, "{at}: arguments of {p}");
        match entry.get("e") {
            Some(e) => Err((
                e["limit"].as_bool().unwrap(),
                e["message"].as_str().unwrap().to_string(),
            )),
            None => Ok(entry["r"].clone()),
        }
    }

    fn finished(&self) {
        let at = self.at.lock().unwrap().clone();
        let left = self.queue.lock().unwrap().len();
        assert_eq!(left, 0, "{at}: {left} recorded port calls were never made");
    }
}

fn err(e: (bool, String)) -> WaitError {
    if e.0 {
        WaitError::Limit(e.1)
    } else {
        WaitError::Other(e.1)
    }
}

struct Store(Arc<Script>);

fn waits_of(v: Value) -> Vec<Value> {
    v.as_array().unwrap().clone()
}

impl WaitStore for Store {
    fn list(&self, agent_id: &str) -> WaitResult<Vec<Value>> {
        self.0
            .call("store.list", json!([agent_id]))
            .map(waits_of)
            .map_err(err)
    }
    fn get(&self, agent_id: &str, wait_id: &str) -> WaitResult<Option<Value>> {
        self.0
            .call("store.get", json!([agent_id, wait_id]))
            .map(|v| (!v.is_null()).then_some(v))
            .map_err(err)
    }
    fn open(&self, input: &OpenWaitInput) -> WaitResult<Value> {
        let args = json!([{
            "agentId": input.agent_id,
            "requestMessageId": input.request_message_id,
            "requestText": input.request_text,
            "note": input.note,
            "routineId": input.routine_id,
        }]);
        self.0.call("store.open", args).map_err(err)
    }
    fn count(&self, agent_id: &str) -> WaitResult<i64> {
        self.0
            .call("store.count", json!([agent_id]))
            .map(|v| v.as_i64().unwrap())
            .map_err(err)
    }
    fn count_by_agent(&self) -> WaitResult<Vec<(String, i64)>> {
        self.0
            .call("store.countByAgent", json!([]))
            .map(|v| {
                v.as_array()
                    .unwrap()
                    .iter()
                    .map(|p| (p[0].as_str().unwrap().to_string(), p[1].as_i64().unwrap()))
                    .collect()
            })
            .map_err(err)
    }
    fn delete(&self, agent_id: &str, wait_id: &str) -> WaitResult<bool> {
        self.0
            .call("store.delete", json!([agent_id, wait_id]))
            .map(|v| v.as_bool().unwrap())
            .map_err(err)
    }
    fn for_routine_run(&self, agent_id: &str, routine_id: &str) -> WaitResult<Vec<Value>> {
        self.0
            .call("store.forRoutineRun", json!([agent_id, routine_id]))
            .map(waits_of)
            .map_err(err)
    }
    fn mark_woken(&self, agent_id: &str, wait_ids: &[String], delivery_id: &str) -> WaitResult<()> {
        self.0
            .call("store.markWoken", json!([agent_id, wait_ids, delivery_id]))
            .map(|_| ())
            .map_err(err)
    }
    fn woken_by(&self, delivery_id: &str) -> WaitResult<Vec<Value>> {
        self.0
            .call("store.wokenBy", json!([delivery_id]))
            .map(waits_of)
            .map_err(err)
    }
}

struct Mailbox(Arc<Script>);

impl WaitMailbox for Mailbox {
    fn delivery_status(&self, delivery_id: &str) -> WaitResult<Option<String>> {
        let got = self
            .0
            .call("mailbox.getDelivery", json!([delivery_id]))
            .map_err(err)?;
        Ok((!got.is_null()).then(|| got["delivery"]["status"].as_str().unwrap().to_string()))
    }
    fn task_id_for_delivery(&self, delivery_id: &str) -> WaitResult<Option<String>> {
        let got = self
            .0
            .call("mailbox.taskIdForDelivery", json!([delivery_id]))
            .map_err(err)?;
        Ok(got.as_str().map(str::to_string))
    }
    fn find_deliveries_by_turn(
        &self,
        agent_id: &str,
        turn_id: &str,
    ) -> WaitResult<Vec<DeliveryRef>> {
        let got = self
            .0
            .call("mailbox.findDeliveriesByTurn", json!([agent_id, turn_id]))
            .map_err(err)?;
        Ok(got
            .as_array()
            .unwrap()
            .iter()
            .map(|c| DeliveryRef {
                id: c["delivery"]["id"].as_str().unwrap().to_string(),
                text: c["delivery"]["text"].as_str().unwrap().to_string(),
                sender_kind: c["delivery"]["sender"]["kind"]
                    .as_str()
                    .unwrap()
                    .to_string(),
            })
            .collect())
    }
}

struct Hooks(Arc<Script>);

impl WaitsHooks for Hooks {
    fn emit_waits_changed(&self, snapshot: &Value) {
        let _ = self.0.call(
            "hooks.emit",
            json!([{ "type": "waits-changed", "snapshot": snapshot }]),
        );
    }
    fn owns_routine(&self, agent_id: &str, routine_id: &str) -> bool {
        self.0
            .call("hooks.ownsRoutine", json!([agent_id, routine_id]))
            .unwrap()
            .as_bool()
            .unwrap()
    }
    fn has_routine(&self, agent_id: &str) -> bool {
        self.0
            .call("hooks.hasRoutine", json!([agent_id]))
            .unwrap()
            .as_bool()
            .unwrap()
    }
    fn require_known_agent(&self, agent_id: &str) -> Result<(), String> {
        self.0
            .call("hooks.requireKnownAgent", json!([agent_id]))
            .map(|_| ())
            .map_err(|e| e.1)
    }
    fn is_side_thread(&self, agent_id: &str, task_id: &str) -> bool {
        self.0
            .call("hooks.isSideThread", json!([agent_id, task_id]))
            .unwrap()
            .as_bool()
            .unwrap()
    }
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn opt(v: &Value) -> Option<&str> {
    v.as_str()
}

fn json_of<T>(outcome: WaitResult<T>, ok: impl FnOnce(T) -> Value) -> (Value, Value) {
    match outcome {
        Ok(v) => (ok(v), Value::Null),
        Err(e) => (Value::Null, json!(e.message())),
    }
}

#[test]
fn operations_match_the_ts_class() {
    let all = fixture();
    let script = Arc::new(Script::default());
    let waits = AgentWaits::new(
        Arc::new(Store(script.clone())),
        Arc::new(Mailbox(script.clone())),
        Arc::new(Hooks(script.clone())),
    );
    let (mut ops_checked, mut calls_checked, mut tools_ok) = (0usize, 0usize, 0usize);
    for trace in all["traces"].as_array().unwrap() {
        for (n, op) in trace["ops"].as_array().unwrap().iter().enumerate() {
            let at = format!("seed {} op {n} {}", trace["seed"], op["op"]);
            script.load(at.clone(), &op["log"]);
            let calls = op["log"].as_array().unwrap().len();
            let (ret, error) = match s(&op["op"]) {
                "list" => json_of(waits.list(s(&op["agentId"])), |v| v),
                "cancel" => json_of(waits.cancel(s(&op["agentId"]), s(&op["waitId"])), |_| {
                    Value::Null
                }),
                "sideThreadOfWait" => json_of(
                    waits.side_thread_of_wait(s(&op["agentId"]), s(&op["waitId"])),
                    |v| json!(v),
                ),
                "wakeForRun" => json_of(
                    waits.wake_for_run(
                        WakeRun {
                            agent_id: s(&op["agentId"]),
                            routine_id: s(&op["routineId"]),
                        },
                        s(&op["deliveryId"]),
                        opt(&op["waitId"]),
                        opt(&op["runTaskId"]),
                    ),
                    |chats| {
                        Value::Array(
                            chats
                                .into_iter()
                                .map(|(chat, ids)| json!([chat, ids]))
                                .collect(),
                        )
                    },
                ),
                "markWoken" => {
                    let ids: Vec<String> = op["waitIds"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|i| s(i).to_string())
                        .collect();
                    json_of(
                        waits.mark_woken(s(&op["agentId"]), &ids, s(&op["deliveryId"])),
                        |_| Value::Null,
                    )
                }
                "countByAgent" => json_of(waits.count_by_agent(), |pairs| {
                    Value::Array(pairs.into_iter().map(|(a, n)| json!([a, n])).collect())
                }),
                "wokenBy" => json_of(waits.woken_by(s(&op["deliveryId"])), Value::Array),
                "addWait" | "setDelivery" => {
                    assert_eq!(calls, 0, "{at}");
                    continue;
                }
                "tool" => {
                    let params = &op["params"];
                    let caller = &op["caller"];
                    let call = ToolCall {
                        tool: s(&params["tool"]),
                        turn_id: s(&params["turnId"]),
                        arguments: params.get("arguments"),
                    };
                    let caller = WaitCaller {
                        agent_id: s(&caller["agentId"]),
                        in_execution_thread: caller["inExecutionThread"].as_bool().unwrap(),
                    };
                    let outcome = waits.handle_tool(&call, &caller);
                    if let Ok(Some(answer)) = &outcome
                        && answer.success
                    {
                        tools_ok += 1;
                    }
                    json_of(outcome, |answer| {
                        answer.map_or(
                            Value::Null,
                            |a| json!({ "success": a.success, "text": a.text }),
                        )
                    })
                }
                other => panic!("{at}: unknown op {other}"),
            };
            script.finished();
            assert_eq!(error, op["err"], "{at}: error");
            assert_eq!(ret, op["ret"], "{at}: return value");
            ops_checked += 1;
            calls_checked += calls;
        }
    }
    assert!(ops_checked > 1_500, "{ops_checked}");
    assert!(calls_checked > 2_000, "{calls_checked}");
    assert!(tools_ok > 200, "{tools_ok}");
}

#[test]
fn sign_in_waits_match_the_ts_class() {
    let all = fixture();
    let (mut events_checked, mut ops_checked) = (0usize, 0usize);
    for trace in all["signIn"].as_array().unwrap() {
        let existing: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(
            ["ag", "ag2", "ag3"].iter().map(|a| a.to_string()).collect(),
        ));
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let waits = ProviderSignInWaits::new({
            let (existing, asked) = (existing.clone(), asked.clone());
            move |agent| {
                asked.lock().unwrap().push(agent.to_string());
                existing.lock().unwrap().contains(agent)
            }
        });
        let mut events = waits.subscribe();
        for (n, op) in trace["ops"].as_array().unwrap().iter().enumerate() {
            let at = format!("signIn seed {} op {n} {}", trace["seed"], op["op"]);
            asked.lock().unwrap().clear();
            match s(&op["op"]) {
                "note" => waits.note(s(&op["agentId"]), s(&op["provider"])),
                "status" => {
                    let list: Vec<(String, String)> = op["status"]
                        .get("providers")
                        .and_then(Value::as_array)
                        .map(|l| {
                            l.iter()
                                .map(|p| (s(&p["id"]).to_string(), s(&p["state"]).to_string()))
                                .collect()
                        })
                        .unwrap_or_default();
                    let providers: Vec<ProviderState<'_>> = list
                        .iter()
                        .map(|(id, state)| ProviderState { id, state })
                        .collect();
                    waits.status_changed(&providers);
                }
                "remove" => {
                    existing.lock().unwrap().remove(s(&op["agentId"]));
                }
                other => panic!("{at}: unknown op {other}"),
            }
            let mut got = Vec::new();
            while let Ok(event) = events.try_recv() {
                got.push(json!({ "agentId": event.agent_id, "provider": event.provider }));
            }
            assert_eq!(Value::Array(got.clone()), op["events"], "{at}: events");
            assert_eq!(
                json!(*asked.lock().unwrap()),
                op["exists"],
                "{at}: agentExists calls"
            );
            events_checked += got.len();
            ops_checked += 1;
        }
    }
    assert!(ops_checked >= 1_600, "{ops_checked}");
    assert!(events_checked > 100, "{events_checked}");
}

// ---- the tokio service ----------------------------------------------------------------------------------------------

/// A store in memory. `gate` makes `list` wait until the test lets it go (to keep a call in flight).
#[derive(Default)]
struct MemStore {
    waits: Mutex<Vec<Value>>,
    entered: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl WaitStore for MemStore {
    fn list(&self, agent_id: &str) -> WaitResult<Vec<Value>> {
        if let Some(tx) = self.entered.lock().unwrap().take() {
            let _ = tx.send(());
            if let Some(rx) = self.release.lock().unwrap().take() {
                let _ = rx.recv();
            }
        }
        Ok(self
            .waits
            .lock()
            .unwrap()
            .iter()
            .filter(|w| w["agentId"] == agent_id)
            .cloned()
            .collect())
    }
    fn get(&self, agent_id: &str, wait_id: &str) -> WaitResult<Option<Value>> {
        Ok(self
            .waits
            .lock()
            .unwrap()
            .iter()
            .find(|w| w["agentId"] == agent_id && w["id"] == wait_id)
            .cloned())
    }
    fn open(&self, input: &OpenWaitInput) -> WaitResult<Value> {
        let mut waits = self.waits.lock().unwrap();
        let wait = json!({
            "id": format!("w{}", waits.len() + 1), "agentId": input.agent_id, "note": input.note,
            "requestMessageId": input.request_message_id, "requestText": input.request_text, "routineId": input.routine_id,
            "createdAt": "2026-01-01T00:00:00.000Z", "wokenAt": null, "wakeDeliveryId": null,
        });
        waits.push(wait.clone());
        Ok(wait)
    }
    fn count(&self, agent_id: &str) -> WaitResult<i64> {
        Ok(self
            .waits
            .lock()
            .unwrap()
            .iter()
            .filter(|w| w["agentId"] == agent_id)
            .count() as i64)
    }
    fn count_by_agent(&self) -> WaitResult<Vec<(String, i64)>> {
        Ok(Vec::new())
    }
    fn delete(&self, agent_id: &str, wait_id: &str) -> WaitResult<bool> {
        let mut waits = self.waits.lock().unwrap();
        let before = waits.len();
        waits.retain(|w| !(w["agentId"] == agent_id && w["id"] == wait_id));
        Ok(waits.len() < before)
    }
    fn for_routine_run(&self, _agent_id: &str, _routine_id: &str) -> WaitResult<Vec<Value>> {
        Ok(Vec::new())
    }
    fn mark_woken(
        &self,
        _agent_id: &str,
        _wait_ids: &[String],
        _delivery_id: &str,
    ) -> WaitResult<()> {
        Ok(())
    }
    fn woken_by(&self, _delivery_id: &str) -> WaitResult<Vec<Value>> {
        Ok(Vec::new())
    }
}

struct MemMailbox;

impl WaitMailbox for MemMailbox {
    fn delivery_status(&self, _delivery_id: &str) -> WaitResult<Option<String>> {
        Ok(None)
    }
    fn task_id_for_delivery(&self, _delivery_id: &str) -> WaitResult<Option<String>> {
        Ok(None)
    }
    fn find_deliveries_by_turn(
        &self,
        _agent_id: &str,
        _turn_id: &str,
    ) -> WaitResult<Vec<DeliveryRef>> {
        Ok(vec![DeliveryRef {
            id: "d1".into(),
            text: "please wait".into(),
            sender_kind: "user".into(),
        }])
    }
}

#[derive(Default)]
struct MemHooks {
    emitted: Mutex<Vec<Value>>,
}

impl WaitsHooks for MemHooks {
    fn emit_waits_changed(&self, snapshot: &Value) {
        self.emitted.lock().unwrap().push(snapshot.clone());
    }
    fn owns_routine(&self, _agent_id: &str, _routine_id: &str) -> bool {
        true
    }
    fn has_routine(&self, _agent_id: &str) -> bool {
        true
    }
    fn require_known_agent(&self, agent_id: &str) -> Result<(), String> {
        Err(format!("Unknown agent {agent_id}."))
    }
    fn is_side_thread(&self, _agent_id: &str, _task_id: &str) -> bool {
        false
    }
}

fn service(store: Arc<MemStore>, hooks: Arc<MemHooks>) -> WaitsService {
    WaitsService::new(store, Arc::new(MemMailbox), hooks, |agent| agent == "ag")
}

#[tokio::test]
async fn service_opens_a_wait_and_broadcasts_the_change() {
    let (store, hooks) = (Arc::new(MemStore::default()), Arc::new(MemHooks::default()));
    let service = service(store.clone(), hooks.clone());
    let mut changes = service.subscribe();
    let answer = service
        .handle_tool(
            "await_event",
            "turn1",
            Some(json!({ "note": "  call me back " })),
            "ag",
            false,
        )
        .await
        .unwrap()
        .expect("a wait tool");
    assert!(answer.success, "{}", answer.text);
    let text: Value = serde_json::from_str(&answer.text).unwrap();
    assert_eq!(text["waitId"], "w1");
    assert_eq!(text["openWaits"], 1);
    assert_eq!(text["limit"], 20);
    // the snapshot reached the host hook and the channel, and holds the wait with the trimmed note
    let snapshot = changes.recv().await.unwrap();
    assert_eq!(snapshot["agentId"], "ag");
    assert_eq!(snapshot["waits"][0]["note"], "call me back");
    assert_eq!(hooks.emitted.lock().unwrap().clone(), vec![snapshot]);
    // an unknown tool is not ours; a bad argument is the zod text
    assert!(
        service
            .handle_tool("other", "turn1", None, "ag", false)
            .await
            .unwrap()
            .is_none()
    );
    let bad = service
        .handle_tool(
            "close_wait",
            "turn1",
            Some(json!({ "waitId": "" })),
            "ag",
            false,
        )
        .await
        .unwrap()
        .unwrap();
    assert!(!bad.success);
    assert!(bad.text.contains("Too small"), "{}", bad.text);
    // a plain call and the cancel
    assert_eq!(
        service.list("ag").await.unwrap()["waits"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    service.cancel("ag", "w1").await.unwrap();
    assert_eq!(
        service.cancel("ag", "w1").await,
        Err(WaitError::Wait(
            "This wait is not open. The agent closed it, or someone cancelled it.".into()
        ))
    );
    assert_eq!(changes.recv().await.unwrap()["waits"], json!([]));
}

#[tokio::test]
async fn service_sign_in_events_go_over_the_channel() {
    let service = service(Arc::new(MemStore::default()), Arc::new(MemHooks::default()));
    let mut events = service.sign_in().subscribe();
    service.sign_in().note("ag", "codex");
    service.sign_in().note("ag", "codex");
    service.sign_in().note("gone", "claude");
    assert_eq!(events.recv().await.unwrap().provider, "codex");
    assert_eq!(events.recv().await.unwrap().agent_id, "gone");
    // `gone` does not exist and `ag` is waiting for codex, which is available: both are dropped, so a new note is an event again
    service.sign_in().status_changed(&[ProviderState {
        id: "codex",
        state: "available",
    }]);
    service.sign_in().note("ag", "codex");
    assert_eq!(events.recv().await.unwrap().agent_id, "ag");
}

#[tokio::test]
async fn run_ends_after_the_calls_in_flight() {
    let store = Arc::new(MemStore::default());
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    *store.entered.lock().unwrap() = Some(entered_tx);
    *store.release.lock().unwrap() = Some(release_rx);
    let service = service(store, Arc::new(MemHooks::default()));
    let cancel = CancellationToken::new();
    let running = tokio::spawn({
        let (service, cancel) = (service.clone(), cancel.clone());
        async move { service.run(cancel).await }
    });
    let call = tokio::spawn({
        let service = service.clone();
        async move { service.list("ag").await }
    });
    // the store call is blocked in its thread: the runtime is not
    tokio::task::spawn_blocking(move || entered_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(service.count_by_agent().await.is_ok());
    cancel.cancel();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !running.is_finished(),
        "the service ended while a call was in flight"
    );
    let stopped = service.list("ag").await;
    assert!(matches!(stopped, Err(WaitError::Other(_))), "{stopped:?}");
    release_tx.send(()).unwrap();
    assert!(call.await.unwrap().is_ok());
    tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .expect("the service ends")
        .unwrap();
}
