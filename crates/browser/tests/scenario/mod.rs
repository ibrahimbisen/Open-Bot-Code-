//! Scenario runner shared by `tests/engine.rs` and `examples/golden_engine.rs`: plays a scenario file
//! (see `tools/ts-engine.ts`) with the Rust tab and returns the same step records as the TS tool.
#![allow(dead_code)]
use codebot_browser::tab::Tab;
use serde_json::{Value, json};
use std::time::Duration;

pub fn view(e: &Value) -> Value {
    let kind = e["ref"].as_str().unwrap_or("").split(':').nth(1) == Some("main");
    let frame = if e["frame"].is_null() {
        Value::Null
    } else {
        let u = e["frame"]["url"].as_str().unwrap_or("");
        json!({"url": strip_port(u)})
    };
    json!({"ref": if kind {"main"} else {"frame"}, "role": e["role"], "name": e["name"], "description": e["description"], "tag": e["tag"],
           "value": e["value"], "disabled": e["disabled"], "states": e["states"], "frame": frame})
}

/// `:12345` -> `:PORT` like the TS tool.
fn strip_port(u: &str) -> String {
    let mut out = String::new();
    let mut chars = u.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if c == ':' && chars.peek().is_some_and(char::is_ascii_digit) {
            out.push_str("PORT");
            while chars.peek().is_some_and(char::is_ascii_digit) {
                chars.next();
            }
        }
    }
    out
}

pub async fn run(tab: &Tab, steps: &[Value]) -> Vec<Value> {
    let mut elements: Vec<Value> = vec![];
    let mut out = vec![];
    for step in steps {
        let mut rec = step.clone();
        let op = step["op"].as_str().unwrap_or("");
        let find = |elements: &[Value]| -> String {
            let f = &step["find"];
            let hits: Vec<&Value> = elements
                .iter()
                .filter(|e| {
                    e["role"] == f["role"]
                        && e["name"] == f["name"]
                        && f["frame"].as_str().is_none_or(|x| e["frame"]["url"].as_str().unwrap_or("").contains(x))
                })
                .collect();
            hits[f["nth"].as_u64().unwrap_or(0) as usize]["ref"].as_str().unwrap().to_string()
        };
        let res: Result<(), String> = match op {
            "snapshot" => {
                let s = tab.snapshot(true).await.map_err(|e| e.to_string());
                match s {
                    Ok(s) => {
                        elements = s.elements.clone();
                        rec["result"] = json!({"text": s.text, "truncated": s.truncated, "elements": s.elements.iter().map(view).collect::<Vec<_>>()});
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            "hover" => tab.hover_ref(&find(&elements)).await.map(|_| ()).map_err(|e| e.to_string()),
            "click" => tab.click_ref(&find(&elements)).await.map(|_| ()).map_err(|e| e.to_string()),
            "setChecked" => tab
                .set_checked(&find(&elements), step["checked"].as_bool().unwrap_or(true))
                .await
                .map(|_| ())
                .map_err(|e| e.to_string()),
            "type" => tab
                .type_text(Some(&find(&elements)), step["text"].as_str().unwrap_or(""), true)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string()),
            "eval" => {
                let v = tab.eval(step["expression"].as_str().unwrap_or("")).await.map_err(|e| e.to_string());
                match v {
                    Ok(v) => {
                        rec["result"] = v;
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            "wait" => {
                tokio::time::sleep(Duration::from_millis(step["ms"].as_u64().unwrap_or(0))).await;
                Ok(())
            }
            other => Err(format!("unknown op {other}")),
        };
        match res {
            Ok(()) => rec["ok"] = json!(true),
            Err(e) => {
                rec["ok"] = json!(false);
                rec["error"] = json!(e);
            }
        }
        if !["snapshot", "eval", "wait"].contains(&op) {
            tokio::time::sleep(Duration::from_millis(150)).await;
            rec["log"] = tab.eval("JSON.stringify(window.__log || [])").await.unwrap_or(Value::Null);
        }
        out.push(rec);
    }
    out
}
