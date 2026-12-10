//! `WhatsAppConnect` (the link flow and the sender settings, port of `whatsapp-connect.ts`) against the local
//! mock server and the in-memory messaging store. No WhatsApp server is involved.
mod support;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use codebot_messaging::history::MemoryHistoryStore;
use codebot_messaging::service::ports::ConnectionHooks;
use codebot_messaging::store::{ConnectionChanges, MemoryMessagingStore, MessagingStore, SenderKind};
use codebot_messaging::types::Platform;
use codebot_whatsapp::app::connect::{
    ConnectError, LinkError, LinkMethod, LinkStatus, StartLinkInput, WhatsAppConnect, WhatsAppConnectPorts,
    WhatsAppLinkState, WhatsAppSender,
};
use codebot_whatsapp::app::runtime::{RuntimeOptions, WhatsAppPolicy, WhatsAppRuntime};
use codebot_whatsapp::app::texts::{text, Text};
use codebot_whatsapp::binary::Node;
use codebot_whatsapp::session::Timings;
use codebot_whatsapp::store::{new_store_key, system_clock};
use codebot_whatsapp::ws::WsDialer;
use support::{
    log_in_until_closed, pair, scan, serve_post, show_qr, text_for, FakeDevice, MockServer, OWN_PN, WAIT,
};

const NUMBER: &str = "15550001111";

fn runtime(server: &MockServer, root: &Path) -> Arc<WhatsAppRuntime> {
    WhatsAppRuntime::new(RuntimeOptions {
        root: root.to_path_buf(),
        dialer: Arc::new(WsDialer::local(server.address.clone())),
        media: Default::default(),
        timings: Timings {
            backoff_scale: 0.01,
            chat_pacing: Duration::from_millis(1),
            ack_wait: Duration::from_secs(5),
            ..Timings::default()
        },
        cert_root: server.root.public,
        fetch_version: None,
        clock: system_clock(),
    })
}

/// The service's side (`WhatsAppConnectHooks` and the credential vault).
#[derive(Default)]
struct Ports {
    store: Arc<MemoryMessagingStore>,
    credentials: Mutex<HashMap<String, HashMap<String, String>>>,
    prepared: Mutex<Vec<(String, String)>>,
    finished: Mutex<Vec<(String, HashMap<String, String>)>>,
    refuse_finish: bool,
}

impl Ports {
    fn values(&self, connection_id: &str) -> HashMap<String, String> {
        self.credentials.lock().unwrap().get(connection_id).cloned().unwrap_or_default()
    }
}

#[async_trait]
impl WhatsAppConnectPorts for Ports {
    fn credentials(&self, connection_id: &str) -> Option<HashMap<String, String>> {
        self.credentials.lock().unwrap().get(connection_id).cloned()
    }

    fn has_credentials(&self, connection_id: &str) -> bool {
        self.credentials.lock().unwrap().contains_key(connection_id)
    }

    async fn set_credentials(&self, connection_id: &str, values: HashMap<String, String>) -> Result<(), String> {
        self.credentials.lock().unwrap().insert(connection_id.to_string(), values);
        Ok(())
    }

    async fn prepare(&self, workspace_id: &str, workspace_name: &str) -> Result<String, String> {
        self.prepared.lock().unwrap().push((workspace_id.to_string(), workspace_name.to_string()));
        let record = self.store.ensure_connection(Platform::Whatsapp, workspace_id, workspace_name);
        record.map(|record| record.connection_id).map_err(|error| error.to_string())
    }

    async fn finish(&self, connection_id: &str, values: HashMap<String, String>) -> Result<(), String> {
        if self.refuse_finish {
            return Err("the vault is locked".into());
        }
        self.finished.lock().unwrap().push((connection_id.to_string(), values.clone()));
        self.credentials.lock().unwrap().insert(connection_id.to_string(), values);
        Ok(())
    }
}

fn connect(runtime: &Arc<WhatsAppRuntime>, ports: &Arc<Ports>) -> Arc<WhatsAppConnect> {
    WhatsAppConnect::new(
        Arc::clone(runtime),
        Arc::clone(&ports.store) as Arc<dyn MessagingStore>,
        Arc::new(MemoryHistoryStore::new()),
        Arc::clone(ports) as Arc<dyn WhatsAppConnectPorts>,
    )
}

