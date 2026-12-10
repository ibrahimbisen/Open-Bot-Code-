//! Replays `tests/fixtures/delta-buffer.json`: the real DeltaBuffer under a fake clock with a scripted database.
//! The host checks every database call and emitted event against the recorded log, in order.
use codebot_runtime::delta_buffer::*;
use serde_json::{Value, json};

struct Host<'a> {
    log: &'a [Value],
    next: usize,
    at: String,
}

impl Host<'_> {
    fn pop(&mut self, kind: &str) -> &Value {
        let entry = self.log.get(self.next).unwrap_or_else(|| panic!("{}: unexpected extra {kind}", self.at));
        assert_eq!(entry["h"], kind, "{}: entry {}", self.at, self.next);
        self.next += 1;
        entry
    }
}

fn write_json(w: &Write) -> Value {
    json!({ "snapshot": format!("{}/{}", w.agent_id, w.thread_id), "messageId": w.message_id, "eventType": "response.delta-flushed",
            "detail": { "turnId": w.turn_id, "messageId": w.message_id, "bytes": w.bytes } })
}

fn outcome(v: &Value) -> Result<u64, Failure> {
    match v.as_str() {
        Some("storage") => Err(Failure::Storage),
        Some("other") => Err(Failure::Other),
        _ => Ok(v.as_u64().unwrap()),
    }
}

impl DeltaHost for Host<'_> {
    fn persist_one(&mut self, write: &Write) -> Result<u64, Failure> {
        let at = self.at.clone();
        let entry = self.pop("one").clone();
        assert_eq!(write_json(write), entry["write"], "{at}");
        outcome(&entry["out"])
    }
    fn persist_many(&mut self, writes: &[Write]) -> Result<Vec<Result<u64, Failure>>, Failure> {
        let at = self.at.clone();
        let entry = self.pop("many").clone();
        assert_eq!(Value::Array(writes.iter().map(write_json).collect::<Vec<_>>()), entry["writes"], "{at}");
        match entry["out"]["all"].as_str() {
            Some("storage") => Err(Failure::Storage),
            Some(_) => Err(Failure::Other),
            None => Ok(entry["out"]["items"].as_array().unwrap().iter().map(outcome).collect()),
        }
    }
    fn reserve_revision(&mut self) -> Result<u64, Failure> {
        let entry = self.pop("reserve").clone();
        outcome(&entry["out"])
    }
    fn emit(&mut self, event: DeltaEvent) {
        let at = self.at.clone();
        let entry = self.pop("emit").clone();
        assert_eq!(event.to_digest_json(), entry["event"], "{at}");
    }
}

#[test]
fn traces_match_ts_under_fake_clock() {
    let path = format!("{}/tests/fixtures/delta-buffer.json", env!("CARGO_MANIFEST_DIR"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let texts: Vec<String> = all["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().to_string()).collect();
    let (mut ops_checked, mut thrown_checked, mut entries) = (0, 0, 0);
    for trace in all["traces"].as_array().unwrap() {
        let mut buffer = DeltaBuffer::new();
        for (n, op) in trace["ops"].as_array().unwrap().iter().enumerate() {
            let at = format!("seed {} op {n} {}", trace["seed"], op["op"]);
            let log = op["log"].as_array().unwrap();
            let mut host = Host { log, next: 0, at: at.clone() };
            buffer.set_now(op["before"].as_f64().unwrap());
            let text = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
            let result = match op["op"].as_str().unwrap() {
                "buffer" => {
                    let d = &op["delta"];
                    buffer.buffer(
                        PendingDelta {
                            agent_id: text(d, "agentId"),
                            external_thread_id: text(d, "externalThreadId"),
                            public_thread_id: text(d, "publicThreadId"),
                            turn_id: text(d, "turnId"),
                            message_id: text(d, "messageId"),
                            text: texts[op["text"].as_u64().unwrap() as usize].clone(),
                            created_at: text(d, "createdAt"),
                        },
                        &mut host,
                    )
                }
                "flush" => buffer.flush(op["key"].as_str().unwrap(), &mut host),
                "flushTurn" => buffer.flush_turn(op["turnId"].as_str().unwrap(), &mut host),
                "saveAgent" => buffer.save_agent(op["agentId"].as_str().unwrap(), &mut host),
                "dispose" => {
                    buffer.dispose(&mut host);
                    Ok(())
                }
                "advance" => buffer.advance_to(op["to"].as_f64().unwrap(), &mut host),
                other => panic!("{other}"),
            };
            assert_eq!(host.next, log.len(), "{at}: calls the TS code made and Rust did not");
            assert_eq!(result.is_err(), !op["thrown"].is_null(), "{at}: thrown");
            assert_eq!(buffer.now(), op["now"].as_f64().unwrap(), "{at}");
            entries += log.len();
            thrown_checked += usize::from(result.is_err());
            ops_checked += 1;
        }
    }
    assert!(ops_checked >= 2_800 && thrown_checked > 20 && entries > 1_000, "{ops_checked} {thrown_checked} {entries}");
}
