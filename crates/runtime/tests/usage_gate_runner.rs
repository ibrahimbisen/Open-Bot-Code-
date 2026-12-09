//! Replays `tests/fixtures/usage-gate.json` through the tokio runner: the same random traces of the real `UsageLimitGate`
//! under a fake clock, now with the hook calls going to a `UsageGateHost` fake, the reads answered through futures, and the
//! timers fired from the (manual) clock. After every op the hook calls and all the reads of the gate must match.
use codebot_runtime::provider_request::BoxFuture;
use codebot_runtime::service_clock::ManualClock;
use codebot_runtime::usage_gate_runner::{UsageGateHost, UsageGateRunner, UsageReadService};
use codebot_runtime::usage_limit_gate::{Agent, Effect, LimitKey, UsageLimitGate, num};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

fn fixture() -> Value {
    let path = format!(
        "{}/tests/fixtures/usage-gate.json",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}")))
        .expect("json")
}

fn opt_str(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_string)
}

fn agents_of(v: &Value) -> Vec<Agent> {
    v.as_array().unwrap().iter().map(Agent::from_json).collect()
}

fn limits_json(list: Vec<LimitKey>) -> Value {
    Value::Array(
        list.into_iter()
            .map(|k| {
                let mut o = json!({ "provider": k.provider, "model": k.model });
                if let Some(a) = k.account_id {
                    o["providerAccountId"] = json!(a);
                }
                o
            })
            .collect(),
    )
}

/// The same questions the recorder asks after every op, in the same order.
fn queries(gate: &UsageLimitGate, agents: &[Agent]) -> Value {
    let mut q: Vec<Value> = Vec::new();
    for a in agents {
        q.push(json!(gate.may_drain(&a.id)));
        q.push(json!(gate.passes_over(&a.id)));
        q.push(json!(gate.may_try(&a.id)));
        q.push(json!(gate.failure_key(&a.id, None)));
        q.push(json!(gate.failure_key(&a.id, Some("m2"))));
    }
    q.push(json!(gate.may_drain("nobody")));
    q.push(json!(gate.passes_over("nobody")));
    q.push(json!(gate.may_try("nobody")));
    q.push(json!(gate.failure_key("nobody", None)));
    let mut keys = Vec::new();
    for provider in ["codex", "claude"] {
        for acc in [None, Some("acc1")] {
            for model in ["m1", "m2"] {
                keys.push(LimitKey::new(provider, acc, model));
            }
        }
    }
    for k in &keys {
        q.push(json!(gate.is_limited(k)));
        q.push(json!(gate.return_pending(k)));
        q.push(json!(gate.is_failed(k)));
        q.push(json!(gate.is_spent(k)));
    }
    let wait = |list: &[LimitKey]| gate.backup_wait_end(list).map_or(Value::Null, num);
    q.push(wait(&[]));
    q.push(wait(&keys));
    q.push(wait(&keys[..3]));
    q.push(wait(&keys[3..5]));
    q.push(Value::Array(
        gate.limited_agents()
            .into_iter()
            .map(|(id, at)| json!({ "agentId": id, "resetsAt": at.map_or(Value::Null, num) }))
            .collect(),
    ));
    q.push(limits_json(gate.limited_models()));
    q.push(limits_json(gate.failed_models()));
    Value::Array(q)
}

type ReadAnswer = Result<Option<Value>, String>;

#[derive(Default)]
struct Host {
    log: Mutex<Vec<Value>>,
    agents: Mutex<Vec<Agent>>,
    reads: Mutex<Vec<(u64, oneshot::Sender<ReadAnswer>)>>,
}

impl Host {
    fn push(&self, entry: Value) {
        self.log.lock().unwrap().push(entry);
    }
}

impl UsageGateHost for Host {
    fn agents(&self) -> Vec<Agent> {
        self.agents.lock().unwrap().clone()
    }
    fn emit_usage_limit_reached(
        &self,
        agent_id: &str,
        provider: &str,
        resets_at: Option<f64>,
        agent_count: usize,
    ) {
        self.push(
            Effect::UsageLimitReached {
                agent_id: agent_id.into(),
                provider: provider.into(),
                resets_at,
                agent_count,
            }
            .to_json(),
        );
    }
    fn emit_runtime_snapshot(&self) {
        self.push(Effect::EmitRuntimeSnapshot.to_json());
    }
    fn schedule_drain(&self, agent_id: &str) {
        self.push(Effect::ScheduleDrain(agent_id.into()).to_json());
    }
    fn held(&self, agent_ids: &[String]) {
        self.push(Effect::Held(agent_ids.to_vec()).to_json());
    }
    fn released(&self, limit: &LimitKey) {
        self.push(Effect::Released(limit.clone()).to_json());
    }
    fn read_usage(&self, read_id: u64, limit: &LimitKey) -> BoxFuture<'static, ReadAnswer> {
        self.push(
            Effect::ReadUsage {
                id: read_id,
                limit: limit.clone(),
            }
            .to_json(),
        );
        let (tx, rx) = oneshot::channel();
        self.reads.lock().unwrap().push((read_id, tx));
        Box::pin(async move { rx.await.unwrap_or_else(|_| Err("dropped".into())) })
    }
}