async fn until(connect: &WhatsAppConnect, what: &str, done: impl Fn(&WhatsAppLinkState) -> bool) -> WhatsAppLinkState {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let state = connect.link_state();
        if done(&state) {
            return state;
        }
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for {what}: {state:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn link_stores(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root)
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with("link-") && name.ends_with(".db"))
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn links_a_number_with_a_qr_code_and_replaces_the_old_store() {
    let mut server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let runtime = runtime(&server, dir.path());
    let ports = Arc::new(Ports::default());
    // The number was linked before, with another store and the working message off.
    let earlier = ports.store.ensure_connection(Platform::Whatsapp, NUMBER, "Old").unwrap();
    let old_key = new_store_key();
    runtime.open("old", &old_key, false).unwrap();
    runtime.close("old");
    assert!(dir.path().join("old.db").exists());
    ports.credentials.lock().unwrap().insert(
        earlier.connection_id.clone(),
        HashMap::from([
            ("storeId".to_string(), "old".to_string()),
            ("whatsappStoreKey".to_string(), B64.encode(old_key)),
            ("workingMessage".to_string(), "0".to_string()),
        ]),
    );
    let connect = connect(&runtime, &ports);

    let input = StartLinkInput { method: LinkMethod::Qr, phone_number: None, own_number: true };
    let started = connect.start_link(input).await;
    assert_eq!(started.status, LinkStatus::Waiting);
    assert_eq!(link_stores(dir.path()).len(), 1, "the link has its own store");
    let mut conn = server.next_conn().await;
    assert!(conn.payload.device_pairing_data.is_some(), "a new device registers");
    show_qr(&conn);
    let shown = until(&connect, "the QR code", |state| state.qr.is_some()).await;
    assert_eq!(shown.status, LinkStatus::Waiting);
    let mut conn = scan(&mut server, &mut conn, shown.qr.as_deref().unwrap()).await;

    let linked = until(&connect, "linked", |state| state.status != LinkStatus::Waiting).await;
    assert_eq!(
        linked,
        WhatsAppLinkState { status: LinkStatus::Linked, workspace_id: Some(NUMBER.into()), ..WhatsAppLinkState::idle() }
    );
    let masked = format!("+{}1111", "\u{2022}".repeat(7));
    assert_eq!(*ports.prepared.lock().unwrap(), [(NUMBER.to_string(), format!("Shop ({masked})"))]);
    let (connection_id, values) = ports.finished.lock().unwrap()[0].clone();
    assert_eq!(connection_id, earlier.connection_id, "the same connection");
    let store_id = values["storeId"].clone();
    assert!(store_id.starts_with("link-"), "{store_id}");
    assert_eq!(B64.decode(&values["whatsappStoreKey"]).unwrap().len(), 32);
    assert_eq!(values["ownNumber"], "1");
    assert_eq!(values["workingMessage"], "0", "a setting that was off stays off");
    assert!(!values.contains_key("statusReactions"));
    assert!(!dir.path().join("old.db").exists(), "the old store is deleted");
    assert!(dir.path().join(format!("{store_id}.db")).exists(), "the link's store is kept");
    assert!(runtime.get(&store_id).is_some(), "and stays open for the connection");

    // The welcome goes to the own chat, through the linked session. The own chat keeps its phone number (as
    // `#address` of the TypeScript session), so the phone's copy goes to device 0 of the number.
    let mut phone = FakeDevice::new("15550001111@s.whatsapp.net");
    let stanza = serve_post(&mut conn, &phone, &FakeDevice::new("unused@s.whatsapp.net")).await;
    assert_eq!(stanza.get_attr("to"), Some(OWN_PN));
    assert_eq!(text_for(&stanza, OWN_PN, &mut phone), text(Text::WelcomeOwn));
    conn.send(Node::new("ack").attr("class", "message").attr("id", stanza.get_attr("id").unwrap()));

    // A new link replaces nothing while none runs; cancelling an idle link keeps the state.
    connect.cancel_link().await;
    assert_eq!(connect.link_state().status, LinkStatus::Linked);
    tokio::time::timeout(Duration::from_secs(10), connect.shutdown()).await.expect("connect shuts down");
    tokio::time::timeout(Duration::from_secs(10), runtime.shutdown()).await.expect("the runtime shuts down");
}

#[tokio::test]
async fn a_phone_code_is_asked_once_and_a_refusal_ends_the_link() {
    let mut server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let runtime = runtime(&server, dir.path());
    let ports = Arc::new(Ports::default());
    let connect = connect(&runtime, &ports);

    let input = StartLinkInput { method: LinkMethod::Code, phone_number: Some(NUMBER.into()), own_number: false };
    connect.start_link(input).await;
    let mut conn = server.next_conn().await;
    show_qr(&conn);
    let hello = conn.wait_for("the companion hello", |n| n.tag == "iq" && n.get_attr("xmlns") == Some("md")).await;
    let reg = hello.child("link_code_companion_reg").expect("link_code_companion_reg");
    assert_eq!(reg.get_attr("stage"), Some("companion_hello"));
    let shown = until(&connect, "the phone code", |state| state.code.is_some()).await;
    let code = shown.code.unwrap();
    assert_eq!(code.len(), 8, "{code}");
    assert!(code.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()), "{code}");
    assert_eq!(shown.qr, None, "a code link shows no QR code");
    // A second code from the server asks for nothing more.
    show_qr(&conn);
    let second = conn.wait_for("a second hello", |n| n.child("link_code_companion_reg").is_some());
    assert!(tokio::time::timeout(Duration::from_millis(300), second).await.is_err(), "one companion hello");

    // The phone refuses (logged out): the link fails and its store is gone.
    conn.send(Node::new("failure").attr("reason", "401"));
    let failed = until(&connect, "the refusal", |state| state.status == LinkStatus::Failed).await;
    assert_eq!(failed.error, Some(LinkError::Refused));
    let deadline = tokio::time::Instant::now() + WAIT;
    while !link_stores(dir.path()).is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "the link's store is deleted");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(ports.finished.lock().unwrap().is_empty());
    connect.shutdown().await;
    runtime.shutdown().await;
}

