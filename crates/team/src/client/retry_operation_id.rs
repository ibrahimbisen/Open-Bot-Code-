//! `retry-operation-id.ts`: a write that failed keeps its operation id when the same request is sent again within ten
//! minutes, so the host can recognize the retry.

use serde_json::Value;

use crate::js::stringify;

/// `RETRY_WINDOW_MS`.
pub const RETRY_WINDOW_MS: f64 = 10.0 * 60_000.0;

struct FailedWrite {
    key: String,
    id: String,
    at: f64,
}

/// `retryOperationIds(makeId)`. `now` is `Date.now()` in milliseconds.
pub struct RetryOperationIds<F: FnMut() -> String> {
    make_id: F,
    failed_write: Option<FailedWrite>,
}

/// One operation of [`RetryOperationIds::next`]: its id, and the key to give to [`RetryOperationIds::failed`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operation {
    pub id: String,
    key: String,
}

impl<F: FnMut() -> String> RetryOperationIds<F> {
    pub fn new(make_id: F) -> Self {
        Self { make_id, failed_write: None }
    }

    /// The id for `request`: the failed write's id when this is the same request (`JSON.stringify`) within the
    /// window, else a new id. Any remembered failure is forgotten, as in TypeScript.
    pub fn next(&mut self, request: &Value, now: f64) -> Operation {
        let key = stringify(request);
        let retry = self
            .failed_write
            .take()
            .filter(|failed| failed.key == key && now - failed.at < RETRY_WINDOW_MS)
            .map(|failed| failed.id);
        let id = retry.unwrap_or_else(|| (self.make_id)());
        Operation { id, key }
    }

    /// `operation.failed()`: remember the operation, so the next same request reuses its id.
    pub fn failed(&mut self, operation: &Operation, now: f64) {
        self.failed_write = Some(FailedWrite { key: operation.key.clone(), id: operation.id.clone(), at: now });
    }
}