async fn flush() {
    for _ in 0..30 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn traces_match_ts_through_the_runner() {
    let all = fixture();
    let (mut ops_checked, mut effects_checked) = (0usize, 0usize);
    for trace in all["traces"].as_array().unwrap() {
        let seed = &trace["seed"];
        let host = Arc::new(Host::default());
        let mut agents = agents_of(&trace["start"]["agents"]);
        *host.agents.lock().unwrap() = agents.clone();
        let clock = Arc::new(ManualClock::new(trace["start"]["now"].as_f64().unwrap()));
        let runner = UsageGateRunner::new(host.clone(), clock.clone());
        let mut expected_queries = trace["start"]["queries"].clone();
        assert_eq!(
            runner.inspect(|g| queries(g, &agents)),
            expected_queries,
            "seed {seed}: start"
        );
        for (n, op) in trace["ops"].as_array().unwrap().iter().enumerate() {
            let at = format!("seed {seed} op {n} {}", op["op"]);
            if let Some(list) = op.get("agents") {
                agents = agents_of(list);
                *host.agents.lock().unwrap() = agents.clone();
            }
            clock.set(op["before"].as_f64().unwrap());
            let kind = op["op"].as_str().unwrap();
            let agent = opt_str(op, "agentId").unwrap_or_default();
            let model = opt_str(op, "model");
            let account = opt_str(op, "accountId");
            let mut ret = Value::Null;
            match kind {
                "failed" => runner.failed(
                    &agent,
                    model.as_deref(),
                    op["resetDelayMs"].as_f64(),
                    op["spent"].as_bool().unwrap(),
                    op["refused"].as_bool().unwrap(),
                    op["notOffered"].as_bool().unwrap(),
                ),
                "notOffered" => runner.not_offered(&agent, model.as_deref()),
                "reached" => runner.reached(&agent, op["resetsAt"].as_f64(), model.as_deref()),
                "completed" => runner.completed(&agent, model.as_deref()),
                "accountReset" => {
                    runner.account_reset(op["provider"].as_str().unwrap(), account.as_deref())
                }
                "credentialChanged" => {
                    runner.credential_changed(op["provider"].as_str().unwrap(), account.as_deref())
                }
                "retry" => runner.retry(&agent),
                "chosen" => runner.chosen(&agent, &LimitKey::from_json(&op["limit"])),
                "tryStarted" => runner.try_started(&agent),
                "returnConfirmed" => {
                    ret = json!(runner.return_confirmed(&LimitKey::from_json(&op["limit"])))
                }
                "advance" => {
                    clock.set(op["to"].as_f64().unwrap());
                    runner.fire_due();
                }
                "resolve" => {
                    let id = op["id"].as_u64().unwrap();
                    let sender = {
                        let mut reads = host.reads.lock().unwrap();
                        let index = reads
                            .iter()
                            .position(|(read, _)| *read == id)
                            .unwrap_or_else(|| panic!("{at}: no read {id}"));
                        reads.remove(index).1
                    };
                    let answer = if op["usage"] == "fail" {
                        Err("read failed".to_string())
                    } else if op["usage"].is_null() {
                        Ok(None)
                    } else {
                        Ok(Some(op["usage"].clone()))
                    };
                    let _ = sender.send(answer);
                }
                "setAgents" => {}
                "dispose" => runner.dispose(),
                other => panic!("unknown op {other}"),
            }
            flush().await;
            let log = std::mem::take(&mut *host.log.lock().unwrap());
            assert_eq!(Value::Array(log.clone()), op["effects"], "{at}: hook calls");
            assert_eq!(ret, op["ret"], "{at}: return value");
            assert_eq!(
                runner.inspect(|g| g.now()),
                op["now"].as_f64().unwrap(),
                "{at}: clock"
            );
            if let Some(q) = op.get("queries") {
                expected_queries = q.clone();
            }
            assert_eq!(
                runner.inspect(|g| queries(g, &agents)),
                expected_queries,
                "{at}: queries"
            );
            ops_checked += 1;
            effects_checked += log.len();
        }
    }
    assert!(ops_checked > 1_400, "{ops_checked}");
    assert!(effects_checked > 1_000, "{effects_checked}");
}

/// The pump on tokio time: a failure hold ends at its time and the host is told, without any call into the runner.
#[tokio::test(start_paused = true)]
async fn pump_releases_a_failure_hold_on_tokio_time() {
    use tokio_util::sync::CancellationToken;
    let host = Arc::new(Host::default());
    *host.agents.lock().unwrap() = vec![Agent {
        id: "a".into(),
        provider: "codex".into(),
        account_id: None,
        model: "m1".into(),
        usage_limit_return: None,
    }];
    let runner = UsageGateRunner::new(
        host.clone(),
        Arc::new(codebot_runtime::service_clock::TokioClock::new()),
    );
    let cancel = CancellationToken::new();
    let pump = tokio::spawn({
        let runner = runner.clone();
        let cancel = cancel.clone();
        async move { runner.run(cancel).await }
    });
    runner.failed("a", None, None, false, false, false);
    let key = LimitKey::new("codex", None, "m1");
    assert!(runner.is_failed(&key));
    host.log.lock().unwrap().clear();
    // the provider failure hold lasts ten minutes
    tokio::time::advance(Duration::from_secs(9 * 60)).await;
    flush().await;
    assert!(runner.is_failed(&key));
    tokio::time::advance(Duration::from_secs(2 * 60)).await;
    flush().await;
    assert!(!runner.is_failed(&key));
    let log = host.log.lock().unwrap().clone();
    assert!(log.iter().any(|e| e["h"] == "released"), "{log:?}");
    cancel.cancel();
    pump.await.unwrap();
    let _ = (num(1.0), UsageLimitGate::new());
}

#[tokio::test]
async fn read_service_spaces_reads_and_backs_off_after_a_failure() {
    let clock = Arc::new(ManualClock::new(1_000_000.0));
    let service = UsageReadService::new(clock.clone());
    let reads = Arc::new(Mutex::new(0));
    let read_ok = |reads: Arc<Mutex<i32>>| async move {
        *reads.lock().unwrap() += 1;
        Ok::<i32, String>(7)
    };
    // first call reads, the next one inside the 4 minute interval keeps the old value
    assert_eq!(
        service
            .run(|| read_ok(reads.clone()), || -1, |_| false)
            .await,
        Ok(7)
    );
    clock.set(1_000_000.0 + 60_000.0);
    assert_eq!(
        service
            .run(|| read_ok(reads.clone()), || -1, |_| false)
            .await,
        Ok(-1)
    );
    // a stale cache is read again before the interval is over
    assert_eq!(
        service
            .run(
                || read_ok(reads.clone()),
                || -1,
                |read_at| read_at < 1_000_000.0 + 30_000.0
            )
            .await,
        Ok(7)
    );
    assert_eq!(*reads.lock().unwrap(), 2);
    // after the interval a failed read answers the error and the next call waits five minutes
    clock.set(1_000_000.0 + 10.0 * 60_000.0);
    let failed = service
        .run(
            || async { Err::<i32, String>("down".into()) },
            || -1,
            |_| false,
        )
        .await;
    assert_eq!(failed, Err("down".to_string()));
    clock.set(1_000_000.0 + 12.0 * 60_000.0);
    assert_eq!(
        service
            .run(|| read_ok(reads.clone()), || -1, |_| false)
            .await,
        Ok(-1)
    );
    clock.set(1_000_000.0 + 16.0 * 60_000.0);
    assert_eq!(
        service
            .run(|| read_ok(reads.clone()), || -1, |_| false)
            .await,
        Ok(7)
    );
    // a reset during a read makes its outcome count for nothing
    service.reset();
    clock.set(1_000_000.0 + 20.0 * 60_000.0);
    let service = Arc::new(service);
    let (go_tx, go_rx) = oneshot::channel::<()>();
    let running = tokio::spawn({
        let service = service.clone();
        async move {
            service
                .run(
                    || async move {
                        let _ = go_rx.await;
                        Err::<i32, String>("late failure".into())
                    },
                    || -1,
                    |_| false,
                )
                .await
        }
    });
    flush().await;
    service.reset();
    let _ = go_tx.send(());
    assert_eq!(running.await.unwrap(), Err("late failure".to_string()));
    // the failure of the old generation set no back off: the next call reads at once
    assert_eq!(
        service
            .run(|| read_ok(reads.clone()), || -1, |_| false)
            .await,
        Ok(7)
    );
}
