//! `DeltaBuffer` of `delta-buffer.ts` (after upstream #24843): streamed text is collected per message; the live deltas go out every
//! 100 ms with revisions that the database reserves in memory, and the message is saved about once a second (the end of a
//! stream, a stop, a page read and the quit save it at once). Clock injected
//! (`set_now`, `advance_to`); the database and the event hook are the [`DeltaHost`] the caller passes to each call.
//! `Err(Unexpected)` is the TS `throw` of a non-storage database error (the buffer state is already updated, like in TS).
//! Not ported: the `perfCount` probes and the log lines (`logger.warn` once while saves fail, `logger.info` when they work again).
//! Replayed against fake-clock TS traces with a scripted database (`tests/delta_buffer.rs`).
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const SEND_INTERVAL_MS: f64 = 100.0;
const SAVE_INTERVAL_MS: f64 = 1000.0;
const SEND_AT_ONCE_BYTES: usize = 8 * 1024;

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

/// `StreamingMessage`: `delta.text` is the text not sent live yet.
#[derive(Debug, Clone)]
struct Buffered {
    delta: PendingDelta,
    bytes: usize,
    unsaved_bytes: usize,
    unsent: bool,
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
    /// `reserveConversationRevision()`.
    fn reserve_revision(&mut self) -> Result<u64, Failure>;
    fn emit(&mut self, event: DeltaEvent);
}

/// A thrown non-storage database error.
#[derive(Debug, PartialEq)]
pub struct Unexpected;

#[derive(Default)]
pub struct DeltaBuffer {
    now: f64,
    /// Insertion-ordered like a JS `Map`.
    messages: Vec<(String, Buffered)>,
    /// Due time and creation number of the live send timer and of the save timer.
    send_tick: Option<(f64, u64)>,
    save_tick: Option<(f64, u64)>,
    seq: u64,
    save_failing: bool,
}

