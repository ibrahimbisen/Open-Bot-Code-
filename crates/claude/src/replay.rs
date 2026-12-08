//! A fake `claude` CLI that replays one segment of a golden trace. Used for deterministic tests:
//! it emits recorded `out` lines, waits for the host's `in` lines, and rewrites request ids so the
//! recorded control responses answer the host's real request ids.
use serde_json::Value;
use std::{collections::HashMap, io::{BufRead, Write}};

struct Ev {
    out: bool,
    line: String,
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
        segs.last_mut().expect("args line first").push(Ev { out: d == "out", line: o["l"].as_str().unwrap_or("").to_string() });
    }
    let mut evs = segs.swap_remove(segment);
    // The host waits for the initialize answer before it sends the first user message; the SDK did not.
    if let Some(first_in) = evs.iter().position(|e| !e.out) {
        if let Some(resp) = evs.iter().position(|e| e.out && e.line.contains("\"control_response\"")) {
            if resp > first_in + 1 {
                let e = evs.remove(resp);
                evs.insert(first_in + 1, e);
            }
        }
    }
    evs
}

/// Returns the process exit code.
pub fn run_fake_cli(trace: &str, segment: usize) -> i32 {
    let evs = load(trace, segment);
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut out = std::io::stdout().lock();
    let mut ids: HashMap<String, String> = HashMap::new();
    let mut pending_in: Vec<String> = Vec::new();
    let mut idx = 0;
    while idx < evs.len() {
        let ev = &evs[idx];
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
            let actual: Value = serde_json::from_str(buf.trim()).unwrap_or(Value::Null);
            let golden: Value = serde_json::from_str(&ev.line).unwrap_or(Value::Null);
            if actual["type"] != golden["type"] || actual["request"]["subtype"] != golden["request"]["subtype"] {
                eprintln!("fake-cli: expected host line {} but got {}", ev.line.chars().take(120).collect::<String>(), buf.trim().chars().take(120).collect::<String>());
                return 3;
            }
            if golden["type"] == "control_request" {
                if let (Some(g), Some(a)) = (golden["request_id"].as_str(), actual["request_id"].as_str()) {
                    ids.insert(g.to_string(), a.to_string());
                }
            }
            pending_in.push(buf);
        }
        idx += 1;
    }
    // Keep the pipe open until the host closes it, like a CLI that waits for more input.
    let mut rest = String::new();
    while input.read_line(&mut rest).map(|n| n > 0).unwrap_or(false) {
        rest.clear();
    }
    0
}
