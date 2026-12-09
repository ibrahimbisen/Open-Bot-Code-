//! `evaluate` with the options of the TS `BrowserCdpEngine.evaluate` (`browser-cdp.ts`): `awaitPromise`, `timeoutMs`,
//! `undefinedAsNull`, `maxBytes`, and the same failure texts. The CDP call is `Runtime.evaluate` in the page's main
//! world with `returnByValue`, `userGesture`, `disableBreaks` and the clamped `timeout`.
//! The older host method `eval` (no options) stays as it was; this is the method `evaluate`.
use crate::{Res, err};
use serde_json::{Value, json};

/// TS `ACTION_TIMEOUT_MS`, the default of `timeoutMs`.
pub const ACTION_TIMEOUT_MS: u64 = 10_000;
/// TS `WAIT_TIMEOUT_MS`, the largest `timeout` sent to Chrome.
pub const WAIT_TIMEOUT_MS: u64 = 30_000;
/// TS `MAX_RESULT_BYTES`, the default of `maxBytes`.
pub const MAX_RESULT_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct EvalOptions {
    pub await_promise: bool,
    pub timeout_ms: u64,
    pub undefined_as_null: bool,
    pub max_bytes: usize,
    /// Text added after the "exceeds" sentence (TS `BROWSER_VALUE_TOO_LARGE`; the caller owns that text).
    pub overflow_note: Option<String>,
}

impl Default for EvalOptions {
    fn default() -> Self {
        Self {
            await_promise: true,
            timeout_ms: ACTION_TIMEOUT_MS,
            undefined_as_null: false,
            max_bytes: MAX_RESULT_BYTES,
            overflow_note: None,
        }
    }
}

impl EvalOptions {
    /// The host params `awaitPromise`, `timeoutMs`, `undefinedAsNull`, `maxBytes`, `overflowNote` (all optional).
    pub fn from_params(p: &Value) -> Self {
        let d = Self::default();
        Self {
            await_promise: p["awaitPromise"].as_bool().unwrap_or(d.await_promise),
            timeout_ms: p["timeoutMs"]
                .as_f64()
                .map_or(d.timeout_ms, |ms| ms.max(0.0) as u64),
            undefined_as_null: p["undefinedAsNull"]
                .as_bool()
                .unwrap_or(d.undefined_as_null),
            max_bytes: p["maxBytes"]
                .as_f64()
                .map_or(d.max_bytes, |n| n.max(0.0) as usize),
            overflow_note: p["overflowNote"].as_str().map(String::from),
        }
    }

    /// The parameters of `Runtime.evaluate` (TS `clamp(timeoutMs, 1, WAIT_TIMEOUT_MS)`).
    pub fn cdp_params(&self, expression: &str) -> Value {
        json!({
            "expression": expression,
            "awaitPromise": self.await_promise,
            "returnByValue": true,
            "userGesture": true,
            "timeout": self.timeout_ms.clamp(1, WAIT_TIMEOUT_MS),
            "disableBreaks": true,
        })
    }
}

/// TS `exceptionDescription`.
fn exception_description(e: &Value) -> String {
    let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(String::from);
    text(&e["exception"]["description"])
        .or_else(|| text(&e["text"]))
        .unwrap_or_else(|| "Unknown page error".into())
}

