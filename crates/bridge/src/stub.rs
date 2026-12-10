//! A stub endpoint set that answers from recorded fixtures.
//! Used to test the framing, the client and the replay runner before a real endpoint exists.
use crate::conformance::{Fixture, Outcome};
use crate::server::Registry;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

/// Every fixture method answers with its recorded events and outcome when the params match. Equal requests (method
/// and params) get the answers of their fixtures in the fixtures' order, then the last one again: a recorded answer
/// can depend on a state that the params do not show (`explorer:git-status` of the same `${ROOT}` before and after
/// `git init`). The replays send the fixtures in that order (`conformance::replay_through_server`,
/// `tests/conformance/replay.ts`).
pub fn stub_registry(fixtures: Vec<Fixture>) -> Registry {
    let mut registry = Registry::with_builtin();
    let fixtures = Arc::new(fixtures);
    // How often each group of equal requests was answered, by the index of the group's first fixture.
    let answered: Arc<Mutex<HashMap<usize, usize>>> = Arc::default();
    registry.set_fallback(move |call| {
        let fixtures = fixtures.clone();
        let answered = answered.clone();
        async move {
            let group: Vec<usize> = fixtures
                .iter()
                .enumerate()
                .filter(|(_, f)| f.method == call.method && f.params == call.params)
                .map(|(index, _)| index)
                .collect();
            let Some(&first) = group.first() else {
                return Err(crate::protocol::RpcError::new(
                    crate::protocol::code::METHOD_NOT_FOUND,
                    format!("No fixture for {} with these params.", call.method),
                ));
            };
            let turn = {
                let mut answered = answered.lock().unwrap_or_else(PoisonError::into_inner);
                let count = answered.entry(first).or_insert(0);
                *count += 1;
                *count - 1
            };
            let fixture = &fixtures[group[turn.min(group.len() - 1)]];
            for event in &fixture.events {
                call.events.emit(event.event.clone(), event.payload.clone()).await;
            }
            match &fixture.outcome {
                Outcome::Result { result } => Ok(result.clone()),
                Outcome::Error { error } => Err(error.clone()),
            }
        }
    });
    registry
}
