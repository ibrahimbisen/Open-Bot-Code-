//! Port of `whatsapp-connect.ts` (`WhatsAppConnect`): linking a number (QR code or phone code), the allowed senders
//! and pairing requests, and the number's settings. It is the runtime's policy and the service's connection hooks
//! for WhatsApp when the Rust messaging service runs the connections; the TypeScript service keeps its own.
//!
//! Tasks (pattern D7): the link watcher and the dispatched sends run in a `JoinSet` this value owns;
//! [`WhatsAppConnect::shutdown`] cancels and waits for them.
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use codebot_messaging::history::MessagingHistoryStore;
use codebot_messaging::js::{js_trim, now_ms, prefix_utf16};
use codebot_messaging::service::ports::ConnectionHooks;
use codebot_messaging::store::{AllowedSender, MessagingStore, SenderKind};
use codebot_messaging::types::Platform;
use futures_util::future::BoxFuture;
use indexmap::{IndexMap, IndexSet};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::archive::WhatsAppHistory;
use super::number::{masked_number, user_jid, whatsapp_credentials, whatsapp_identity};
use super::runtime::{ConnectionHandle, WhatsAppPolicy, WhatsAppRuntime};
use super::senders::{whatsapp_number_forms, PairingRequest, PairingRequested, PairingRequests, SenderRules};
use super::texts::{text, Text};
use crate::compose;
use crate::session::{Outgoing, SendError, SessionEvent, SessionState};
use crate::store::new_store_key;

/// `LINK_TIMEOUT_MS`.
const LINK_TIMEOUT: Duration = Duration::from_secs(3 * 60);
/// `REGISTERED_NUMBER_TIMEOUT_MS`.
const REGISTERED_NUMBER_TIMEOUT: Duration = Duration::from_secs(5);
/// `MESSAGING_LIMITS.allowedSenders`.
const ALLOWED_SENDERS_LIMIT: usize = 200;
/// `MESSAGING_LIMITS.groups`.
const GROUPS_LIMIT: usize = 500;
/// `MESSAGING_LIMITS.name`.
const NAME_LIMIT: usize = 256;
/// How long `shutdown` waits for the tasks.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// `WhatsAppLinkState["status"]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkStatus {
    Idle,
    Waiting,
    Linked,
    Failed,
}

/// `WhatsAppLinkState["error"]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkError {
    Timeout,
    Refused,
    Busy,
    Unavailable,
}

/// `WhatsAppLinkState`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsAppLinkState {
    pub status: LinkStatus,
    pub qr: Option<String>,
    pub code: Option<String>,
    pub workspace_id: Option<String>,
    pub error: Option<LinkError>,
}

impl WhatsAppLinkState {
    /// `IDLE`.
    pub fn idle() -> Self {
        WhatsAppLinkState { status: LinkStatus::Idle, qr: None, code: None, workspace_id: None, error: None }
    }

    fn with_status(status: LinkStatus) -> Self {
        WhatsAppLinkState { status, ..Self::idle() }
    }

    fn failed(error: LinkError) -> Self {
        WhatsAppLinkState { status: LinkStatus::Failed, error: Some(error), ..Self::idle() }
    }
}

/// `StartWhatsAppLinkInput["method"]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkMethod {
    Qr,
    Code,
}

/// `StartWhatsAppLinkInput`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartLinkInput {
    pub method: LinkMethod,
    pub phone_number: Option<String>,
    pub own_number: bool,
}

/// `WhatsAppSender`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsAppSender {
    pub id: String,
    pub kind: SenderKind,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
}

/// `WhatsAppPairingRequest` of the contracts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingRequest {
    pub code: String,
    pub sender_id: String,
    pub name: String,
    pub expires_at: String,
}

impl From<PairingRequest> for PendingRequest {
    fn from(request: PairingRequest) -> Self {
        PendingRequest {
            code: request.code,
            sender_id: request.sender_id,
            name: request.name,
            expires_at: request.expires_at,
        }
    }
}

