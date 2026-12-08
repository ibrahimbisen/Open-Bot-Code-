//! Queue helpers of `src/backend/agent`: `TurnSlots.mayStart` (turn-slots.ts) and `steerNoteFor` (queue-controls.ts).
//!
//! `TurnSlots` reads the live app through callbacks and caches the reads per round. The answer does not depend on the
//! cache, so the port is a function of one snapshot: the caller passes the lanes, which of them run or wait, and the
//! head delivery of each lane. Strings compare like JavaScript (UTF-16 code units).
use crate::prompts::steer_note;
use crate::service::{INVALID_PARAMS, ServiceError};
use serde_json::{Value, json};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

/// The head delivery of a lane: who sent it and when it was created.
#[derive(Debug, Clone)]
pub struct Head {
    pub user: bool,
    pub created_at: String,
}

pub struct TurnSlots<'a> {
    /// `limit()`: `None` = no limit.
    pub limit: Option<f64>,
    pub lanes: &'a [String],
    pub running: &'a HashSet<String>,
    pub waiting: &'a HashSet<String>,
    pub heads: &'a HashMap<String, Option<Head>>,
}

fn js_cmp(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// `startsBefore`.
fn starts_before(left: &Head, left_lane: &str, right: &Head, right_lane: &str) -> bool {
    if left.user != right.user {
        return left.user;
    }
    if left.created_at != right.created_at {
        return js_cmp(&left.created_at, &right.created_at) == Ordering::Less;
    }
    js_cmp(left_lane, right_lane) == Ordering::Less
}

impl TurnSlots<'_> {
    fn head(&self, lane: &str) -> Option<&Head> {
        self.heads.get(lane).and_then(Option::as_ref)
    }

    pub fn may_start(&self, lane: &str) -> bool {
        let Some(limit) = self.limit else { return true };
        let running = self.lanes.iter().filter(|id| self.running.contains(*id)).count() as f64;
        let free = limit - running;
        if free <= 0.0 {
            return false;
        }
        let Some(head) = self.head(lane) else { return true };
        let mut ahead = 0.0;
        for other in self.lanes {
            if other == lane || self.running.contains(other) || !self.waiting.contains(other) {
                continue;
            }
            if let Some(other_head) = self.head(other)
                && starts_before(other_head, other, head, lane)
            {
                ahead += 1.0;
            }
        }
        ahead < free
    }
}

/// `steerNoteFor`: the note that frames a steer, or `None` (provider frames it itself, or nothing to add).
pub fn steer_note_for(provider: &str, sender_kind: &str, text: &str) -> Option<String> {
    if matches!(provider, "claude" | "grok") {
        return None;
    }
    match sender_kind {
        "user" if text.starts_with('/') => None,
        "user" => Some(steer_note(true)),
        "agent" => Some(steer_note(false)),
        _ => None,
    }
}

fn bad(message: impl Into<String>) -> ServiceError {
    ServiceError { code: INVALID_PARAMS, message: message.into() }
}

fn strings(p: &Value, key: &str) -> Vec<String> {
    p.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// `runtime:queues.<name>`; `None` when the name is unknown.
pub fn call(name: &str, p: &Value) -> Option<Result<Value, ServiceError>> {
    Some(match name {
        "turnSlotsMayStart" => (|| {
            let lanes = strings(p, "lanes");
            let running: HashSet<String> = strings(p, "running").into_iter().collect();
            let waiting: HashSet<String> = strings(p, "waiting").into_iter().collect();
            let mut heads = HashMap::new();
            for (lane, head) in p.get("heads").and_then(Value::as_object).ok_or_else(|| bad("Missing heads."))? {
                let head = head.as_object().map(|h| Head {
                    user: h.get("user").and_then(Value::as_bool).unwrap_or(false),
                    created_at: h.get("createdAt").and_then(Value::as_str).unwrap_or("").to_string(),
                });
                heads.insert(lane.clone(), head);
            }
            let lane = p.get("lane").and_then(Value::as_str).ok_or_else(|| bad("Missing lane."))?;
            let slots = TurnSlots { limit: p.get("limit").and_then(Value::as_f64), lanes: &lanes, running: &running, waiting: &waiting, heads: &heads };
            Ok(json!(slots.may_start(lane)))
        })(),
        "steerNoteFor" => (|| {
            let get = |k: &str| p.get(k).and_then(Value::as_str).ok_or_else(|| bad(format!("Missing {k}.")));
            Ok(steer_note_for(get("provider")?, get("senderKind")?, get("text")?).map_or(Value::Null, Value::String))
        })(),
        _ => return None,
    })
}