/// What TS does with the answer of `Runtime.evaluate`: exception, `undefinedAsNull`, JSON-serializable, size limit.
pub fn check_result(result: &Value, o: &EvalOptions) -> Res<Value> {
    if let Some(e) = result.get("exceptionDetails").filter(|e| e.is_object()) {
        return err(format!(
            "Browser evaluation failed: {}",
            exception_description(e)
        ));
    }
    let remote = &result["result"];
    if o.undefined_as_null && remote["type"] == "undefined" {
        return Ok(Value::Null);
    }
    let not_json = || err("Browser evaluation result is not JSON-serializable.");
    if !remote.is_object()
        || remote.get("value").is_none()
        || remote.get("unserializableValue").is_some()
    {
        return not_json();
    }
    let value = remote["value"].clone();
    let Ok(serialized) = serde_json::to_string(&value) else {
        return not_json();
    };
    if serialized.len() > o.max_bytes {
        let note = o
            .overflow_note
            .as_deref()
            .map(|n| format!(" {n}"))
            .unwrap_or_default();
        return err(format!(
            "Browser evaluation result exceeds {} KB ({} bytes).{note}",
            (o.max_bytes as f64 / 1024.0).round() as u64,
            serialized.len()
        ));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(result: Value, o: &EvalOptions) -> Result<Value, String> {
        check_result(&result, o).map_err(|e| e.to_string())
    }

    #[test]
    fn defaults_are_the_ts_defaults() {
        let o = EvalOptions::default();
        assert_eq!(
            (
                o.await_promise,
                o.timeout_ms,
                o.undefined_as_null,
                o.max_bytes
            ),
            (true, 10_000, false, 65_536)
        );
        assert_eq!(EvalOptions::from_params(&json!({})), o);
    }

    #[test]
    fn params_are_read_and_the_timeout_is_clamped() {
        let o = EvalOptions::from_params(
            &json!({"awaitPromise": false, "timeoutMs": 90000, "undefinedAsNull": true, "maxBytes": 100, "overflowNote": "x"}),
        );
        assert_eq!(
            o,
            EvalOptions {
                await_promise: false,
                timeout_ms: 90_000,
                undefined_as_null: true,
                max_bytes: 100,
                overflow_note: Some("x".into())
            }
        );
        let p = o.cdp_params("1");
        assert_eq!(p["timeout"], 30_000);
        assert_eq!(p["awaitPromise"], false);
        assert_eq!(
            (
                p["returnByValue"].clone(),
                p["userGesture"].clone(),
                p["disableBreaks"].clone()
            ),
            (json!(true), json!(true), json!(true))
        );
        let zero = EvalOptions {
            timeout_ms: 0,
            ..EvalOptions::default()
        };
        assert_eq!(zero.cdp_params("1")["timeout"], 1);
    }

    #[test]
    fn a_value_passes_through() {
        let o = EvalOptions::default();
        assert_eq!(
            run(
                json!({"result": {"type": "object", "value": {"a": [1, "b", null]}}}),
                &o
            ),
            Ok(json!({"a": [1, "b", null]}))
        );
        assert_eq!(
            run(json!({"result": {"type": "string", "value": ""}}), &o),
            Ok(json!(""))
        );
        assert_eq!(
            run(
                json!({"result": {"type": "object", "subtype": "null", "value": null}}),
                &o
            ),
            Ok(Value::Null)
        );
    }

    #[test]
    fn an_exception_uses_the_description_then_the_text() {
        let o = EvalOptions::default();
        let d = json!({"exceptionDetails": {"text": "Uncaught", "exception": {"description": "ReferenceError: x is not defined"}}});
        assert_eq!(
            run(d, &o),
            Err("Browser evaluation failed: ReferenceError: x is not defined".into())
        );
        assert_eq!(
            run(json!({"exceptionDetails": {"text": "Uncaught"}}), &o),
            Err("Browser evaluation failed: Uncaught".into())
        );
        assert_eq!(
            run(json!({"exceptionDetails": {}}), &o),
            Err("Browser evaluation failed: Unknown page error".into())
        );
    }

    #[test]
    fn undefined_is_null_only_when_asked() {
        let undefined = json!({"result": {"type": "undefined"}});
        assert_eq!(
            run(undefined.clone(), &EvalOptions::default()),
            Err("Browser evaluation result is not JSON-serializable.".into())
        );
        assert_eq!(
            run(
                undefined,
                &EvalOptions {
                    undefined_as_null: true,
                    ..EvalOptions::default()
                }
            ),
            Ok(Value::Null)
        );
    }

    #[test]
    fn unserializable_values_fail() {
        let o = EvalOptions::default();
        for r in [
            json!({"result": {"type": "number", "unserializableValue": "NaN", "description": "NaN"}}),
            json!({"result": {"type": "bigint", "unserializableValue": "1n"}}),
            json!({"result": {"type": "function", "className": "Function"}}),
            json!({}),
        ] {
            assert_eq!(
                run(r, &o),
                Err("Browser evaluation result is not JSON-serializable.".into())
            );
        }
    }

    #[test]
    fn the_size_limit_counts_serialized_bytes_and_adds_the_note() {
        let big = "é".repeat(60); // 2 bytes each in UTF-8, 122 bytes with the quotes
        let o = EvalOptions {
            max_bytes: 100,
            ..EvalOptions::default()
        };
        let r = json!({"result": {"type": "string", "value": big}});
        assert_eq!(
            run(r.clone(), &o),
            Err("Browser evaluation result exceeds 0 KB (122 bytes).".into())
        );
        let with_note = EvalOptions {
            max_bytes: 2048,
            overflow_note: Some("Return less.".into()),
            ..EvalOptions::default()
        };
        let big = json!({"result": {"type": "string", "value": "x".repeat(3000)}});
        assert_eq!(
            run(big, &with_note),
            Err("Browser evaluation result exceeds 2 KB (3002 bytes). Return less.".into())
        );
        // exactly at the limit is fine
        let exact = EvalOptions {
            max_bytes: 5,
            ..EvalOptions::default()
        };
        assert_eq!(
            run(
                json!({"result": {"type": "string", "value": "abc"}}),
                &exact
            ),
            Ok(json!("abc"))
        );
    }
}
