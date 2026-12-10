//! Port of `whatsapp-transport.ts`: the inbound side of a WhatsApp connection. Session states become connection
//! states; received messages are read one at a time (`whatsAppInbound`), journaled, debounced per author for 1.5 s
//! (text-only follow-ups join the first message) and handed to the service; a message counts as handled 60 s after
//! it was handed (until then a restart reads it again from the journal).
//!
//! Tasks (pattern D7): `start` runs one task, owned by the transport, that joins three loops: the session events
//! (states at once, messages into the read queue), the reads in order, and the timers (debounce, handled marks,
//! hourly store prune). `stop` cancels it and waits for it.
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use codebot_messaging::js::now_ms;
use codebot_messaging::types::{ConnectionState, InboundMessage, MessagingTransport, TransportSink};
use indexmap::IndexSet;
use tokio::sync::{mpsc, Notify};
use tokio::task::JoinSet;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::events::{
    fresh_upsert, sent_at, whatsapp_dedup_key, whatsapp_inbound, InboundContext, InboundLookups, UpsertWindow,
    WhatsAppEvent,
};
use super::loop_guard::{SelfChatVerdict, WhatsAppSelfChatLimit};
use super::number::{user_jid, user_part, WhatsAppIdentity};
use super::runtime::{ConnectionHandle, WhatsAppRuntime};
use super::texts::{pairing_code_text, text, Text};
use crate::binary::jid::jid_normalized_user;
use crate::compose;
use crate::message::{decode_journal, encode_journal, WaMessage};
use crate::session::{Outgoing, SessionEvent, SessionState};
use crate::store::{InboxEntry, PostRecord};

/// `RECENT_MESSAGES`.
const RECENT_MESSAGES: usize = 2_000;
/// `DEBOUNCE_MS`.
pub const DEBOUNCE: Duration = Duration::from_millis(1_500);
/// `HANDLED_AFTER_MS`.
pub const HANDLED_AFTER: Duration = Duration::from_secs(60);
/// `PRUNE_INTERVAL_MS`.
const PRUNE_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// How long `stop` waits for the reading task.
const STOP_GRACE: Duration = Duration::from_secs(2);

/// `STATES`.
pub fn connection_state(state: SessionState) -> Option<ConnectionState> {
    match state {
        SessionState::Connecting => Some(ConnectionState::Connecting),
        SessionState::Open => Some(ConnectionState::Connected),
        SessionState::Reconnecting => Some(ConnectionState::Reconnecting),
        SessionState::Failing => Some(ConnectionState::Error),
        SessionState::LoggedOut => Some(ConnectionState::InvalidToken),
        SessionState::Replaced => Some(ConnectionState::Error),
        SessionState::Unreachable => Some(ConnectionState::Reconnecting),
        SessionState::Stopped => None,
    }
}

struct Pending {
    message: InboundMessage,
    head: String,
    followers: Vec<String>,
    due: Instant,
}

struct Read {
    message: WaMessage,
    live: bool,
    history_only: bool,
}

struct State {
    sink: Option<Arc<dyn TransportSink>>,
    started: bool,
    seen: IndexSet<String>,
    pending: HashMap<String, Pending>,
    handed: HashMap<String, Instant>,
    self_chat_limit: WhatsAppSelfChatLimit,
    told_other_codebot: bool,
    next_prune: Instant,
    reads: VecDeque<Read>,
}

struct Shared {
    runtime: Arc<WhatsAppRuntime>,
    handle: Arc<ConnectionHandle>,
    identity: WhatsAppIdentity,
    workspace_id: String,
    state: Mutex<State>,
    /// Wakes the reader (new reads) and the timer loop (new deadlines).
    reads_added: Notify,
    timers_changed: Notify,
}

/// `WhatsAppTransport`.
pub struct WhatsAppTransport {
    shared: Arc<Shared>,
    task: Mutex<Option<(CancellationToken, JoinSet<()>)>>,
}

/// The lookups `whatsAppInbound` makes on this connection.
struct Lookups<'a> {
    handle: &'a ConnectionHandle,
}

#[async_trait]
impl InboundLookups for Lookups<'_> {
    fn is_own_post(&self, message_id: &str) -> bool {
        self.handle.session.is_own_post(message_id)
    }

    fn thread_of(&self, message_id: &str) -> Option<String> {
        self.handle.store.get_post(message_id).ok().flatten().map(|post| post.thread_key)
    }

    async fn number_for_lid(&self, lid: &str) -> Option<String> {
        let client = self.handle.session.client()?;
        let pn = client.repository().pn_for_lid(lid).ok().flatten()?;
        Some(user_part(&jid_normalized_user(&pn)))
    }
}

