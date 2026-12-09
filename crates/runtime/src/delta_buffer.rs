//! `DeltaBuffer` of `delta-buffer.ts`: streamed text is collected per message and saved in batches. Clock injected
//! (`set_now`, `advance_to`); the database and the event hook are the [`DeltaHost`] the caller passes to each call.
//! `Err(Unexpected)` is the TS `throw` of a non-storage database error (the buffer state is already updated, like in TS).
//! Not ported: the `perfCount` probes and the log lines (`logger.warn` once while saves fail, `logger.info` when they work again).
//! Replayed against fake-clock TS traces with a scripted database (`tests/delta_buffer.rs`).
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const SAVE_INTERVAL_MS: f64 = 100.0;
const SAVE_INTERVAL_PER_MESSAGE_MS: f64 = 10.0;
const LONGEST_SAVE_INTERVAL_MS: f64 = 500.0;
const FLUSH_BYTES: usize = 8 * 1024;

fn save_interval(messages_in_last_save: usize) -> f64 {
    LONGEST_SAVE_INTERVAL_MS.min(SAVE_INTERVAL_MS.max(messages_in_last_save as f64 * SAVE_INTERVAL_PER_MESSAGE_MS))
}

#[derive(Debug, Clone, PartialEq)]
pub struct PendingDelta {
    pub agent_id: String,
    pub external_thread_id: String,
    pub public_thread_id: String,
    pub turn_id: String,
    pub message_id: String,
    pub text: String,
    pub created_at: String,
}

#[derive(Debug, Clone)]
struct Buffered {
    delta: PendingDelta,
    bytes: usize,
    retrying: bool,
}

/// What the database is asked to save (`streamingWrite`): the conversation `agentId`/`publicThreadId`, the message and its size.
#[derive(Debug, Clone, PartialEq)]
pub struct Write {
    pub agent_id: String,
    pub thread_id: String,
    pub message_id: String,
    pub turn_id: String,
    pub bytes: usize,
}

/// A database error: `Storage` is a sqlite busy/locked/io/full error (kept and retried), `Other` is a bug (thrown).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Failure {
    Storage,
    Other,
}

/// The `conversation-delta` event.
#[derive(Debug, Clone, PartialEq)]
pub struct DeltaEvent {
    pub agent_id: String,
    pub thread_id: String,
    pub turn_id: String,
    pub message_id: String,
    pub delta: String,
    pub created_at: String,
    pub revision: u64,
}

impl DeltaEvent {
    /// Fixture shape: the text is replaced by its byte length and the first 16 hex digits of its sha256.
    pub fn to_digest_json(&self) -> Value {
        let sha = Sha256::digest(self.delta.as_bytes());
        let hex: String = sha.iter().map(|b| format!("{b:02x}")).collect::<String>().chars().take(16).collect();
        json!({
            "type": "conversation-delta", "agentId": self.agent_id, "threadId": self.thread_id, "turnId": self.turn_id,
            "messageId": self.message_id, "delta": { "len": self.delta.len(), "sha": hex }, "createdAt": self.created_at, "revision": self.revision
        })
    }
}

pub trait DeltaHost {
    fn persist_one(&mut self, write: &Write) -> Result<u64, Failure>;
    /// `Err` = the whole batch threw; `Ok` has one result per write.
    fn persist_many(&mut self, writes: &[Write]) -> Result<Vec<Result<u64, Failure>>, Failure>;
    fn emit(&mut self, event: DeltaEvent);
}

/// A thrown non-storage database error.
#[derive(Debug, PartialEq)]
pub struct Unexpected;

#[derive(Default)]
pub struct DeltaBuffer {
    now: f64,
    /// Insertion-ordered like a JS `Map`.
    pending: Vec<(String, Buffered)>,
    /// Due time and creation number of the save timer.
    tick: Option<(f64, u64)>,
    seq: u64,
    save_failing: bool,
    messages_in_last_save: usize,
    last_save_at: f64,
}

fn write_of(p: &PendingDelta, bytes: usize) -> Write {
    Write { agent_id: p.agent_id.clone(), thread_id: p.public_thread_id.clone(), message_id: p.message_id.clone(), turn_id: p.turn_id.clone(), bytes }
}

