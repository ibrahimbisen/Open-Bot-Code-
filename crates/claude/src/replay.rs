//! A fake `claude` CLI that replays one segment of a golden trace. Used for deterministic tests:
//! it emits recorded `out` lines, waits for the host's `in` lines, and rewrites request ids so the
//! recorded control responses answer the host's real request ids.
use serde_json::{Value, json};
use std::{collections::HashMap, io::{BufRead, Write}, time::Duration};

struct Ev {
    out: bool,
    line: String,
    pause: Option<u64>,
    exit: Option<i32>,
}

struct Record(Option<std::fs::File>);

impl Record {
    fn open(path: Option<&str>) -> Self {
        Record(path.and_then(|path| std::fs::OpenOptions::new().create(true).append(true).open(path).ok()))
    }

    fn write(&mut self, value: Value) {
        if let Some(file) = &mut self.0 {
            let _ = writeln!(file, "{value}");
            let _ = file.flush();
        }
    }
}

fn load(trace: &str, segment: usize) -> Vec<Ev> {
    let mut segs: Vec<Vec<Ev>> = Vec::new();
    for l in trace.lines().filter(|l| !l.trim().is_empty()) {
        let o: Value = serde_json::from_str(l).expect("golden line");
        let d = o["d"].as_str().unwrap_or("");
        if d == "args" {
            segs.push(Vec::new());
            continue;
        }
        let event = Ev {
            out: d != "in",
            line: o["l"].as_str().unwrap_or("").to_string(),
            pause: if d == "pause" { o["ms"].as_u64() } else { None },
            exit: if d == "exit" { o["code"].as_i64().map(|code| code as i32) } else { None },
        };
        segs.last_mut().expect("args line first").push(event);
    }
    let mut evs = segs.swap_remove(segment);
    // The host waits for the initialize answer before it sends the first user message; the SDK did not.
    if let Some(first_in) = evs.iter().position(|e| !e.out)
        && let Some(resp) = evs.iter().position(|e| e.out && e.line.contains("\"control_response\""))
            && resp > first_in + 1 {
                let e = evs.remove(resp);
                evs.insert(first_in + 1, e);
            }
    evs
}

pub fn run_fake_cli_recording(trace: &str, segment: usize, record: Option<&str>) -> i32 {
    let mut record = Record::open(record);
    record.write(json!({ "argv": std::env::args().skip(1).collect::<Vec<_>>() }));
    let env: serde_json::Map<String, Value> = std::env::vars().map(|(name, value)| (name, Value::String(value))).collect();
    record.write(json!({ "env": env }));
    let code = replay_lines(trace, segment, &mut record);
    record.write(json!({ "end": code }));
    code
}

pub fn run_fake_cli(trace: &str, segment: usize) -> i32 {
    replay_lines(trace, segment, &mut Record(None))
}

fn replay_lines(trace: &str, segment: usize, record: &mut Record) -> i32 {
    let evs = load(trace, segment);
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut out = std::io::stdout().lock();
    let mut ids: HashMap<String, String> = HashMap::new();
    let mut pending_in: Vec<String> = Vec::new();
    let mut idx = 0;
    while idx < evs.len() {
        let ev = &evs[idx];
        if let Some(ms) = ev.pause {
            std::thread::sleep(Duration::from_millis(ms));
            idx += 1;
            continue;
        }
        if let Some(code) = ev.exit {
            return code;
        }
        if ev.out {
            let mut line = ev.line.clone();
            for (golden, actual) in &ids {
                line = line.replace(&format!("\"request_id\":\"{golden}\""), &format!("\"request_id\":\"{actual}\""));
            }
            let _ = writeln!(out, "{line}");
            let _ = out.flush();
        } else {
            let mut buf = String::new();
            match input.read_line(&mut buf) {
                Ok(0) | Err(_) => return 0, // host closed stdin: normal end
                Ok(_) => {}
            }
            record.write(json!({ "in": buf.trim() }));
            let actual: Value = serde_json::from_str(buf.trim()).unwrap_or(Value::Null);
            let golden: Value = serde_json::from_str(&ev.line).unwrap_or(Value::Null);
            if actual["type"] != golden["type"] || actual["request"]["subtype"] != golden["request"]["subtype"] {
                record.write(json!({ "mismatch": { "expected": ev.line, "actual": buf.trim() } }));
                eprintln!("fake-cli: expected host line {} but got {}", ev.line.chars().take(120).collect::<String>(), buf.trim().chars().take(120).collect::<String>());
                return 3;
            }
            if golden["type"] == "control_request"
                && let (Some(g), Some(a)) = (golden["request_id"].as_str(), actual["request_id"].as_str()) {
                    ids.insert(g.to_string(), a.to_string());
                }
            pending_in.push(buf);
        }
        idx += 1;
    }
    // Keep the pipe open until the host closes it, like a CLI that waits for more input.
    let mut rest = String::new();
    while input.read_line(&mut rest).map(|n| n > 0).unwrap_or(false) {
        record.write(json!({ "in": rest.trim(), "after": true }));
        rest.clear();
    }
    0
}
