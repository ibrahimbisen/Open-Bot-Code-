//! The drain gates that the scheduler asks before every drain (`drain_scheduler.rs` `may_drain`, `start.rs`):
//! `duplication.mayDrain` (`DuplicationGate`) and `profileSave.mayDrain` (`ProfileSave` of `agent:save-profile`), both
//! AGENT-STORE's `host.lifecycle()`, and, while their owners' parts are not in the host, the answers of an app without
//! them, so that the drain runs:
//! - `memory.*`: `MemoryHold` with no host memory monitor (`memory-hold.ts` with `memory: null`): every agent may
//!   drain, a reservation is nothing, the turn limit is the chosen one (option source `turnLimit`) or none.
//! - `routines.mayDrain` (`RoutineScheduler`, REV-BD): no routine deletion runs.
//!
//! A stand-in is set only for a port with no answer yet, at the end of `engine_routes::install`; the owner's answer
//! replaces it (a later answer replaces an earlier one).
//!
//! Owner: AGENT-ENGINES.
use super::thread_ports;
use crate::host::AgentHost;
use serde_json::{Value, json};
use std::sync::Arc;

/// `MemoryHold.turnLimit()` with no host memory: `chosenTurnLimit()` (`hostTurnLimits?.turnLimit()`), `"unlimited"`
/// and none give no limit.
fn chosen_turn_limit(host: &AgentHost) -> Value {
    match thread_ports::option(host, "turnLimit", &[]) {
        Some(Value::Number(limit)) => Value::Number(limit),
        _ => Value::Null,
    }
}

/// Registers the gates (the stand-ins only where no part answers yet).
pub(super) fn register_ports(host: &Arc<AgentHost>) {
    let ports = host.ports();
    let weak = Arc::downgrade(host);
    ports.answer("drain", "duplication.mayDrain", super::port_now(&weak, |host, request| {
        Ok(json!(host.lifecycle().may_drain(request.arg(0).as_str().unwrap_or_default())))
    }));
    ports.answer("drain", "profileSave.mayDrain", super::port_now(&weak, |host, request| {
        Ok(json!(host.lifecycle().profile_may_drain(request.arg(0).as_str().unwrap_or_default())))
    }));
    let answered = ports.answered("drain");
    let missing = |name: &str| !answered.iter().any(|known| known == name);
    let stand_in = |name: &'static str, answer: fn() -> Value| {
        if missing(name) {
            ports.answer("drain", name, move |_| Ok(answer()));
        }
    };
    stand_in("memory.mayDrain", || json!(true));
    stand_in("memory.held", || Value::Null);
    stand_in("memory.reserveTurn", || Value::Null);
    stand_in("memory.releaseTurn", || Value::Null);
    stand_in("routines.mayDrain", || json!(true));
    if missing("memory.turnLimit") {
        ports.answer("drain", "memory.turnLimit", super::port_now(&weak, |host, _| Ok(chosen_turn_limit(host))));
    }
}
