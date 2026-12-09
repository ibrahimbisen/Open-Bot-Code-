//! Replays `tests/fixtures/routine-timer.json`: random traces of the real `RoutineTimer` under a fake clock. After each
//! operation the process/error log, the pending timer, `held`, and the earliest due time must match.
use codebot_runtime::routine_timer::{Control, RoutineHost, RoutineTimer};
use serde_json::{Value, json};

struct Fake {
    dues: Vec<Option<String>>,
    scripts: Vec<Vec<Value>>,
    running: bool,
    log: Vec<Value>,
}

impl RoutineHost for Fake {
    fn source_count(&self) -> usize {
        self.dues.len()
    }
    fn next_due_at(&self, source: usize) -> Option<String> {
        self.dues[source].clone()
    }
    fn is_running(&self) -> bool {
        self.running
    }
    fn process_due(&mut self, source: usize, now_ms: f64, control: &mut Control) -> Result<(), String> {
        self.log.push(json!({ "k": "process", "i": source, "now": now_ms as i64, "active": control.active() }));
        for step in self.scripts[source].clone() {
            match step["s"].as_str().unwrap() {
                "hold" => control.hold(),
                "release" => control.release(),
                "suspend" => control.suspend(),
                "resume" => control.resume(),
                "arm" => {}
                "active" => self.log.push(json!({ "k": "active", "i": source, "v": control.active() })),
                "due" => self.dues[source] = step["v"].as_str().map(str::to_string),
                "fail" => return Err(step["v"].as_str().unwrap().to_string()),
                other => panic!("{other}"),
            }
        }
        Ok(())
    }
    fn on_error(&mut self, code: &str, error: &str) {
        self.log.push(json!({ "k": "error", "code": code, "message": error }));
    }
}

#[test]
fn routine_timer_matches_ts() {
    let path = format!("{}/tests/fixtures/routine-timer.json", env!("CARGO_MANIFEST_DIR"));
    let traces: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut fires = 0;
    for (t, trace) in traces.iter().enumerate() {
        let count = trace["sourceCount"].as_u64().unwrap() as usize;
        let mut host = Fake { dues: vec![None; count], scripts: vec![vec![]; count], running: true, log: vec![] };
        let mut timer = RoutineTimer::new(trace["perfOffset"].as_f64().unwrap());
        timer.set_now(trace["start"].as_f64().unwrap());
        for (n, op) in trace["ops"].as_array().unwrap().iter().enumerate() {
            host.log.clear();
            let i = op["i"].as_u64().unwrap_or(0) as usize;
            match op["op"].as_str().unwrap() {
                "setDue" => host.dues[i] = op["v"].as_str().map(str::to_string),
                "setScript" => host.scripts[i] = op["steps"].as_array().unwrap().clone(),
                "arm" => timer.arm(&host),
                "suspend" => timer.suspend(),
                "resume" => timer.resume(&host),
                "hold" => timer.hold(),
                "release" => timer.release(&host),
                "running" => host.running = op["v"].as_bool().unwrap(),
                "dispose" => timer.dispose(),
                "advance" => timer.advance_to(&mut host, op["to"].as_f64().unwrap()),
                other => panic!("{other}"),
            }
            let at = format!("trace {t} op {n} {}", op["op"]);
            assert_eq!(Value::Array(host.log.clone()), op["log"], "{at}");
            assert_eq!(timer.pending(), op["pending"].as_f64(), "{at} pending");
            assert_eq!(timer.held(), op["held"].as_bool().unwrap(), "{at} held");
            assert_eq!(timer.next_due_at(&host).map_or(Value::Null, |v| json!(v)), op["next"], "{at} next");
            assert_eq!(timer.now(), op["now"].as_f64().unwrap(), "{at} now");
            fires += host.log.iter().filter(|l| l["k"] == "process").count();
        }
    }
    assert!(fires > 100, "{fires}");
}