impl WhatsAppTransport {
    /// `createWhatsAppTransport` without the archive (the driver attaches it).
    pub fn new(
        runtime: Arc<WhatsAppRuntime>,
        handle: Arc<ConnectionHandle>,
        identity: WhatsAppIdentity,
        workspace_id: String,
    ) -> Self {
        WhatsAppTransport {
            shared: Arc::new(Shared {
                runtime,
                handle,
                identity,
                workspace_id,
                state: Mutex::new(State {
                    sink: None,
                    started: false,
                    seen: IndexSet::new(),
                    pending: HashMap::new(),
                    handed: HashMap::new(),
                    self_chat_limit: WhatsAppSelfChatLimit::new(),
                    told_other_codebot: false,
                    next_prune: Instant::now() + PRUNE_INTERVAL,
                    reads: VecDeque::new(),
                }),
                reads_added: Notify::new(),
                timers_changed: Notify::new(),
            }),
            task: Mutex::new(None),
        }
    }

    /// The pending (debounced) and handed messages, for tests: (pending keys, handed dedup keys).
    pub fn queued(&self) -> (Vec<String>, Vec<String>) {
        let state = self.shared.lock();
        let mut pending: Vec<String> = state.pending.keys().cloned().collect();
        let mut handed: Vec<String> = state.handed.keys().cloned().collect();
        pending.sort();
        handed.sort();
        (pending, handed)
    }
}

#[async_trait]
impl MessagingTransport for WhatsAppTransport {
    fn start(&self, sink: Arc<dyn TransportSink>) {
        let shared = &self.shared;
        let handle = &shared.handle;
        let events = {
            let mut state = shared.lock();
            if state.started {
                return;
            }
            state.started = true;
            state.sink = Some(Arc::clone(&sink));
            handle.session.subscribe()
        };
        let mut events = events;
        // The messages that came before this listener are read first, then the journal (as `onUpsert` delivers its
        // buffer when it subscribes).
        let mut early = Vec::new();
        while let Ok(event) = events.try_recv() {
            early.push(event);
        }
        for event in early {
            shared.on_event(event);
        }
        if let Err(error) = handle.store.prune() {
            tracing::warn!("WhatsApp: the store could not be pruned: {error}");
        }
        sink.state(
            if handle.session.state() == SessionState::Open {
                ConnectionState::Connected
            } else {
                ConnectionState::Connecting
            },
            None,
        );
        let unhandled = handle.store.unhandled().unwrap_or_default();
        {
            let mut state = shared.lock();
            for entry in unhandled {
                if let Some(message) = decode_journal(&entry.payload) {
                    state.reads.push_back(Read { message, live: false, history_only: false });
                }
            }
        }
        shared.reads_added.notify_one();
        let cancel = CancellationToken::new();
        let mut tasks = JoinSet::new();
        tasks.spawn(Arc::clone(shared).run(events, cancel.clone()));
        *self.task.lock().unwrap_or_else(|e| e.into_inner()) = Some((cancel, tasks));
        handle.session.start(false);
    }

    fn reconnect(&self) {
        self.shared.handle.session.reconnect();
    }

