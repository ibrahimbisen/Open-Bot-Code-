//! Scenario runner shared by `tests/engine.rs` and `examples/golden_engine.rs`: plays a scenario file
//! (see `tools/ts-engine.ts`) with the Rust tab and returns the same step records as the TS tool.
#![allow(dead_code)]
use codebot_browser::{input::Button, tab::{ImageFormat, Tab, WaitCondition}, target::{Target, with_deadline}};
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
        // `find` = a ref of the last snapshot, `target` = a BrowserTarget object (css / role / text / point).
        let tgt = |elements: &[Value]| -> Target {
            if step["target"].is_object() {
                Target::from_value(&step["target"]).unwrap()
            } else {
                Target::Ref(find(elements))
            }
        };
        let side = |v: &Value, elements: &[Value]| -> Target {
            if v["kind"].is_string() {
                Target::from_value(v).unwrap()
            } else {
                let hits: Vec<&Value> = elements.iter().filter(|e| e["role"] == v["role"] && e["name"] == v["name"]).collect();
                Target::Ref(hits[v["nth"].as_u64().unwrap_or(0) as usize]["ref"].as_str().unwrap().to_string())
            }
        };
        let deadline = step["deadlineMs"].as_i64().map(|ms| {
            let now = std::time::Instant::now();
            if ms < 0 { now.checked_sub(Duration::from_millis(ms.unsigned_abs())).unwrap_or(now) } else { now + Duration::from_millis(ms as u64) }
        });
        let res: Result<(), String> = with_deadline(deadline, async { match op {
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
            "hover" => tab.hover_target(&tgt(&elements)).await.map(|_| ()).map_err(|e| e.to_string()),
            "click" => tab.click_target(&tgt(&elements), Button::Left, 1, 0).await.map(|_| ()).map_err(|e| e.to_string()),
            "setChecked" => tab
                .set_checked_target(&tgt(&elements), step["checked"].as_bool().unwrap_or(true))
                .await
                .map(|_| ())
                .map_err(|e| e.to_string()),
            "type" => {
                let replace = step["mode"].as_str().is_none_or(|m| m == "replace");
                let target = (step["target"].is_object() || step["find"].is_object()).then(|| tgt(&elements));
                tab.type_with(target.as_ref(), step["text"].as_str().unwrap_or(""), replace, step["submit"] == json!(true))
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
            "screenshot" => {
                let t = tgt(&elements);
                match tab.element_clip(&t).await {
                    Ok(c) => {
                        rec["clip"] = json!({"x": c.0 as i64, "y": c.1 as i64, "width": c.2 as i64, "height": c.3 as i64});
                        tab.screenshot_target(ImageFormat::Png, &t).await.map(|_| ()).map_err(|e| e.to_string())
                    }
                    Err(e) => Err(e.to_string()),
                }
            }
            "clickTargetAt" => {
                let found = tab.click_target_at(step["x"].as_f64().unwrap_or(0.0), step["y"].as_f64().unwrap_or(0.0), step["inPage"] != json!(false)).await;
                rec["result"] = found.map(|(role, name)| if name.is_empty() { json!({"role": role}) } else { json!({"role": role, "name": name}) }).unwrap_or(Value::Null);
                Ok(())
            }
            "select" => {
                let values: Vec<String> = step["values"].as_array().unwrap().iter().filter_map(|v| v.as_str().map(String::from)).collect();
                tab.select_target(&tgt(&elements), &values).await.map(|_| ()).map_err(|e| e.to_string())
            }
            "scroll" => {
                let (dx, dy) = (step["dx"].as_f64().unwrap_or(0.0), step["dy"].as_f64().unwrap_or(0.0));
                if step["target"].is_object() || step["find"].is_object() {
                    tab.scroll_target(&tgt(&elements), dx, dy).await.map_err(|e| e.to_string())
                } else {
                    tab.scroll_by(dx, dy, None).await.map_err(|e| e.to_string())
                }
            }
            "press" => {
                let t = if step["target"].is_object() || step["find"].is_object() { Some(tgt(&elements)) } else { None };
                tab.press_target(step["key"].as_str().unwrap_or(""), t.as_ref()).await.map(|_| ()).map_err(|e| e.to_string())
            }
            "drag" => tab.drag_targets(&side(&step["from"], &elements), &side(&step["to"], &elements)).await.map(|_| ()).map_err(|e| e.to_string()),
            "waitFor" => {
                let c = WaitCondition {
                    target: step["target"].is_object().then(|| Target::from_value(&step["target"]).unwrap()),
                    text: step["text"].as_str().map(String::from),
                    url: step["url"].as_str().map(String::from),
                    state: step["state"].as_str().map(String::from),
                };
                tab.wait_for(&c, Duration::from_millis(step["timeoutMs"].as_u64().unwrap_or(30_000))).await.map_err(|e| e.to_string())
            }
            "focus" => match codebot_browser::snapshot::collect_focus(tab.cdp(), Some(tab.session())).await {
                Ok(f) => {
                    rec["result"] = f.unwrap_or(Value::Null);
                    Ok(())
                }
                Err(e) => Err(e.to_string()),
            },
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
        } }).await;
        match res {
            Ok(()) => rec["ok"] = json!(true),
            Err(e) => {
                rec["ok"] = json!(false);
                rec["error"] = json!(e);
            }
        }
        if !["snapshot", "eval", "wait", "waitFor", "focus", "screenshot", "clickTargetAt"].contains(&op) {
            tokio::time::sleep(Duration::from_millis(150)).await;
            rec["log"] = tab.eval("JSON.stringify(window.__log || [])").await.unwrap_or(Value::Null);
        }
        out.push(rec);
    }
    out
}
