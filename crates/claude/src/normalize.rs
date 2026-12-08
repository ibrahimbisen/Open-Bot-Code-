//! Reduces a wire trace to ordered milestones so a live run can be compared with a golden trace
//! although model text, ids, timestamps and streaming deltas differ between runs.
use serde_json::Value;

/// Splits a trace (`{"d":..,"l":..}` lines) into one milestone list per CLI spawn (`args` line).
pub fn milestones(trace: &str) -> Vec<Vec<String>> {
    let mut segs: Vec<Vec<String>> = Vec::new();
    for line in trace.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(o) = serde_json::from_str::<Value>(line) else { continue };
        let d = o.get("d").and_then(Value::as_str).unwrap_or("");
        let l = o.get("l").and_then(Value::as_str).unwrap_or("");
        if d == "args" {
            segs.push(vec![format!("args:{}", norm_args(l))]);
            continue;
        }
        let Ok(m) = serde_json::from_str::<Value>(l) else { continue };
        if segs.is_empty() {
            segs.push(Vec::new());
        }
        let seg = segs.last_mut().expect("segment exists");
        for tok in tokens(d, &m) {
            if seg.last() != Some(&tok) {
                seg.push(tok);
            }
        }
    }
    for seg in &mut segs {
        // The SDK sends the first user message without waiting for the initialize answer; this client
        // waits. Treat the two orders as the same.
        if let (Some(u), Some(r)) = (
            seg.iter().position(|t| t == "in:user"),
            seg.iter().position(|t| t == "out:resp:success"),
        )
            && r == u + 1 {
                seg.swap(u, r);
            }
    }
    segs
}

fn norm_args(l: &str) -> String {
    let v: Vec<String> = serde_json::from_str(l).unwrap_or_default();
    // The SDK passes `--mcp-config <json>`, the Rust client `--mcp-config=<file>`; both reduce to one token.
    let mut skip_next = false;
    v.into_iter()
        .filter_map(|a| {
            if skip_next {
                skip_next = false;
                return None;
            }
            if a == "--mcp-config" {
                skip_next = true;
                return Some("--mcp-config=<cfg>".to_string());
            }
            Some(a)
        })
        .map(|a| {
            if a.starts_with("--mcp-config=") {
                return "--mcp-config=<cfg>".to_string();
            }
            if a.starts_with("--session-id=") {
                "--session-id=<id>".into()
            } else if a.starts_with("--resume=") {
                "--resume=<id>".into()
            } else {
                a
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn tokens(d: &str, m: &Value) -> Vec<String> {
    let ty = s(m, "type");
    match (d, ty) {
        ("in", "control_request") => {
            let r = &m["request"];
            let st = s(r, "subtype");
            if st == "initialize" {
                let mut keys: Vec<&str> = r.as_object().map(|o| o.keys().map(String::as_str).collect()).unwrap_or_default();
                keys.sort();
                vec![format!("in:req:initialize[{}]", keys.join(","))]
            } else {
                vec![format!("in:req:{st}")]
            }
        }
        ("in", "user") => vec!["in:user".into()],
        ("in", "control_response") => {
            let r = &m["response"]["response"];
            let tag = if r.get("behavior").is_some() {
                s(r, "behavior").to_string()
            } else if r.get("decision").is_some() {
                format!("hook:{}", s(r, "decision"))
            } else if r.get("action").is_some() {
                format!("elicitation:{}", s(r, "action"))
            } else if r.get("mcp_response").is_some() {
                "mcp_response".into()
            } else {
                s(&m["response"], "subtype").to_string()
            };
            vec![format!("in:resp:{tag}")]
        }
        ("out", "control_request") => {
            let r = &m["request"];
            let st = s(r, "subtype");
            let extra = match st {
                "can_use_tool" => s(r, "tool_name").to_string(),
                "hook_callback" => s(&r["input"], "hook_event_name").to_string(),
                "mcp_message" => format!("{}:{}", s(r, "server_name"), s(&r["message"], "method")),
                _ => String::new(),
            };
            vec![format!("out:req:{st}:{extra}")]
        }
        ("out", "control_response") => vec![format!("out:resp:{}", s(&m["response"], "subtype"))],
        ("out", "system") => match s(m, "subtype") {
            "init" => vec![format!("out:init:{}", s(m, "claude_code_version"))],
            // "idle" arrives after the result and is dropped: a client may close before it shows up.
            "session_state_changed" if s(m, "state") != "idle" => vec![format!("out:state:{}", s(m, "state"))],
            "compact_boundary" => vec!["out:compact_boundary".into()],
            _ => vec![],
        },
        ("out", "assistant") => m["message"]["content"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|b| s(b, "type") == "tool_use")
                    .map(|b| format!("out:tool_use:{}", s(b, "name")))
                    .collect()
            })
            .unwrap_or_default(),
        ("out", "user") => m["message"]["content"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|b| match s(b, "type") {
                        "tool_result" => Some(if b.get("is_error").and_then(Value::as_bool) == Some(true) {
                            "out:tool_result:error".to_string()
                        } else {
                            "out:tool_result:ok".to_string()
                        }),
                        "text" if s(b, "text").starts_with("[Request interrupted") => Some("out:interrupted".into()),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default(),
        ("out", "result") => vec![format!(
            "out:result:{}:{}",
            s(m, "subtype"),
            m.get("is_error").and_then(Value::as_bool).unwrap_or(false)
        )],
        _ => vec![],
    }
}