    async fn stop(&self) {
        self.shared.lock().sink = None;
        let task = self.task.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some((cancel, mut tasks)) = task {
            cancel.cancel();
            if tokio::time::timeout(STOP_GRACE, async { while tasks.join_next().await.is_some() {} })
                .await
                .is_err()
            {
                tasks.abort_all();
            }
        }
        let handed: Vec<String> = {
            let mut state = self.shared.lock();
            state.pending.clear();
            state.reads.clear();
            state.handed.drain().map(|(key, _)| key).collect()
        };
        for dedup_key in handed {
            self.shared.mark_handled(&dedup_key);
        }
        self.shared.handle.session.stop();
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn sink(&self) -> Option<Arc<dyn TransportSink>> {
        self.lock().sink.clone()
    }

    fn mark_handled(&self, dedup_key: &str) {
        if let Err(error) = self.handle.store.mark_handled(dedup_key) {
            tracing::warn!("WhatsApp: a message could not be marked handled: {error}");
        }
    }

    async fn run(self: Arc<Self>, mut events: mpsc::UnboundedReceiver<SessionEvent>, cancel: CancellationToken) {
        let pump = async {
            while let Some(event) = events.recv().await {
                self.on_event(event);
            }
        };
        tokio::select! {
            _ = cancel.cancelled() => {}
            _ = async { tokio::join!(pump, self.reader(), self.timers()) } => {}
        }
    }

    /// `onState` and `onUpsert`.
    fn on_event(&self, event: SessionEvent) {
        match event {
            SessionEvent::State(state) => {
                if let (Some(mapped), Some(sink)) = (connection_state(state), self.sink()) {
                    sink.state(mapped, None);
                }
            }
            SessionEvent::Messages { messages, append } => {
                let (opened_at, synced) = self.handle.session.upsert_window();
                let window = UpsertWindow { opened_at, synced, now: now_ms() };
                let mut state = self.lock();
                for message in messages {
                    if fresh_upsert(append, &message, window) {
                        state.reads.push_back(Read { message, live: true, history_only: false });
                    } else if append {
                        state.reads.push_back(Read { message, live: false, history_only: true });
                    }
                }
                drop(state);
                self.reads_added.notify_one();
            }
            SessionEvent::Qr(_) | SessionEvent::Receipt(_) => {}
        }
    }

    async fn reader(&self) {
        loop {
            let next = self.lock().reads.pop_front();
            match next {
                Some(read) => self.read(read.message, read.live, read.history_only).await,
                None => self.reads_added.notified().await,
            }
        }
    }

    /// `#read`.
    async fn read(&self, message: WaMessage, live: bool, history_only: bool) {
        let Some(dedup_key) = whatsapp_dedup_key(&message) else { return };
        if message.is_ciphertext_stub() {
            return;
        }
        {
            let mut state = self.lock();
            let seen = if history_only {
                state.seen.contains(&dedup_key)
            } else {
                remember(&mut state.seen, &dedup_key)
            };
            if seen {
                return;
            }
        }
        let rules = self.runtime.policy().rules(&self.workspace_id).await;
        let lookups = Lookups { handle: &self.handle };
        let context = InboundContext {
            me: &self.identity,
            now: now_ms(),
            rules: &rules,
            chats: &self.handle.chats,
            lookups: &lookups,
            history_only,
        };
        let Some(event) = whatsapp_inbound(&message, &context).await else { return };
        let Some(sink) = self.sink() else { return };
        let (inbound, chat_jid, is_group) = match event {
            WhatsAppEvent::Pairing { chat_jid, sender_id, name } => {
                self.pair(&chat_jid, &sender_id, &name).await;
                return;
            }
            WhatsAppEvent::OtherCodeBot { chat_jid } => {
                if self.lock().told_other_codebot {
                    return;
                }
                let told = self.tell(&chat_jid, Text::OtherCodeBot).await;
                self.lock().told_other_codebot = told;
                return;
            }
            WhatsAppEvent::Action(action) => {
                sink.action(action);
                return;
            }
            WhatsAppEvent::Message { message, chat_jid, is_group } => (*message, chat_jid, is_group),
        };
        if live && chat_jid == user_jid(&self.identity.number) {
            let sent = sent_at(&message);
            let at = if sent == 0 { now_ms() } else { sent };
            let verdict = self.lock().self_chat_limit.check(at, &inbound.text);
            match verdict {
                SelfChatVerdict::Pause => {
                    tracing::warn!("The owner's own WhatsApp chat got too many requests; it gets no answers for a while.");
                    self.tell(&chat_jid, Text::Paused).await;
                    return;
                }
                SelfChatVerdict::Paused => return,
                SelfChatVerdict::Allow => {}
            }
        }
        if live {
            let entry = InboxEntry {
                dedup_key: dedup_key.clone(),
                payload: encode_journal(&message),
                received_at: now_ms(),
            };
            if let Err(error) = self.handle.store.journal(&entry) {
                tracing::warn!("WhatsApp: a message could not be journaled: {error}");
            }
        }
        if is_group {
            let post = PostRecord { chat_jid: chat_jid.clone(), thread_key: inbound.thread_key.clone() };
            if let Err(error) = self.handle.store.put_post(&inbound.platform_message_id, &post) {
                tracing::warn!("WhatsApp: a post could not be saved: {error}");
            }
        }
        if live {
            self.queue(inbound, dedup_key);
        } else {
            self.hand(inbound, dedup_key);
        }
    }

    /// `#queue`: a text-only message waits 1.5 s for text-only follow-ups of the same author in the same
    /// conversation; they join it.
    fn queue(&self, message: InboundMessage, dedup_key: String) {
        let key = format!("{}:{}:{}", message.platform_channel_id, message.thread_key, message.author_id);
        let text_only = message.files.is_empty() && message.reply_to.is_none();
        {
            let mut state = self.lock();
            if text_only && let Some(pending) = state.pending.get_mut(&key) {
                pending.followers.push(dedup_key);
                let merged = &mut pending.message;
                merged.text = format!("{}\n{}", merged.text, message.text);
                // `[...new Set([...pending, ...message])]`: first appearance order, duplicates out.
                let users: IndexSet<String> =
                    merged.mentioned_user_ids.drain(..).chain(message.mentioned_user_ids).collect();
                merged.mentioned_user_ids = users.into_iter().collect();
                merged.requires_link = merged.requires_link && message.requires_link;
                merged.platform_message_id = message.platform_message_id;
                merged.target = message.target;
                pending.due = Instant::now() + DEBOUNCE;
                drop(state);
                self.timers_changed.notify_one();
                return;
            }
        }
        let had_pending = self.lock().pending.contains_key(&key);
        if had_pending {
            self.flush(&key);
        }
        if !text_only {
            self.hand(message, dedup_key);
            return;
        }
        self.lock().pending.insert(
            key,
            Pending { message, head: dedup_key, followers: Vec::new(), due: Instant::now() + DEBOUNCE },
        );
        self.timers_changed.notify_one();
    }

    /// `#flush`.
    fn flush(&self, key: &str) {
        let (sink, pending) = {
            let mut state = self.lock();
            let pending = state.pending.remove(key);
            let Some(pending) = pending else { return };
            let Some(sink) = state.sink.clone() else { return };
            state.handed.insert(pending.head.clone(), Instant::now() + HANDLED_AFTER);
            (sink, pending)
        };
        self.timers_changed.notify_one();
        sink.message(pending.message);
        for follower in &pending.followers {
            self.mark_handled(follower);
        }
    }

    /// `#hand`.
    fn hand(&self, message: InboundMessage, dedup_key: String) {
        let sink = {
            let mut state = self.lock();
            state.handed.insert(dedup_key, Instant::now() + HANDLED_AFTER);
            state.sink.clone()
        };
        self.timers_changed.notify_one();
        if let Some(sink) = sink {
            sink.message(message);
        }
    }

    /// The debounce flushes, the handled marks and the hourly prune.
    async fn timers(&self) {
        loop {
            let next = {
                let state = self.lock();
                state
                    .pending
                    .values()
                    .map(|pending| pending.due)
                    .chain(state.handed.values().copied())
                    .fold(state.next_prune, Instant::min)
            };
            tokio::select! {
                _ = self.timers_changed.notified() => continue,
                _ = tokio::time::sleep_until(next) => {}
            }
            let now = Instant::now();
            let (flushes, handled, prune) = {
                let mut state = self.lock();
                let flushes: Vec<String> =
                    state.pending.iter().filter(|(_, pending)| pending.due <= now).map(|(key, _)| key.clone()).collect();
                let handled: Vec<String> =
                    state.handed.iter().filter(|(_, due)| **due <= now).map(|(key, _)| key.clone()).collect();
                for key in &handled {
                    state.handed.remove(key);
                }
                let prune = state.next_prune <= now;
                if prune {
                    state.next_prune = now + PRUNE_INTERVAL;
                }
                (flushes, handled, prune)
            };
            for key in flushes {
                self.flush(&key);
            }
            for dedup_key in handled {
                self.mark_handled(&dedup_key);
            }
            if prune && let Err(error) = self.handle.store.prune() {
                tracing::warn!("WhatsApp: the store could not be pruned: {error}");
            }
        }
    }

    /// `#pair`: a new pairing request gets its code.
    async fn pair(&self, chat_jid: &str, sender_id: &str, name: &str) {
        let policy = self.runtime.policy();
        let Some(request) = policy.pairing(&self.workspace_id, sender_id, name).await else { return };
        if !request.created {
            return;
        }
        let outgoing = Outgoing::new(compose::text(&pairing_code_text(&request.code), &[]));
        let _ = self.handle.session.send(chat_jid, outgoing).await;
    }

    /// `#tell`: true when the text was sent.
    async fn tell(&self, chat_jid: &str, key: Text) -> bool {
        let outgoing = Outgoing::new(compose::text(text(key), &[]));
        self.handle.session.send(chat_jid, outgoing).await.is_ok()
    }
}

/// `#remember`: true when the key was seen before.
fn remember(seen: &mut IndexSet<String>, dedup_key: &str) -> bool {
    if seen.contains(dedup_key) {
        return true;
    }
    seen.insert(dedup_key.to_string());
    if seen.len() > RECENT_MESSAGES {
        seen.shift_remove_index(0);
    }
    false
}