#[tokio::test]
async fn a_link_fails_as_unavailable_when_the_store_cannot_open_or_be_saved() {
    let mut server = MockServer::start().await;
    // The folder of the stores is a file: nothing opens.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("not-a-folder");
    std::fs::write(&file, b"x").unwrap();
    let blocked = runtime(&server, &file);
    let ports = Arc::new(Ports::default());
    let connect_blocked = connect(&blocked, &ports);
    let input = StartLinkInput { method: LinkMethod::Qr, phone_number: None, own_number: true };
    let failed = connect_blocked.start_link(input.clone()).await;
    assert_eq!(failed, WhatsAppLinkState { status: LinkStatus::Failed, error: Some(LinkError::Unavailable), ..WhatsAppLinkState::idle() });
    blocked.shutdown().await;

    // The phone links, but the credentials cannot be saved: the new store is deleted.
    let runtime = runtime(&server, dir.path());
    let ports = Arc::new(Ports { refuse_finish: true, ..Ports::default() });
    let connect = connect(&runtime, &ports);
    connect.start_link(input).await;
    let mut conn = server.next_conn().await;
    show_qr(&conn);
    let shown = until(&connect, "the QR code", |state| state.qr.is_some()).await;
    pair(&mut conn, shown.qr.as_deref().unwrap()).await;
    // The link ends as soon as the session opens, so the client may leave its login at any point.
    let (failed, ()) = tokio::join!(
        until(&connect, "the failure", |state| state.status != LinkStatus::Waiting),
        log_in_until_closed(&mut server),
    );
    assert_eq!(failed.error, Some(LinkError::Unavailable));
    assert!(link_stores(dir.path()).is_empty(), "the new store is deleted");
    connect.shutdown().await;
    runtime.shutdown().await;
}

