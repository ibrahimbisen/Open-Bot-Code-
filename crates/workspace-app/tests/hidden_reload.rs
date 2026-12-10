//! Replays `crates/tauri-shell/src/ws_groups/fixtures/hidden-reload.json`, recorded from the Electron code by
//! `tools/record-hidden-reload.test.ts`, against `codebot_workspace_app::hidden_reload`:
//! - `readHiddenReloadPolicy` for 127 environments (JavaScript `Number()` texts among them);
//! - the `hidden-reload:answer` handler (main window check, answer check, the reply the watch gets);
//! - 8 scenarios of `followHiddenReload` on a fake window with fake timers. This test is the timer driver: the
//!   interval fires every `checkMs` from the start, the open request's time limit at its deadline, the interval
//!   first when both fall on the same millisecond (as the fake timers order them). Every firing and every effect
//!   (sends with their delivery, log lines with their fields, reloads) must come in the recorded order.
use codebot_workspace_app::hidden_reload::{
    self, Answer, Host, Level, PACKAGED_POLICY, Policy, Watch, answer_request, read_policy,
};
use serde_json::{Map, Value, json};

fn fixture() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../tauri-shell/src/ws_groups/fixtures/hidden-reload.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// JSON equality with numbers compared by value (`600000` and `600000.0` are the same number).
fn same(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(key, value)| b.get(key).is_some_and(|other| same(value, other)))
        }
        _ => left == right,
    }
}

fn policy_value(policy: Option<Policy>) -> Value {
    serde_json::to_value(policy).unwrap()
}

#[test]
fn the_policy_reads_the_environment_as_electron() {
    let fixture = fixture();
    assert!(same(&policy_value(Some(PACKAGED_POLICY)), &fixture["packaged"]));
    let cases = fixture["policies"].as_array().unwrap();
    assert_eq!(cases.len(), 127);
    for case in cases {
        let env = case["env"].as_object().unwrap().clone();
        let packaged = case["packaged"].as_bool().unwrap();
        let policy = read_policy(|name| env.get(name).and_then(Value::as_str).map(str::to_owned), packaged);
        assert!(same(&policy_value(policy), &case["policy"]), "{case}: got {policy:?}");
    }
}

#[test]
fn the_answer_channel_checks_as_electron() {
    let fixture = fixture();
    let cases = fixture["answers"].as_array().unwrap();
    assert_eq!(cases.len(), 26);
    for case in cases {
        // The recorder writes a missing payload as "<undefined>"; the shell gets no argument, read as `null`.
        let payload = match &case["payload"] {
            Value::String(text) if text == "<undefined>" => Value::Null,
            other => other.clone(),
        };
        let replies = case["replies"].as_array().unwrap();
        match answer_request(case["mainWindow"].as_bool().unwrap(), &payload) {
            Ok(answer) => {
                assert_eq!(case["answer"], Value::Null, "{case}");
                assert_eq!(replies.len(), 1, "{case}");
                let reply = &replies[0];
                assert_eq!(reply["requestId"], json!(answer.request_id), "{case}");
                assert_eq!(reply["blockers"], json!(answer.blockers), "{case}");
                assert_eq!(reply["memoryMb"].as_f64(), Some(answer.memory_mb), "{case}");
            }
            Err(message) => {
                assert_eq!(case["error"], json!({ "name": "Error", "message": message }), "{case}");
                assert!(replies.is_empty(), "{case}");
            }
        }
    }
}

/// The fake window and dependencies of the recorder (`World`), and the effects the watch makes.
struct FakeHost {
    visible: bool,
    minimized: bool,
    destroyed: bool,
    contents_destroyed: bool,
    loading: bool,
    crashed: bool,
    audible: bool,
    devtools: bool,
    can_reload: bool,
    app_blockers: Vec<String>,
    policy: Option<Policy>,
    deliver: bool,
    ids: u32,
    reload_pending: bool,
    effects: Vec<Value>,
}

impl FakeHost {
    fn new(policy: Policy) -> Self {
        Self {
            visible: true,
            minimized: false,
            destroyed: false,
            contents_destroyed: false,
            loading: false,
            crashed: false,
            audible: false,
            devtools: false,
            can_reload: true,
            app_blockers: Vec::new(),
            policy: Some(policy),
            deliver: true,
            ids: 0,
            reload_pending: false,
            effects: Vec::new(),
        }
    }

    fn set(&mut self, changes: &Map<String, Value>) {
        for (key, value) in changes {
            let flag = || value.as_bool().unwrap();
            match key.as_str() {
                "visible" => self.visible = flag(),
                "minimized" => self.minimized = flag(),
                "destroyed" => self.destroyed = flag(),
                "contentsDestroyed" => self.contents_destroyed = flag(),
                "loading" => self.loading = flag(),
                "crashed" => self.crashed = flag(),
                "audible" => self.audible = flag(),
                "devtools" => self.devtools = flag(),
                "canReload" => self.can_reload = flag(),
                "deliver" => self.deliver = flag(),
                "appBlockers" => {
                    self.app_blockers =
                        value.as_array().unwrap().iter().map(|item| item.as_str().unwrap().to_owned()).collect();
                }
                "policy" => self.policy = serde_json::from_value(value.clone()).unwrap(),
                other => panic!("unknown world key {other}"),
            }
        }
    }
}