fn write_of(p: &PendingDelta, unsaved_bytes: usize) -> Write {
    Write { agent_id: p.agent_id.clone(), thread_id: p.public_thread_id.clone(), message_id: p.message_id.clone(), turn_id: p.turn_id.clone(), bytes: unsaved_bytes }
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

    /// The next due time of the two timers.
    pub fn next_due(&self) -> Option<f64> {
        match (self.send_tick, self.save_tick) {
            (Some(a), Some(b)) => Some(a.0.min(b.0)),
            (Some(a), None) => Some(a.0),
            (None, Some(b)) => Some(b.0),
            (None, None) => None,
        }
    }

    pub fn buffer(&mut self, delta: PendingDelta, host: &mut dyn DeltaHost) -> Result<(), Unexpected> {
        let key = format!("{}:{}:{}", delta.external_thread_id, delta.turn_id, delta.message_id);
        let bytes = delta.text.len();
        let at = match self.messages.iter().position(|(k, _)| *k == key) {
            Some(at) => at,
            None => {
                let message = Buffered { delta: PendingDelta { text: String::new(), ..delta.clone() }, bytes: 0, unsaved_bytes: 0, unsent: true };
                self.messages.push((key.clone(), message));
                self.messages.len() - 1
            }
        };
        let message = &mut self.messages[at].1;
        message.delta.text.push_str(&delta.text);
        message.bytes += bytes;
        message.unsaved_bytes += bytes;
        message.unsent = true;
        let at_once = !self.save_failing && message.bytes >= SEND_AT_ONCE_BYTES;
        if at_once {
            // A thrown error skips the scheduling, as in TS.
            self.send_live(&key, host)?;
        }
        self.schedule_send();
        self.schedule_save();
        Ok(())
    }

    pub fn flush(&mut self, key: &str, host: &mut dyn DeltaHost) -> Result<(), Unexpected> {
        self.flush_key(key, false, host)
    }

    fn flush_key(&mut self, key: &str, keep_on_failure: bool, host: &mut dyn DeltaHost) -> Result<(), Unexpected> {
        let Some(i) = self.messages.iter().position(|(k, _)| k == key) else { return Ok(()) };
        let (_, message) = self.messages.remove(i);
        match host.persist_one(&write_of(&message.delta, message.unsaved_bytes)) {
            Err(Failure::Other) => Err(Unexpected),
            Err(Failure::Storage) => {
                self.save_failed();
                if keep_on_failure {
                    self.keep(key.to_string(), message);
                }
                Ok(())
            }
            Ok(revision) => {
                self.save_failing = false;
                if message.unsent {
                    host.emit(event_of(&message, revision));
                }
                Ok(())
            }
        }
    }

    pub fn flush_turn(&mut self, turn_id: &str, host: &mut dyn DeltaHost) -> Result<(), Unexpected> {
        let keys: Vec<String> = self.messages.iter().filter(|(_, b)| b.delta.turn_id == turn_id).map(|(k, _)| k.clone()).collect();
        for key in keys {
            self.flush(&key, host)?;
        }
        Ok(())
    }

    /// `saveAgent(agentId)`: a read of the conversation sees the text of a streaming message.
    pub fn save_agent(&mut self, agent_id: &str, host: &mut dyn DeltaHost) -> Result<(), Unexpected> {
        let keys: Vec<String> = self.messages.iter().filter(|(_, b)| b.delta.agent_id == agent_id).map(|(k, _)| k.clone()).collect();
        for key in keys {
            self.flush_key(&key, true, host)?;
        }
        Ok(())
    }

    fn schedule_send(&mut self) {
        if self.send_tick.is_none() {
            self.seq += 1;
            self.send_tick = Some((self.now + SEND_INTERVAL_MS, self.seq));
        }
    }

    fn schedule_save(&mut self) {
        if self.save_tick.is_none() {
            self.seq += 1;
            self.save_tick = Some((self.now + SAVE_INTERVAL_MS, self.seq));
        }
    }

    /// `#sendWaiting`.
    fn send_waiting(&mut self, host: &mut dyn DeltaHost) -> Result<(), Unexpected> {
        self.send_tick = None;
        if self.save_failing {
            return Ok(());
        }
        let keys: Vec<String> = self.messages.iter().filter(|(_, m)| m.unsent).map(|(k, _)| k.clone()).collect();
        for key in keys {
            if !self.send_live(&key, host)? {
                return Ok(());
            }
        }
        Ok(())
    }

    /// `#sendLive(message)`: false when the revision could not be reserved (a storage failure).
    fn send_live(&mut self, key: &str, host: &mut dyn DeltaHost) -> Result<bool, Unexpected> {
        let revision = match host.reserve_revision() {
            Ok(revision) => revision,
            Err(Failure::Other) => return Err(Unexpected),
            Err(Failure::Storage) => {
                self.save_failed();
                return Ok(false);
            }
        };
        let Some(message) = self.messages.iter_mut().find(|(k, _)| k == key).map(|(_, m)| m) else { return Ok(true) };
        host.emit(event_of(message, revision));
        message.unsent = false;
        message.delta.text.clear();
        message.bytes = 0;
        Ok(true)
    }

    /// `#saveWaiting`.
    fn save_waiting(&mut self, host: &mut dyn DeltaHost) -> Result<(), Unexpected> {
        self.save_tick = None;
        if self.messages.is_empty() {
            return Ok(());
        }
        let saving = std::mem::take(&mut self.messages);
        let writes: Vec<Write> = saving.iter().map(|(_, b)| write_of(&b.delta, b.unsaved_bytes)).collect();
        let results = match host.persist_many(&writes) {
            Err(Failure::Other) => return Err(Unexpected),
            Err(Failure::Storage) => {
                self.save_failed();
                for (key, message) in saving {
                    self.keep(key, message);
                }
                return Ok(());
            }
            Ok(results) => results,
        };
        let mut unexpected = false;
        let mut failed = false;
        for (index, (key, message)) in saving.into_iter().enumerate() {
            let Some(result) = results.get(index) else { continue };
            match result {
                Err(Failure::Other) => unexpected = true,
                Err(Failure::Storage) => {
                    if !failed {
                        self.save_failed();
                    }
                    failed = true;
                    self.keep(key, message);
                }
                Ok(revision) => {
                    if message.unsent {
                        host.emit(event_of(&message, *revision));
                    }
                }
            }
        }
        if !failed {
            self.save_failing = false;
        }
        if unexpected { Err(Unexpected) } else { Ok(()) }
    }

    fn keep(&mut self, key: String, message: Buffered) {
        match self.messages.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = message,
            None => self.messages.push((key, message)),
        }
        self.schedule_save();
    }

    fn save_failed(&mut self) {
        self.save_failing = true;
    }

    /// `dispose()`: the timers stop and everything still buffered is saved (no event; a failure is only logged).
    pub fn dispose(&mut self, host: &mut dyn DeltaHost) {
        self.send_tick = None;
        self.save_tick = None;
        if self.messages.is_empty() {
            return;
        }
        let saving = std::mem::take(&mut self.messages);
        let writes: Vec<Write> = saving.iter().map(|(_, b)| write_of(&b.delta, b.unsaved_bytes)).collect();
        let _ = host.persist_many(&writes);
    }

    /// Move the clock to `to`; the timers fire when due, the earlier (or earlier created) one first. A thrown error of a
    /// timer is returned (TS: uncaught in the timer).
    pub fn advance_to(&mut self, to: f64, host: &mut dyn DeltaHost) -> Result<(), Unexpected> {
        let mut result = Ok(());
        loop {
            let send = self.send_tick.filter(|t| t.0 <= to);
            let save = self.save_tick.filter(|t| t.0 <= to);
            let (due, is_send) = match (send, save) {
                (Some(a), Some(b)) => if (a.0, a.1) <= (b.0, b.1) { (a.0, true) } else { (b.0, false) },
                (Some(a), None) => (a.0, true),
                (None, Some(b)) => (b.0, false),
                (None, None) => break,
            };
            self.now = self.now.max(due);
            let outcome = if is_send { self.send_waiting(host) } else { self.save_waiting(host) };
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