/// `WhatsAppAccount`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsAppAccount {
    pub workspace_id: String,
    pub own_number: bool,
    pub working_message: bool,
    pub status_reactions: bool,
    pub allowed_senders: Vec<AllowedSender>,
    pub pending_requests: Vec<PendingRequest>,
}

/// `WhatsAppGroup`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhatsAppGroup {
    pub id: String,
    pub name: String,
}

/// `WhatsAppConnectFailed`: the message is the English source text the TypeScript puts in its cause.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ConnectError(pub String);

impl ConnectError {
    fn of(key: Text) -> Self {
        ConnectError(text(key).to_string())
    }
}

/// What `WhatsAppConnect` needs from the service: the saved credentials and the `prepare` and `finish` hooks.
#[async_trait]
pub trait WhatsAppConnectPorts: Send + Sync {
    /// `credentials.get(connectionId)`: the saved values, read without waiting.
    fn credentials(&self, connection_id: &str) -> Option<HashMap<String, String>>;
    /// `credentials.status(connectionId) !== "missing"`.
    fn has_credentials(&self, connection_id: &str) -> bool;
    /// `credentials.set`.
    async fn set_credentials(&self, connection_id: &str, values: HashMap<String, String>) -> Result<(), String>;
    /// `hooks.prepare`: the connection of the number (made when new); a running connection stops. Gives its id.
    async fn prepare(&self, workspace_id: &str, workspace_name: &str) -> Result<String, String>;
    /// `hooks.finish`: saves the credentials and starts the connection.
    async fn finish(&self, connection_id: &str, values: HashMap<String, String>) -> Result<(), String>;
}

struct RunningLink {
    store_id: String,
    handle: Arc<ConnectionHandle>,
    key: [u8; 32],
    own_number: bool,
    finishing: AtomicBool,
    /// The watcher (timer and listeners) of the link ends with it.
    ended: CancellationToken,
}

struct LinkSlot {
    link: Option<Arc<RunningLink>>,
    request: bool,
    state: WhatsAppLinkState,
}

/// `WhatsAppConnect`.
pub struct WhatsAppConnect {
    runtime: Arc<WhatsAppRuntime>,
    store: Arc<dyn MessagingStore>,
    history: Arc<dyn MessagingHistoryStore>,
    ports: Arc<dyn WhatsAppConnectPorts>,
    requests: Mutex<PairingRequests>,
    slot: Mutex<LinkSlot>,
    tasks: Mutex<JoinSet<()>>,
    cancel: CancellationToken,
}

fn saved_name(name: &str) -> String {
    let trimmed = js_trim(name);
    if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        String::new()
    } else {
        trimmed.to_string()
    }
}

/// `String.prototype.localeCompare` without a locale: the root collation of ICU (as `codebot-catalog` does).
fn locale_compare(left: &str, right: &str) -> std::cmp::Ordering {
    static ROOT: std::sync::LazyLock<Option<icu_collator::CollatorBorrowed<'static>>> = std::sync::LazyLock::new(|| {
        icu_collator::Collator::try_new(Default::default(), icu_collator::options::CollatorOptions::default()).ok()
    });
    match ROOT.as_ref() {
        Some(collator) => collator.compare(left, right),
        None => left.encode_utf16().cmp(right.encode_utf16()),
    }
}