#[tokio::test]
async fn senders_requests_and_settings() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let runtime = runtime(&server, dir.path());
    let ports = Arc::new(Ports::default());
    let record = ports.store.ensure_connection(Platform::Whatsapp, NUMBER, "Shop").unwrap();
    let id = record.connection_id.clone();
    // Pairing requests come only while the connection is on.
    ports.store.update_connection(&id, ConnectionChanges { enabled: Some(true), ..Default::default() });
    let connect = connect(&runtime, &ports);
    let not_connected = ConnectError(text(Text::NotConnected).to_string());

    // Without credentials the number is not connected.
    let sender = WhatsAppSender { id: "4915112345678".into(), kind: SenderKind::Contact, name: "Bob".into(), read_only: None };
    assert_eq!(connect.add_sender(NUMBER, sender.clone()).await, Err(not_connected.clone()));
    assert!(connect.accounts().is_empty());
    ports.credentials.lock().unwrap().insert(
        id.clone(),
        HashMap::from([("storeId".to_string(), "s1".to_string()), ("ownNumber".to_string(), "0".to_string())]),
    );

    // Senders: a typed number is kept as typed while the number is not open (no account check).
    connect.add_sender(NUMBER, sender).await.unwrap();
    let group = WhatsAppSender { id: "120363@g.us".into(), kind: SenderKind::Group, name: "Team".into(), read_only: None };
    connect.add_sender(NUMBER, group).await.unwrap();
    let digits = WhatsAppSender { id: "4915199999999".into(), kind: SenderKind::Contact, name: " 4915199999999 ".into(), read_only: None };
    connect.add_sender(NUMBER, digits).await.unwrap();
    connect.set_sender_read_only(NUMBER, "120363@g.us", true).unwrap();
    assert_eq!(
        connect.set_sender_read_only(NUMBER, "nobody", true),
        Err(ConnectError(text(Text::SenderNotFound).to_string()))
    );
    let rules = connect.rules(NUMBER).await;
    assert!(!rules.own_number);
    assert_eq!(
        rules.contacts.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect::<Vec<_>>(),
        [("4915112345678", "Bob"), ("4915199999999", "")],
        "a name that is only digits is no name"
    );
    assert_eq!(rules.groups.iter().collect::<Vec<_>>(), ["120363@g.us"]);
    assert!(rules.read_only.contains("120363@g.us"));
    assert!(connect.known_rules("unknown").own_number, "an unknown number is the owner's");

    // A pairing request on a dedicated number; approving it allows the sender.
    let requested = connect.pairing(NUMBER, "4917000000000", "Eve").await.expect("a request");
    assert!(requested.created);
    assert_eq!(requested.code.len(), 6);
    let again = connect.pairing(NUMBER, "4917000000000", "Eve").await.unwrap();
    assert_eq!((again.code.as_str(), again.created), (requested.code.as_str(), false), "the same request");
    let account = connect.accounts().remove(0);
    assert_eq!(account.workspace_id, NUMBER);
    assert_eq!(account.pending_requests.len(), 1);
    assert_eq!(account.pending_requests[0].sender_id, "4917000000000");
    assert_eq!(
        connect.answer_request(NUMBER, "WRONG1", true).await,
        Err(ConnectError(text(Text::RequestEnded).to_string()))
    );
    connect.answer_request(NUMBER, &requested.code, true).await.unwrap();
    assert!(connect.rules(NUMBER).await.contacts.contains_key("4917000000000"));
    connect.remove_sender(NUMBER, "4917000000000").unwrap();
    assert!(!connect.rules(NUMBER).await.contacts.contains_key("4917000000000"));

    // The settings are credential flags; the own number has no pairing requests.
    connect.set_working_message(NUMBER, false).await.unwrap();
    connect.set_status_reactions(NUMBER, false).await.unwrap();
    assert_eq!(ports.values(&id)["workingMessage"], "0");
    assert_eq!(ports.values(&id)["statusReactions"], "0");
    assert!(connect.without_status_post(&id));
    assert!(!ConnectionHooks::status_reactions(connect.as_ref(), &id));
    assert!(!connect.quiet_end(&id, "4915112345678@s.whatsapp.net"), "a dedicated number posts as itself");
    connect.pairing(NUMBER, "4917000000001", "Max").await.unwrap();
    connect.set_own_number(NUMBER, true).await.unwrap();
    assert_eq!(ports.values(&id)["ownNumber"], "1");
    assert!(connect.accounts()[0].pending_requests.is_empty(), "the requests end");
    assert!(connect.pairing(NUMBER, "4917000000002", "Ann").await.is_none(), "none on the own number");
    assert!(connect.quiet_end(&id, "4915112345678@s.whatsapp.net"), "the owner's post to another chat");
    assert!(!connect.quiet_end(&id, &format!("{NUMBER}@s.whatsapp.net")), "the own chat");
    assert_eq!(connect.history(NUMBER).map(|history| history.connection_id), Some(id.clone()));

    // The groups need the number's session.
    assert_eq!(connect.groups(NUMBER).await, Err(not_connected));
    connect.shutdown().await;
    runtime.shutdown().await;
}
