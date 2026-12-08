//! A stub endpoint set that answers from recorded fixtures.
//! Used to test the framing, the client and the replay runner before a real endpoint exists.
use crate::conformance::{Fixture, Outcome};
use crate::server::Registry;
use std::sync::Arc;

/// Every fixture method answers with its recorded events and outcome when the params match.
pub fn stub_registry(fixtures: Vec<Fixture>) -> Registry {
    let mut registry = Registry::with_builtin();
    let fixtures = Arc::new(fixtures);
    registry.set_fallback(move |call| {
        let fixtures = fixtures.clone();
        async move {
            let found = fixtures.iter().find(|f| f.method == call.method && f.params == call.params);
            let Some(fixture) = found else {
                return Err(crate::protocol::RpcError::new(
                    crate::protocol::code::METHOD_NOT_FOUND,
                    format!("No fixture for {} with these params.", call.method),
                ));
            };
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