impl DeltaBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_now(&mut self, ms: f64) {
        self.now = ms;
    }

    pub fn now(&self) -> f64 {
        self.now
    }

    pub fn next_due(&self) -> Option<f64> {
        self.tick.map(|t| t.0)
    }

    pub fn buffer(&mut self, delta: PendingDelta, host: &mut dyn DeltaHost) -> Result<(), Unexpected> {
        let key = format!("{}:{}:{}", delta.external_thread_id, delta.turn_id, delta.message_id);
        if let Some(i) = self.pending.iter().position(|(k, _)| *k == key) {
            let existing = &mut self.pending[i].1;
            existing.bytes += delta.text.len();
            existing.delta.text.push_str(&delta.text);
            if !existing.retrying && existing.bytes >= FLUSH_BYTES {
                return self.flush_key(&key, true, host);
            }
            return Ok(());
        }
        let bytes = delta.text.len();
        self.pending.push((key, Buffered { delta, bytes, retrying: false }));
        self.schedule();
        Ok(())
    }

    fn schedule(&mut self) {
        if self.tick.is_some() {
            return;
        }
        let recent = if self.now - self.last_save_at <= LONGEST_SAVE_INTERVAL_MS { self.messages_in_last_save } else { 0 };
        self.seq += 1;
        self.tick = Some((self.now + save_interval(recent), self.seq));
    }

    pub fn flush(&mut self, key: &str, host: &mut dyn DeltaHost) -> Result<(), Unexpected> {
        self.flush_key(key, false, host)
    }

    fn flush_key(&mut self, key: &str, keep_on_failure: bool, host: &mut dyn DeltaHost) -> Result<(), Unexpected> {
        let Some(i) = self.pending.iter().position(|(k, _)| k == key) else { return Ok(()) };
        let (_, pending) = self.pending.remove(i);
        match host.persist_one(&write_of(&pending.delta, pending.bytes)) {
            Err(Failure::Other) => Err(Unexpected),
            Err(Failure::Storage) => {
                self.save_failed();
                if keep_on_failure {
                    self.keep(key.to_string(), pending);
                }
                Ok(())
            }
            Ok(revision) => {
                self.save_failing = false;
                host.emit(event_of(&pending, revision));
                Ok(())
            }
        }
    }

    fn flush_waiting(&mut self, host: &mut dyn DeltaHost) -> Result<(), Unexpected> {
        self.tick = None;
        self.messages_in_last_save = self.pending.len();
        self.last_save_at = self.now;
        if self.pending.is_empty() {
            return Ok(());
        }
        let waiting = std::mem::take(&mut self.pending);
        let writes: Vec<Write> = waiting.iter().map(|(_, b)| write_of(&b.delta, b.bytes)).collect();
        let results = match host.persist_many(&writes) {
            Err(Failure::Other) => return Err(Unexpected),
            Err(Failure::Storage) => {
                self.save_failed();
                for (key, pending) in waiting {
                    self.keep(key, pending);
                }
                return Ok(());
            }
            Ok(results) => results,
        };
        let mut unexpected = false;
        let mut failed = false;
        for (index, (key, pending)) in waiting.into_iter().enumerate() {
            let Some(result) = results.get(index) else { continue };
            match result {
                Err(Failure::Other) => unexpected = true,
                Err(Failure::Storage) => {
                    if !failed {
                        self.save_failed();
                    }
                    failed = true;
                    self.keep(key, pending);
                }
                Ok(revision) => host.emit(event_of(&pending, *revision)),
            }
        }
        if !failed {
            self.save_failing = false;
        }
        if unexpected { Err(Unexpected) } else { Ok(()) }
    }

    fn keep(&mut self, key: String, mut pending: Buffered) {
        pending.retrying = true;
        match self.pending.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = pending,
            None => self.pending.push((key, pending)),
        }
        self.schedule();
    }

    fn save_failed(&mut self) {
        self.save_failing = true;
    }

    pub fn flush_turn(&mut self, turn_id: &str, host: &mut dyn DeltaHost) -> Result<(), Unexpected> {
        let keys: Vec<String> = self.pending.iter().filter(|(_, b)| b.delta.turn_id == turn_id).map(|(k, _)| k.clone()).collect();
        for key in keys {
            self.flush(&key, host)?;
        }
        Ok(())
    }

    pub fn dispose(&mut self) {
        self.tick = None;
        self.pending.clear();
    }

    /// Move the clock to `to`; the save timer fires if due. A thrown error of the timer is returned (TS: uncaught in the timer).
    pub fn advance_to(&mut self, to: f64, host: &mut dyn DeltaHost) -> Result<(), Unexpected> {
        let mut result = Ok(());
        while let Some((due, _)) = self.tick.filter(|t| t.0 <= to) {
            self.now = self.now.max(due);
            let outcome = self.flush_waiting(host);
            if outcome.is_err() {
                result = outcome;
            }
        }
        self.now = to;
        result
    }
}

fn event_of(p: &Buffered, revision: u64) -> DeltaEvent {
    DeltaEvent {
        agent_id: p.delta.agent_id.clone(),
        thread_id: p.delta.public_thread_id.clone(),
        turn_id: p.delta.turn_id.clone(),
        message_id: p.delta.message_id.clone(),
        delta: p.delta.text.clone(),
        created_at: p.delta.created_at.clone(),
        revision,
    }
}
