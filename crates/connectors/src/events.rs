use codebot_bridge::server::{Call, EventSink};
use serde_json::Value;
use std::sync::{Mutex, PoisonError};

#[derive(Default)]
pub struct Events {
    sink: Mutex<Option<EventSink>>,
    sent: Mutex<Vec<(String, Value)>>,
    record: bool,
}

impl Events {
    pub fn recording() -> Self {
        Self { record: true, ..Self::default() }
    }

    pub fn remember(&self, call: &Call) {
        *self.sink.lock().unwrap_or_else(PoisonError::into_inner) = Some(call.events.clone());
    }

    pub fn remember_sink(&self, sink: EventSink) {
        *self.sink.lock().unwrap_or_else(PoisonError::into_inner) = Some(sink);
    }

    pub async fn emit(&self, name: &str, payload: Value) {
        if self.record {
            self.sent.lock().unwrap_or_else(PoisonError::into_inner).push((name.to_owned(), payload.clone()));
        }
        let sink = self.sink.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some(sink) = sink {
            sink.emit(name, payload).await;
        }
    }

    pub fn take_sent(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut *self.sent.lock().unwrap_or_else(PoisonError::into_inner))
    }
}