impl Host for FakeHost {
    fn policy(&self) -> Option<Policy> {
        self.policy
    }
    fn window_destroyed(&self) -> bool {
        self.destroyed
    }
    fn hidden(&self) -> bool {
        !self.visible || self.minimized
    }
    fn page_busy(&self) -> bool {
        self.contents_destroyed || self.loading || self.crashed
    }
    fn can_reload(&self) -> bool {
        self.can_reload
    }
    fn app_blockers(&self) -> Vec<String> {
        self.app_blockers.clone()
    }
    fn audible(&self) -> bool {
        self.audible
    }
    fn devtools_open(&self) -> bool {
        self.devtools
    }
    fn new_request_id(&mut self) -> String {
        self.ids += 1;
        format!("request-{}", self.ids)
    }
    fn send_request(&mut self, request_id: &str) -> bool {
        self.effects.push(json!({
            "send": hidden_reload::REQUEST_EVENT,
            "payload": { "requestId": request_id },
            "delivered": self.deliver,
        }));
        self.deliver
    }
    fn reload(&mut self) {
        self.effects.push(json!({ "reload": true }));
        self.reload_pending = true;
    }
    fn log(&mut self, level: Level, message: &str, fields: Value) {
        self.effects.push(json!({ "log": level.name(), "message": message, "fields": fields }));
    }
}

/// The scenario's timers: the interval from the start, and the time limit of each request (`setTimeout` number `n`
/// is the limit of `request-n`: the watch makes one per request).
struct Driver {
    now: f64,
    check_ms: f64,
    checks: u32,
}

impl Driver {
    fn next_check(&self, watch: &Watch) -> Option<f64> {
        (!watch.is_closed()).then(|| f64::from(self.checks + 1) * self.check_ms)
    }

    /// Fires every timer due up to `until`, in order, as the fake timers do.
    fn advance(&mut self, until: f64, watch: &mut Watch, host: &mut FakeHost) {
        loop {
            let check = self.next_check(watch).filter(|at| *at <= until);
            let limit = watch.answer_deadline().filter(|at| *at <= until);
            let check_first = match (check, limit) {
                (None, None) => break,
                (Some(check), Some(limit)) => check <= limit,
                (check, _) => check.is_some(),
            };
            if let (true, Some(at)) = (check_first, check) {
                self.now = at;
                self.checks += 1;
                host.effects.push(json!({ "timer": "check", "at": at }));
                watch.check(at, host);
            } else if let Some(at) = limit {
                self.now = at;
                let index: u32 = watch.open_request().unwrap().strip_prefix("request-").unwrap().parse().unwrap();
                host.effects.push(json!({ "timer": "answer-timeout", "index": index, "at": at }));
                watch.answer_timeout(at);
            }
        }
        self.now = until;
    }
}

fn reply(value: &Value) -> Answer {
    Answer {
        request_id: value["requestId"].as_str().unwrap().to_owned(),
        blockers: value["blockers"].as_array().unwrap().iter().map(|item| item.as_str().unwrap().to_owned()).collect(),
        memory_mb: value["memoryMb"].as_f64().unwrap(),
    }
}

#[test]
fn the_watch_follows_the_recorded_scenarios() {
    let fixture = fixture();
    let scenarios = fixture["scenarios"].as_array().unwrap();
    assert_eq!(scenarios.len(), 8);
    let mut steps_seen = 0;
    for scenario in scenarios {
        let name = scenario["name"].as_str().unwrap();
        let start: Policy = serde_json::from_value(scenario["policy"].clone()).unwrap();
        let mut host = FakeHost::new(start);
        let mut watch = Watch::new(0.0);
        let mut driver = Driver { now: 0.0, check_ms: start.check_ms, checks: 0 };
        for (number, step) in scenario["steps"].as_array().unwrap().iter().enumerate() {
            host.effects.clear();
            if let Some(ms) = step.get("advance") {
                driver.advance(driver.now + ms.as_f64().unwrap(), &mut watch, &mut host);
            } else if let Some(changes) = step.get("set") {
                host.set(changes.as_object().unwrap());
            } else if let Some(event) = step.get("emit") {
                match event.as_str().unwrap() {
                    "show" | "restore" | "focus" => watch.shown(),
                    "did-navigate" => watch.navigated(driver.now),
                    "closed" => watch.closed(),
                    other => panic!("unknown event {other}"),
                }
            } else if let Some(answer) = step.get("answer") {
                watch.answer(&reply(answer), &mut host);
            } else if let Some(done) = step.get("reloadDone") {
                let pending = std::mem::take(&mut host.reload_pending);
                assert_eq!(Some(pending), step["pending"].as_bool(), "{name}, step {number}: a reload was pending");
                if pending {
                    let result = match done.as_str().unwrap() {
                        "resolve" => Ok(()),
                        _ => Err("The page did not load.".to_owned()),
                    };
                    watch.reload_settled(result, &mut host);
                }
            } else {
                panic!("{name}, step {number}: unknown step {step}");
            }
            assert_eq!(Some(driver.now), step["now"].as_f64(), "{name}, step {number}: the time");
            assert!(
                same(&Value::Array(host.effects.clone()), &step["effects"]),
                "{name}, step {number} {step}\n  got {}",
                Value::Array(host.effects.clone())
            );
            steps_seen += 1;
        }
    }
    assert!(steps_seen > 100, "{steps_seen} steps");
}