/// `randomUUID()`.
fn random_uuid() -> String {
    let mut bytes: [u8; 16] = rand::random();
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = hex::encode(bytes);
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

impl WhatsAppConnect {
    /// `new WhatsAppConnect(...)`: becomes the runtime's policy.
    pub fn new(
        runtime: Arc<WhatsAppRuntime>,
        store: Arc<dyn MessagingStore>,
        history: Arc<dyn MessagingHistoryStore>,
        ports: Arc<dyn WhatsAppConnectPorts>,
    ) -> Arc<Self> {
        let connect = Arc::new(WhatsAppConnect {
            runtime: Arc::clone(&runtime),
            store,
            history,
            ports,
            requests: Mutex::new(PairingRequests::new()),
            slot: Mutex::new(LinkSlot { link: None, request: false, state: WhatsAppLinkState::idle() }),
            tasks: Mutex::default(),
            cancel: CancellationToken::new(),
        });
        runtime.set_policy(Arc::clone(&connect) as Arc<dyn WhatsAppPolicy>);
        connect
    }

    fn slot(&self) -> MutexGuard<'_, LinkSlot> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn requests(&self) -> MutexGuard<'_, PairingRequests> {
        self.requests.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn spawn(&self, task: impl std::future::Future<Output = ()> + Send + 'static) {
        let cancel = self.cancel.clone();
        let mut tasks = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        while tasks.try_join_next().is_some() {}
        tasks.spawn(async move {
            tokio::select! {
                _ = cancel.cancelled() => {}
                _ = task => {}
            }
        });
    }

    /// Ends the link watcher and the dispatched sends.
    pub async fn shutdown(&self) {
        self.cancel.cancel();
        let mut tasks = std::mem::take(&mut *self.tasks.lock().unwrap_or_else(|e| e.into_inner()));
        if tokio::time::timeout(SHUTDOWN_GRACE, async { while tasks.join_next().await.is_some() {} })
            .await
            .is_err()
        {
            tasks.abort_all();
        }
    }

    /// `linkState`.
    pub fn link_state(&self) -> WhatsAppLinkState {
        self.slot().state.clone()
    }

    /// `startLink`: a new link (a running one is cancelled). The state says `waiting`, then the QR code or the
    /// phone code; `linked` or `failed` at the end.
    pub async fn start_link(self: &Arc<Self>, input: StartLinkInput) -> WhatsAppLinkState {
        self.cancel_link().await;
        {
            let mut slot = self.slot();
            slot.request = true;
            slot.state = WhatsAppLinkState::with_status(LinkStatus::Waiting);
        }
        {
            let mut slot = self.slot();
            if !slot.request {
                return slot.state.clone();
            }
            slot.request = false;
        }
        let store_id = format!("link-{}", random_uuid());
        let key = new_store_key();
        let handle = match self.runtime.open(&store_id, &key, true) {
            Ok(handle) => handle,
            Err(_) => {
                let mut slot = self.slot();
                slot.state = WhatsAppLinkState::failed(LinkError::Unavailable);
                return slot.state.clone();
            }
        };
        let link = Arc::new(RunningLink {
            store_id,
            handle: Arc::clone(&handle),
            key,
            own_number: input.own_number,
            finishing: AtomicBool::new(false),
            ended: CancellationToken::new(),
        });
        self.slot().link = Some(Arc::clone(&link));
        let status = handle.session.subscribe_status();
        self.spawn(Arc::clone(self).watch(link, status, input.clone()));
        handle.session.start(input.method == LinkMethod::Code);
        self.link_state()
    }

    fn is_current(&self, link: &Arc<RunningLink>) -> bool {
        self.slot().link.as_ref().is_some_and(|current| Arc::ptr_eq(current, link))
    }

    /// The timer and listeners of a link (`setTimeout`, `onQr`, `onState`).
    async fn watch(
        self: Arc<Self>,
        link: Arc<RunningLink>,
        mut status: mpsc::UnboundedReceiver<SessionEvent>,
        input: StartLinkInput,
    ) {
        let deadline = Instant::now() + LINK_TIMEOUT;
        let mut code_requested = false;
        let mut code_request: Option<BoxFuture<'static, Result<String, SendError>>> = None;
        loop {
            tokio::select! {
                _ = link.ended.cancelled() => return,
                _ = tokio::time::sleep_until(deadline) => {
                    self.fail(&link, LinkError::Timeout);
                    return;
                }
                result = async { code_request.as_mut().expect("checked").await }, if code_request.is_some() => {
                    code_request = None;
                    match result {
                        Ok(code) => {
                            let mut slot = self.slot();
                            if slot.link.as_ref().is_some_and(|current| Arc::ptr_eq(current, &link)) {
                                let cleaned: String =
                                    code.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_uppercase();
                                slot.state.code = Some(cleaned);
                            }
                        }
                        Err(_) => self.fail(&link, LinkError::Refused),
                    }
                }
                event = status.recv() => {
                    let Some(event) = event else { return };
                    if !self.is_current(&link) {
                        continue;
                    }
                    match event {
                        SessionEvent::Qr(qr) => {
                            if input.method == LinkMethod::Qr {
                                self.slot().state.qr = Some(qr);
                                continue;
                            }
                            let phone = input.phone_number.clone().filter(|phone| !phone.is_empty());
                            if code_requested {
                                continue;
                            }
                            let Some(phone) = phone else { continue };
                            code_requested = true;
                            let session = Arc::clone(&link.handle.session);
                            code_request = Some(Box::pin(async move { session.request_pairing_code(&phone).await }));
                        }
                        SessionEvent::State(state) => match state {
                            SessionState::Open if link.handle.store.linked() => {
                                self.finish(&link).await;
                            }
                            SessionState::LoggedOut | SessionState::Replaced => self.fail(&link, LinkError::Refused),
                            SessionState::Unreachable => self.fail(&link, LinkError::Unavailable),
                            SessionState::Stopped if !link.finishing.load(Ordering::SeqCst) => {
                                self.fail(&link, LinkError::Timeout);
                            }
                            _ => {}
                        },
                        _ => {}
                    }
                }
            }
        }
    }

    /// `cancelLink`.
    pub async fn cancel_link(&self) {
        let link = {
            let mut slot = self.slot();
            if slot.request {
                slot.state = WhatsAppLinkState::idle();
            }
            slot.request = false;
            slot.link.clone()
        };
        let Some(link) = link else { return };
        if link.finishing.load(Ordering::SeqCst) {
            return;
        }
        self.end(&link, true);
        self.slot().state = WhatsAppLinkState::idle();
    }

    /// `#finish`: the phone linked; the number becomes a connection.
    async fn finish(self: &Arc<Self>, link: &Arc<RunningLink>) {
        if link.finishing.load(Ordering::SeqCst) || !self.is_current(link) {
            return;
        }
        link.finishing.store(true, Ordering::SeqCst);
        let creds = link.handle.store.creds();
        let Some(identity) = whatsapp_identity(creds.me.as_ref()) else {
            self.fail(link, LinkError::Refused);
            return;
        };
        let name = creds.me.as_ref().and_then(|me| me.name.as_deref()).map(js_trim).filter(|name| !name.is_empty());
        let masked = masked_number(&identity.number);
        let workspace_name = match name {
            Some(name) => format!("{name} ({masked})"),
            None => masked,
        };
        self.end(link, false);
        let result: Result<(), String> = async {
            let connection_id = self.ports.prepare(&identity.number, &workspace_name).await?;
            let earlier = self.ports.credentials(&connection_id);
            let previous = earlier.as_ref().and_then(|values| values.get("storeId").cloned());
            self.runtime.promote(&link.store_id);
            let mut values = HashMap::new();
            values.insert("whatsappStoreKey".to_string(), B64.encode(link.key));
            values.insert("storeId".to_string(), link.store_id.clone());
            values.insert("ownNumber".to_string(), if link.own_number { "1" } else { "0" }.to_string());
            for setting in ["workingMessage", "statusReactions"] {
                if earlier.as_ref().and_then(|values| values.get(setting)).map(String::as_str) == Some("0") {
                    values.insert(setting.to_string(), "0".to_string());
                }
            }
            self.ports.finish(&connection_id, values).await?;
            if let Some(previous) = previous.filter(|previous| !previous.is_empty() && *previous != link.store_id) {
                self.runtime.delete(&previous);
            }
            Ok(())
        }
        .await;
        if result.is_err() {
            link.handle.session.stop();
            self.runtime.delete(&link.store_id);
            self.slot().state = WhatsAppLinkState::failed(LinkError::Unavailable);
            return;
        }
        self.slot().state = WhatsAppLinkState {
            status: LinkStatus::Linked,
            workspace_id: Some(identity.number.clone()),
            ..WhatsAppLinkState::idle()
        };
        let welcome = if link.own_number { Text::WelcomeOwn } else { Text::WelcomeDedicated };
        let session = Arc::clone(&link.handle.session);
        let own_chat = user_jid(&identity.number);
        self.spawn(async move {
            let _ = session.send(&own_chat, Outgoing::new(compose::text(text(welcome), &[]))).await;
        });
    }

    /// `#fail`.
    fn fail(&self, link: &Arc<RunningLink>, error: LinkError) {
        if !self.is_current(link) {
            return;
        }
        self.end(link, true);
        self.slot().state = WhatsAppLinkState::failed(error);
    }

    /// `#end`: the link stops being the current one; `discard` also stops its session and deletes its store.
    fn end(&self, link: &Arc<RunningLink>, discard: bool) {
        {
            let mut slot = self.slot();
            if slot.link.as_ref().is_some_and(|current| Arc::ptr_eq(current, link)) {
                slot.link = None;
            }
        }
        link.ended.cancel();
        if !discard {
            return;
        }
        link.handle.session.stop();
        self.runtime.delete(&link.store_id);
    }

    /// `rules`.
    pub fn rules_of(&self, workspace_id: &str) -> SenderRules {
        let Some(record) = self.store.connection_for_workspace(Platform::Whatsapp, workspace_id) else {
            return SenderRules { own_number: true, ..SenderRules::default() };
        };
        let senders = self.store.allowed_senders(&record.connection_id);
        let mut contacts = IndexMap::new();
        let mut groups = IndexSet::new();
        let mut read_only = std::collections::HashSet::new();
        for sender in &senders {
            match sender.kind {
                SenderKind::Contact => {
                    contacts.insert(sender.id.clone(), saved_name(&sender.name));
                }
                SenderKind::Group => {
                    groups.insert(sender.id.clone());
                }
            }
            if sender.read_only {
                read_only.insert(sender.id.clone());
            }
        }
        SenderRules { own_number: self.own_number(&record.connection_id), contacts, groups, read_only }
    }

    /// `pairing`: a request of an unknown sender, on a dedicated number only.
    pub fn pairing_of(&self, workspace_id: &str, sender_id: &str, name: &str) -> Option<PairingRequested> {
        let record = self.store.connection_for_workspace(Platform::Whatsapp, workspace_id)?;
        if !record.enabled || self.own_number(&record.connection_id) {
            return None;
        }
        self.requests().request(workspace_id, sender_id, name, now_ms())
    }

    /// `accounts`.
    pub fn accounts(&self) -> Vec<WhatsAppAccount> {
        self.store
            .connections()
            .into_iter()
            .filter(|record| record.platform == Platform::Whatsapp && self.ports.has_credentials(&record.connection_id))
            .map(|record| WhatsAppAccount {
                own_number: self.own_number(&record.connection_id),
                working_message: self.working_message(&record.connection_id),
                status_reactions: self.status_reactions(&record.connection_id),
                allowed_senders: self
                    .store
                    .allowed_senders(&record.connection_id)
                    .into_iter()
                    .take(ALLOWED_SENDERS_LIMIT)
                    .collect(),
                pending_requests: self
                    .requests()
                    .list(&record.workspace_id, now_ms())
                    .into_iter()
                    .map(PendingRequest::from)
                    .collect(),
                workspace_id: record.workspace_id,
            })
            .collect()
    }

    /// `addSender`.
    pub async fn add_sender(&self, workspace_id: &str, sender: WhatsAppSender) -> Result<(), ConnectError> {
        self.allow_sender(workspace_id, sender, true).await
    }

    async fn allow_sender(&self, workspace_id: &str, sender: WhatsAppSender, typed: bool) -> Result<(), ConnectError> {
        let connection_id = self.connection_id(workspace_id)?;
        let id = if sender.kind == SenderKind::Contact {
            self.registered_number(&connection_id, &sender.id, typed).await?
        } else {
            sender.id.clone()
        };
        if self.store.allowed_senders(&connection_id).len() >= ALLOWED_SENDERS_LIMIT {
            return Err(ConnectError::of(Text::TooManySenders));
        }
        self.store.add_allowed_sender(&connection_id, &id, sender.kind, &sender.name);
        Ok(())
    }

    /// `#registeredNumber`: the form of a number that has WhatsApp (Brazilian numbers have two).
    async fn registered_number(&self, connection_id: &str, number: &str, typed: bool) -> Result<String, ConnectError> {
        let forms = whatsapp_number_forms(number);
        let Some(handle) = self.handle(connection_id) else { return Ok(number.to_string()) };
        if !typed && forms.len() == 1 {
            return Ok(number.to_string());
        }
        let found = tokio::time::timeout(REGISTERED_NUMBER_TIMEOUT, handle.session.registered(&forms)).await;
        let jids = match found {
            Ok(Ok(Some(jids))) => jids,
            _ => return Ok(number.to_string()),
        };
        if let Some(form) = forms.iter().find(|form| jids.contains(&user_jid(form))) {
            return Ok(form.clone());
        }
        if typed && jids.is_empty() {
            return Err(ConnectError::of(Text::NumberNotFound));
        }
        Ok(number.to_string())
    }

    /// `removeSender`.
    pub fn remove_sender(&self, workspace_id: &str, sender_id: &str) -> Result<(), ConnectError> {
        let connection_id = self.connection_id(workspace_id)?;
        self.store.remove_allowed_sender(&connection_id, sender_id);
        Ok(())
    }

    /// `setSenderReadOnly`.
    pub fn set_sender_read_only(&self, workspace_id: &str, sender_id: &str, read_only: bool) -> Result<(), ConnectError> {
        let connection_id = self.connection_id(workspace_id)?;
        if !self.store.set_allowed_sender_read_only(&connection_id, sender_id, read_only) {
            return Err(ConnectError::of(Text::SenderNotFound));
        }
        Ok(())
    }

    /// `answerRequest`: an approved sender is allowed and told so.
    pub async fn answer_request(&self, workspace_id: &str, code: &str, approve: bool) -> Result<(), ConnectError> {
        let connection_id = self.connection_id(workspace_id)?;
        let request = self.requests().take(workspace_id, code, now_ms());
        let Some(request) = request else { return Err(ConnectError::of(Text::RequestEnded)) };
        if !approve {
            return Ok(());
        }
        let sender = WhatsAppSender {
            id: request.sender_id.clone(),
            kind: SenderKind::Contact,
            name: request.name,
            read_only: None,
        };
        self.allow_sender(workspace_id, sender, false).await?;
        if let Some(handle) = self.handle(&connection_id) {
            let approved = Outgoing::new(compose::text(text(Text::PairingApproved), &[]));
            let _ = handle.session.send(&user_jid(&request.sender_id), approved).await;
        }
        Ok(())
    }

    async fn set_flag(&self, workspace_id: &str, name: &str, on: bool) -> Result<String, ConnectError> {
        let connection_id = self.connection_id(workspace_id)?;
        let Some(mut values) = self.ports.credentials(&connection_id) else {
            return Err(ConnectError::of(Text::NotConnected));
        };
        values.insert(name.to_string(), if on { "1" } else { "0" }.to_string());
        self.ports.set_credentials(&connection_id, values).await.map_err(ConnectError)?;
        Ok(connection_id)
    }

    /// `setOwnNumber`.
    pub async fn set_own_number(&self, workspace_id: &str, own_number: bool) -> Result<(), ConnectError> {
        self.set_flag(workspace_id, "ownNumber", own_number).await?;
        if own_number {
            self.requests().clear(workspace_id);
        }
        Ok(())
    }

    /// `setWorkingMessage`.
    pub async fn set_working_message(&self, workspace_id: &str, working_message: bool) -> Result<(), ConnectError> {
        self.set_flag(workspace_id, "workingMessage", working_message).await.map(|_| ())
    }

    /// `setStatusReactions`.
    pub async fn set_status_reactions(&self, workspace_id: &str, status_reactions: bool) -> Result<(), ConnectError> {
        self.set_flag(workspace_id, "statusReactions", status_reactions).await.map(|_| ())
    }

    /// `groups`: the groups of the number, by name (`localeCompare`: the root collation of ICU).
    pub async fn groups(&self, workspace_id: &str) -> Result<Vec<WhatsAppGroup>, ConnectError> {
        let connection_id = self.connection_id(workspace_id)?;
        let handle = self
            .handle(&connection_id)
            .filter(|handle| handle.session.client().is_some())
            .ok_or_else(|| ConnectError::of(Text::NotConnected))?;
        let groups = handle.session.groups().await.map_err(|_| ConnectError::of(Text::NotConnected))?;
        for group in &groups {
            handle.chats.remember_group(&group.id, Some(&group.subject));
        }
        let mut list: Vec<WhatsAppGroup> = groups
            .iter()
            .map(|group| {
                let subject = js_trim(&group.subject);
                let name = if subject.is_empty() { group.id.as_str() } else { subject };
                WhatsAppGroup { id: group.id.clone(), name: prefix_utf16(name, NAME_LIMIT) }
            })
            .collect();
        list.sort_by(|left, right| locale_compare(&left.name, &right.name));
        list.truncate(GROUPS_LIMIT);
        Ok(list)
    }

    /// `forget`.
    pub fn forget(&self, workspace_id: &str) {
        self.requests().clear(workspace_id);
    }

    fn handle(&self, connection_id: &str) -> Option<Arc<ConnectionHandle>> {
        let store_id = self.ports.credentials(connection_id)?.get("storeId").cloned().filter(|id| !id.is_empty())?;
        self.runtime.get(&store_id)
    }

    fn own_number(&self, connection_id: &str) -> bool {
        self.ports.credentials(connection_id).map(|values| whatsapp_credentials(&values).own_number).unwrap_or(true)
    }

    /// `postsAsOwner`: on the owner's own number, a post to another chat than the own one.
    pub fn posts_as_owner(&self, connection_id: &str, platform_channel_id: &str) -> bool {
        let Some(record) = self.store.connection(connection_id) else { return false };
        if record.platform != Platform::Whatsapp || !self.own_number(connection_id) {
            return false;
        }
        platform_channel_id.split('@').next().unwrap_or("") != record.workspace_id
    }

    /// `workingMessage`.
    pub fn working_message(&self, connection_id: &str) -> bool {
        self.ports.credentials(connection_id).map(|values| whatsapp_credentials(&values).working_message).unwrap_or(true)
    }

    /// `statusReactions`.
    pub fn status_reactions(&self, connection_id: &str) -> bool {
        self.ports.credentials(connection_id).map(|values| whatsapp_credentials(&values).status_reactions).unwrap_or(true)
    }

    fn connection_id(&self, workspace_id: &str) -> Result<String, ConnectError> {
        self.store
            .connection_for_workspace(Platform::Whatsapp, workspace_id)
            .filter(|record| self.ports.has_credentials(&record.connection_id))
            .map(|record| record.connection_id)
            .ok_or_else(|| ConnectError::of(Text::NotConnected))
    }
}

#[async_trait]
impl WhatsAppPolicy for WhatsAppConnect {
    async fn rules(&self, workspace_id: &str) -> SenderRules {
        self.rules_of(workspace_id)
    }

    fn known_rules(&self, workspace_id: &str) -> SenderRules {
        self.rules_of(workspace_id)
    }

    async fn pairing(&self, workspace_id: &str, sender_id: &str, name: &str) -> Option<PairingRequested> {
        self.pairing_of(workspace_id, sender_id, name)
    }

    fn history(&self, workspace_id: &str) -> Option<WhatsAppHistory> {
        let record = self.store.connection_for_workspace(Platform::Whatsapp, workspace_id)?;
        Some(WhatsAppHistory { connection_id: record.connection_id, store: Arc::clone(&self.history) })
    }
}

impl ConnectionHooks for WhatsAppConnect {
    fn without_status_post(&self, connection_id: &str) -> bool {
        !self.working_message(connection_id)
    }

    fn quiet_end(&self, connection_id: &str, platform_channel_id: &str) -> bool {
        self.posts_as_owner(connection_id, platform_channel_id)
    }

    fn status_reactions(&self, connection_id: &str) -> bool {
        WhatsAppConnect::status_reactions(self, connection_id)
    }
}
