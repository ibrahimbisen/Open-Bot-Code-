//! Ports that Rust answers itself because Rust owns their state.
//!
//! While `CODEBOT_RUST_RUNTIME` is on, the plan continuation chains live in [`RuntimeService`] (the TypeScript
//! `rustPlanContinuation` already sends every call there). The turn engine therefore calls the same object directly
//! instead of going to TypeScript and back. Argument shapes are the TS ones (`PlanContinuationPort`), as recorded by
//! `tools/record-whole-turn.ts` and `tools/record-boot-recovery.ts`.
use super::data::DataPorts;
use crate::service::RuntimeService;
use crate::turn_lifecycle::{PortError, PortResult};
use serde_json::{Map, Value};
use std::sync::Arc;

/// The native port table for one engine request. Remembers the last `planContinuation.consider` it answered, so an
/// engine call that ends `Unsupported` after it can let the TypeScript loop's repeat of that call see the same answer
/// (see [`RuntimeService::remember_consider`]).
pub struct NativePorts {
    service: Arc<RuntimeService>,
    last_consider: Option<(Value, Value)>,
    plan: bool,
    /// The database reads of [`DataPorts`] (when the sidecar holds the app database and the app turned them on).
    data: Option<Arc<DataPorts>>,
}

impl NativePorts {
    pub fn new(service: Arc<RuntimeService>) -> Self {
        Self { service, last_consider: None, plan: true, data: None }
    }

    /// Answer the data ports from the app database too (see [`DataPorts`]).
    pub fn with_data(mut self, data: Arc<DataPorts>) -> Self {
        self.data = Some(data);
        self
    }

    /// `false`: the plan ports go to the host like any other port (`turns.init` with `nativePlan: false`, for recordings
    /// whose plan chains were answered by a fake).
    pub fn with_plan(mut self, plan: bool) -> Self {
        self.plan = plan;
        self
    }

    pub fn service(&self) -> &Arc<RuntimeService> {
        &self.service
    }

    /// `Some` when `name` is a native port.
    pub fn call(&mut self, name: &str, args: &[Value]) -> Option<PortResult> {
        if let Some(answer) = self.data.as_ref().and_then(|data| data.call(name, args)) {
            return Some(answer);
        }
        if !self.plan {
            return None;
        }
        let method = name.strip_prefix("planContinuation.")?;
        let params = match method {
            "limit" => return Some(Ok(Value::from(self.service.plan_limit()))),
            "consider" | "afterFailedCompaction" | "afterProviderExit" => args.first().cloned().unwrap_or(Value::Null),
            "cancel" => {
                let mut p = Map::new();
                p.insert("agentId".into(), args.first().cloned().unwrap_or(Value::Null));
                // `cancel(agentId)` (every lane) versus `cancel(agentId, taskId)` (one lane, `null` = the main lane).
                if let Some(task) = args.get(1) {
                    p.insert("taskId".into(), task.clone());
                }
                Value::Object(p)
            }
            "afterFinishCheck" => positional(&["agentId", "taskId", "gap"], args),
            "waitsForCheck" => positional(&["agentId", "taskId"], args),
            "claim" => positional(&["agentId", "taskId", "deliveryId", "othersQueued"], args),
            "dispose" => Value::Object(Map::new()),
            _ => return None,
        };
        let reply = self.service.call(&format!("planContinuation.{method}"), &params).map_err(|e| PortError(e.message));
        if method == "consider" {
            if let Ok(result) = &reply {
                self.last_consider = Some((params, result.clone()));
            }
        }
        Some(reply)
    }

    /// The `consider` call of this request and its answer, if there was one.
    pub fn take_last_consider(&mut self) -> Option<(Value, Value)> {
        self.last_consider.take()
    }
}

fn positional(keys: &[&str], args: &[Value]) -> Value {
    Value::Object(keys.iter().zip(args.iter()).map(|(k, v)| ((*k).to_string(), v.clone())).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plan_ports_go_to_the_service_state() {
        let service = Arc::new(RuntimeService::new());
        let mut native = NativePorts::new(service.clone());
        assert_eq!(native.call("planContinuation.limit", &[]), Some(Ok(json!(5))));
        assert!(native.call("mailbox.markTerminal", &[]).is_none());
        let input = json!({
            "agentId": "a1", "taskId": null, "deliveryIds": ["d1"],
            "plan": { "steps": [{ "text": "one", "status": "completed" }, { "text": "two", "status": "pending" }] },
            "earlierPlan": null, "answer": "done with one", "finishCheck": "no", "nextStep": true,
        });
        let first = native.call("planContinuation.consider", &[input.clone()]).unwrap().unwrap();
        // The same chain answered directly by the service (what the TS facade does) has moved on.
        let direct = service.call("planContinuation.consider", &input).unwrap();
        // The chain is there: the same open steps again stop it (a fresh chain would answer the first step again).
        assert_eq!(first, json!({ "kind": "plan", "current": 1, "limit": 5 }));
        assert_eq!(direct, json!({ "kind": "stopped" }));
        assert_eq!(native.take_last_consider().map(|(_, r)| r), Some(first));
        assert_eq!(native.call("planContinuation.cancel", &[json!("a1"), Value::Null]), Some(Ok(Value::Null)));
        assert_eq!(native.call("planContinuation.cancel", &[json!("a1")]), Some(Ok(Value::Null)));
    }
}
