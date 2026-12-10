//! A local mock of the WhatsApp chat server for the tests: a websocket on 127.0.0.1, the responder side of
//! the Noise handshake with a test certificate chain, and encrypted binary nodes. Plus a fake contact device
//! with its own Signal keys. Nothing here talks to WhatsApp.
#![allow(dead_code)]
use codebot_whatsapp::binary::{decode_node, encode_node, Node};
use codebot_whatsapp::crypto::{
    generate_key_pair, shared_key, sign, signed_key_pair, with_key_type, KeyPair, SignedKeyPair,
};
use codebot_whatsapp::noise::{FrameDecoder, NoiseHandshake, TransportReader, TransportWriter, NOISE_WA_HEADER};
use codebot_whatsapp::payload::encode_big_endian;
use codebot_whatsapp::proto;
use codebot_whatsapp::signal::messages::decode_pre_key_signal_message;
use codebot_whatsapp::signal::session_builder::{initiate_session, respond_session, PreKeyBundle, PreKeyPublic, SignedPreKeyPublic};
use codebot_whatsapp::signal::session_cipher::{
    decrypt_pre_key_signal_message, decrypt_signal_message, encrypt_message, EncryptedMessage, LocalParty,
};
use codebot_whatsapp::signal::session_record::SessionRecord;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use codebot_whatsapp::client::{Client, ClientConfig, ClientEvent};
use codebot_whatsapp::crypto::{hmac_sha256, verify};
use codebot_whatsapp::payload::{Browser, PayloadConfig, DEFAULT_VERSION};
use codebot_whatsapp::repository::SignalRepository;
use codebot_whatsapp::socket::{reason, SocketConfig};
use codebot_whatsapp::store::{system_clock, DeviceStore};
use codebot_whatsapp::ws::WsDialer;
use futures_util::{SinkExt, StreamExt};
use prost::Message as _;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::Message;

pub const WAIT: Duration = Duration::from_secs(20);

pub struct MockServer {
    pub address: String,
    pub root: KeyPair,
    pub origins: Arc<Mutex<Vec<String>>>,
    conns: mpsc::Receiver<ServerConn>,
}

pub struct ServerConn {
    pub payload: proto::ClientPayload,
    pub routing_info: Option<Vec<u8>>,
    out: mpsc::UnboundedSender<Option<Node>>,
    nodes: mpsc::UnboundedReceiver<Node>,
    /// Every node the client sent, in order.
    pub seen: Vec<Node>,
}

fn certificate(root: &KeyPair, server_static: &KeyPair) -> Vec<u8> {
    let intermediate = generate_key_pair();
    let inter_details = proto::cert_chain::noise_certificate::Details {
        serial: Some(1),
        issuer_serial: Some(0),
        key: Some(intermediate.public.to_vec()),
        not_before: Some(0),
        not_after: Some(u64::MAX / 2),
    }
    .encode_to_vec();
    let leaf_details = proto::cert_chain::noise_certificate::Details {
        serial: Some(2),
        issuer_serial: Some(1),
        key: Some(server_static.public.to_vec()),
        ..Default::default()
    }
    .encode_to_vec();
    proto::CertChain {
        leaf: Some(proto::cert_chain::NoiseCertificate {
            signature: Some(sign(&intermediate.private, &leaf_details).unwrap().to_vec()),
            details: Some(leaf_details),
        }),
        intermediate: Some(proto::cert_chain::NoiseCertificate {
            signature: Some(sign(&root.private, &inter_details).unwrap().to_vec()),
            details: Some(inter_details),
        }),
    }
    .encode_to_vec()
}

fn frame(data: &[u8]) -> Vec<u8> {
    let mut out = vec![(data.len() >> 16) as u8, (data.len() >> 8) as u8, data.len() as u8];
    out.extend_from_slice(data);
    out
}

impl MockServer {
    pub async fn start() -> MockServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("ws://{}/ws/chat", listener.local_addr().unwrap());
        let root = generate_key_pair();
        let origins = Arc::new(Mutex::new(Vec::new()));
        let (tx, conns) = mpsc::channel(8);
        let root_for_task = root.clone();
        let origins_for_task = Arc::clone(&origins);
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else { return };
                let tx = tx.clone();
                let root = root_for_task.clone();
                let origins = Arc::clone(&origins_for_task);
                tokio::spawn(async move {
                    let callback = |request: &Request, response: Response| {
                        if let Some(origin) = request.headers().get("Origin") {
                            origins.lock().unwrap().push(origin.to_str().unwrap_or_default().to_string());
                        }
                        Ok(response)
                    };
                    let Ok(ws) = tokio_tungstenite::accept_hdr_async(tcp, callback).await else { return };
                    if let Some(conn) = handshake(ws, root).await {
                        let _ = tx.send(conn).await;
                    }
                });
            }
        });
        MockServer {
            address,
            root,
            origins,
            conns,
        }
    }

    pub async fn next_conn(&mut self) -> ServerConn {
        tokio::time::timeout(WAIT, self.conns.recv())
            .await
            .expect("a client connection")
            .expect("server running")
    }
}

async fn handshake(
    ws: tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    root: KeyPair,
) -> Option<ServerConn> {
    let (mut sink, mut stream) = ws.split();
    let mut decoder = FrameDecoder::default();
    let mut first = true;
    let mut routing_info = None;
    let mut read_frame = async |decoder: &mut FrameDecoder, first: &mut bool, routing: &mut Option<Vec<u8>>| loop {
        if let Some(frame) = decoder.next_frame() {
            return Some(frame);
        }
        let message = stream.next().await?.ok()?;
        let Message::Binary(bytes) = message else { continue };
        let mut bytes = bytes.to_vec();
        if *first {
            *first = false;
            if bytes.starts_with(b"ED") {
                let len = ((bytes[4] as usize) << 16) | ((bytes[5] as usize) << 8) | bytes[6] as usize;
                *routing = Some(bytes[7..7 + len].to_vec());
                bytes.drain(..7 + len);
            }
            assert_eq!(&bytes[..4], &NOISE_WA_HEADER);
            bytes.drain(..4);
        }
        decoder.push(&bytes);
    };
    let hello = read_frame(&mut decoder, &mut first, &mut routing_info).await?;
    let hello = proto::HandshakeMessage::decode(hello.as_slice()).ok()?.client_hello?;
    let client_ephemeral: [u8; 32] = hello.ephemeral?.try_into().ok()?;
    let server_ephemeral = generate_key_pair();
    let server_static = generate_key_pair();
    let mut noise = NoiseHandshake::new(
        KeyPair {
            public: client_ephemeral,
            private: [0; 32],
        },
        &NOISE_WA_HEADER,
        root.public,
    );
    noise.authenticate(&server_ephemeral.public);
    noise.mix_into_key(&shared_key(&server_ephemeral.private, &client_ephemeral).unwrap());
    let static_enc = noise.encrypt(&server_static.public).unwrap();
    noise.mix_into_key(&shared_key(&server_static.private, &client_ephemeral).unwrap());
    let payload_enc = noise.encrypt(&certificate(&root, &server_static)).unwrap();
    let server_hello = proto::HandshakeMessage {
        server_hello: Some(proto::handshake_message::ServerHello {
            ephemeral: Some(server_ephemeral.public.to_vec()),
            r#static: Some(static_enc),
            payload: Some(payload_enc),
            ..Default::default()
        }),
        ..Default::default()
    };
    sink.send(Message::Binary(frame(&server_hello.encode_to_vec()).into())).await.ok()?;
    let finish = read_frame(&mut decoder, &mut first, &mut routing_info).await?;
    let finish = proto::HandshakeMessage::decode(finish.as_slice()).ok()?.client_finish?;
    let client_static = noise.decrypt(&finish.r#static?).ok()?;
    noise.mix_into_key(&shared_key(&server_ephemeral.private, &client_static).unwrap());
    let payload = noise.decrypt(&finish.payload?).ok()?;
    let payload = proto::ClientPayload::decode(payload.as_slice()).ok()?;
    let (mut writer, mut reader): (TransportWriter, TransportReader) = noise.finish_responder();

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Option<Node>>();
    let (node_tx, nodes) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(next) = out_rx.recv().await {
            let Some(node) = next else {
                let _ = sink.close().await;
                return;
            };
            let bytes = encode_node(&node).unwrap();
            let encrypted = writer.encrypt(&bytes).unwrap();
            if sink.send(Message::Binary(frame(&encrypted).into())).await.is_err() {
                return;
            }
        }
    });
    let pong = out_tx.clone();
    tokio::spawn(async move {
        loop {
            let frame = loop {
                if let Some(frame) = decoder.next_frame() {
                    break Some(frame);
                }
                match stream.next().await {
                    Some(Ok(Message::Binary(bytes))) => decoder.push(&bytes),
                    Some(Ok(_)) => {}
                    _ => break None,
                }
            };
            let Some(frame) = frame else { return };
            let plain = reader.decrypt(&frame).unwrap();
            let node = decode_node(&plain).unwrap();
            // Keep-alive pings are answered here, as the server does.
            if node.tag == "iq" && node.get_attr("xmlns") == Some("w:p") {
                let _ = pong.send(Some(
                    Node::new("iq")
                        .attr("id", node.get_attr("id").unwrap_or_default())
                        .attr("type", "result")
                        .attr("from", "s.whatsapp.net"),
                ));
                continue;
            }
            if node_tx.send(node).is_err() {
                return;
            }
        }
    });
    Some(ServerConn {
        payload,
        routing_info,
        out: out_tx,
        nodes,
        seen: Vec::new(),
    })
}

impl ServerConn {
    pub fn send(&self, node: Node) {
        let _ = self.out.send(Some(node));
    }

    /// Closes the websocket from the server side.
    pub fn hang_up(&self) {
        let _ = self.out.send(None);
    }

    pub async fn recv(&mut self) -> Option<Node> {
        let node = tokio::time::timeout(WAIT, self.nodes.recv()).await.ok()??;
        self.seen.push(node.clone());
        Some(node)
    }

    /// Reads until a node matches; the others are kept in `seen`.
    pub async fn wait_for(&mut self, what: &str, matches: impl Fn(&Node) -> bool) -> Node {
        loop {
            let node = self.recv().await.unwrap_or_else(|| panic!("no {what} from the client"));
            if matches(&node) {
                return node;
            }
        }
    }

    pub async fn wait_iq(&mut self, xmlns: &str) -> Node {
        self.wait_for(xmlns, |n| n.tag == "iq" && n.get_attr("xmlns") == Some(xmlns)).await
    }

    pub fn reply(&self, iq: &Node, children: Vec<Node>) {
        let mut answer = Node::new("iq")
            .attr("id", iq.get_attr("id").unwrap())
            .attr("type", "result")
            .attr("from", "s.whatsapp.net");
        if !children.is_empty() {
            answer = answer.children(children);
        }
        self.send(answer);
    }

    /// Answers the queries a client makes after `success` (prekey count, upload, passive, digest, props).
    pub async fn serve_login(&mut self, server_prekeys: u32) -> Option<Node> {
        let mut upload = None;
        let count = self.wait_for("prekey count", |n| n.tag == "iq" && n.get_attr("xmlns") == Some("encrypt") && n.child("count").is_some()).await;
        self.reply(&count, vec![Node::new("count").attr("value", server_prekeys.to_string())]);
        loop {
            let iq = self.wait_for("login query", |n| n.tag == "iq").await;
            match iq.get_attr("xmlns") {
                Some("encrypt") if iq.get_attr("type") == Some("set") => {
                    upload = Some(iq.clone());
                    self.reply(&iq, vec![]);
                }
                Some("passive") => self.reply(&iq, vec![]),
                Some("encrypt") if iq.child("digest").is_some() => self.reply(&iq, vec![Node::new("digest")]),
                Some("abt") => {
                    self.reply(&iq, vec![Node::new("props").attr("hash", "h1").children(vec![
                        Node::new("prop").attr("name", "10518").attr("value", "true"),
                    ])]);
                    return upload;
                }
                _ => self.reply(&iq, vec![]),
            }
        }
    }
}

/// A contact's phone with its own Signal keys (device 0).
pub struct FakeDevice {
    pub jid: String,
    pub identity: KeyPair,
    pub registration_id: u32,
    pub signed: SignedKeyPair,
    pub one_time: (u32, KeyPair),
    pub sessions: HashMap<String, SessionRecord>,
}

impl FakeDevice {
    pub fn new(jid: &str) -> FakeDevice {
        let identity = generate_key_pair();
        let signed = signed_key_pair(&identity.private, 7).unwrap();
        FakeDevice {
            jid: jid.into(),
            registration_id: 4242,
            signed,
            one_time: (31, generate_key_pair()),
            identity,
            sessions: HashMap::new(),
        }
    }

    /// The `<user>` node of a key fetch answer.
    pub fn bundle_node(&self, jid: &str) -> Node {
        Node::new("user").attr("jid", jid).children(vec![
            Node::new("registration").bytes(encode_big_endian(self.registration_id, 4)),
            Node::new("type").bytes(vec![5u8]),
            Node::new("identity").bytes(self.identity.public.to_vec()),
            Node::new("skey").children(vec![
                Node::new("id").bytes(encode_big_endian(self.signed.key_id, 3)),
                Node::new("value").bytes(self.signed.key_pair.public.to_vec()),
                Node::new("signature").bytes(self.signed.signature.clone()),
            ]),
            Node::new("key").children(vec![
                Node::new("id").bytes(encode_big_endian(self.one_time.0, 3)),
                Node::new("value").bytes(self.one_time.1.public.to_vec()),
            ]),
        ])
    }

    fn local(&self) -> (Vec<u8>, u32) {
        (with_key_type(&self.identity.public).unwrap().to_vec(), self.registration_id)
    }

    /// Decrypts what the client encrypted for this device.
    pub fn decrypt(&mut self, from: &str, kind: &str, ciphertext: &[u8]) -> Vec<u8> {
        let (identity_key, registration_id) = self.local();
        let mut generate = generate_key_pair;
        let mut local = LocalParty {
            identity_key,
            registration_id,
            new_key_pair: &mut generate,
        };
        let record = self.sessions.entry(from.to_string()).or_default();
        if kind == "msg" {
            return decrypt_signal_message(record, &mut local, ciphertext).unwrap();
        }
        let message = decode_pre_key_signal_message(ciphertext).unwrap();
        let identity_private = self.identity.private;
        let signed = self.signed.key_pair.clone();
        let one_time = self.one_time.1.clone();
        decrypt_pre_key_signal_message(record, &mut local, &message, || {
            respond_session(&identity_private, &signed, message.pre_key_id.map(|_| &one_time), &message)
        })
        .unwrap()
        .plaintext
    }

    /// Starts a session from the client's uploaded keys and encrypts (a `pkmsg`).
    pub fn encrypt_to(&mut self, to: &str, bundle: Option<&PreKeyBundle>, plaintext: &[u8]) -> EncryptedMessage {
        let (identity_key, registration_id) = self.local();
        let mut generate = generate_key_pair;
        if let Some(bundle) = bundle {
            let state = initiate_session(&self.identity.private, bundle, &mut generate).unwrap();
            let mut record = SessionRecord::default();
            record.add_current_state(state);
            self.sessions.insert(to.to_string(), record);
        }
        let local = LocalParty {
            identity_key,
            registration_id,
            new_key_pair: &mut generate,
        };
        encrypt_message(self.sessions.get_mut(to).expect("a session"), &local, plaintext).unwrap()
    }
}

/// The client's prekey bundle from its upload iq (the first one-time key).
pub fn bundle_from_upload(upload: &Node) -> PreKeyBundle {
    let registration = upload.child_bytes("registration").unwrap();
    let identity = upload.child_bytes("identity").unwrap();
    let skey = upload.child("skey").unwrap();
    let first = upload.child("list").unwrap().all_children()[0].clone();
    PreKeyBundle {
        registration_id: u32::from_be_bytes(registration.try_into().unwrap()),
        identity_key: with_key_type(identity).unwrap().to_vec(),
        signed_pre_key: SignedPreKeyPublic {
            key_id: first_u24(skey.child_bytes("id").unwrap()),
            public_key: with_key_type(skey.child_bytes("value").unwrap()).unwrap().to_vec(),
            signature: skey.child_bytes("signature").unwrap().to_vec(),
        },
        pre_key: Some(PreKeyPublic {
            key_id: first_u24(first.child_bytes("id").unwrap()),
            public_key: with_key_type(first.child_bytes("value").unwrap()).unwrap().to_vec(),
        }),
    }
}

fn first_u24(bytes: &[u8]) -> u32 {
    ((bytes[0] as u32) << 16) | ((bytes[1] as u32) << 8) | bytes[2] as u32
}

/// Pads a message as `encodeWAMessage` does (fixed pad of 1 here).
pub fn padded(message: &proto::Message) -> Vec<u8> {
    let mut bytes = message.encode_to_vec();
    bytes.push(1);
    bytes
}

/// Removes the random padding.
pub fn unpadded(bytes: &[u8]) -> proto::Message {
    let pad = *bytes.last().unwrap() as usize;
    proto::Message::decode(&bytes[..bytes.len() - pad]).unwrap()
}

// ---- linking a device (shared by the client and session tests) ----

pub const ME: &str = "15550001111:7@s.whatsapp.net";
pub const ME_LID: &str = "999888777666555:7@lid";
pub const CONTACT: &str = "15559990000@s.whatsapp.net";

pub fn config(server: &MockServer) -> ClientConfig {
    let mut socket = SocketConfig::new(PayloadConfig {
        version: DEFAULT_VERSION,
        browser: Browser::mac_os("CodeBot"),
        sync_full_history: false,
        country_code: "US".into(),
        push_name: None,
    });
    socket.cert_root = server.root.public;
    ClientConfig::new(socket)
}

pub async fn next_event(events: &mut mpsc::Receiver<ClientEvent>, what: &str, matches: impl Fn(&ClientEvent) -> bool) -> ClientEvent {
    loop {
        let event = tokio::time::timeout(WAIT, events.recv())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
            .unwrap_or_else(|| panic!("events ended before {what}"));
        if matches(&event) {
            return event;
        }
    }
}

/// The phone's side of pairing: an ADV identity signed by the phone account key, HMAC'd with the secret
/// from the QR code.
pub fn pair_success(adv_secret: &[u8], client_identity: &[u8; 32], phone: &KeyPair) -> Node {
    let details = proto::AdvDeviceIdentity {
        raw_id: Some(77),
        timestamp: Some(1_700_000_000),
        key_index: Some(3),
        ..Default::default()
    }
    .encode_to_vec();
    let mut message = vec![6u8, 0];
    message.extend(&details);
    message.extend(client_identity);
    let signed = proto::AdvSignedDeviceIdentity {
        details: Some(details),
        account_signature_key: Some(phone.public.to_vec()),
        account_signature: Some(sign(&phone.private, &message).unwrap().to_vec()),
        device_signature: None,
    }
    .encode_to_vec();
    let hmac = proto::AdvSignedDeviceIdentityHmac {
        hmac: Some(hmac_sha256(adv_secret, &signed).to_vec()),
        details: Some(signed),
        account_type: None,
    }
    .encode_to_vec();
    Node::new("iq")
        .attr("from", "s.whatsapp.net")
        .attr("type", "set")
        .attr("id", "pair-1")
        .children(vec![Node::new("pair-success").children(vec![
            Node::new("device-identity").bytes(hmac),
            Node::new("platform").attr("name", "android"),
            Node::new("device").attr("jid", ME).attr("lid", ME_LID),
            Node::new("biz").attr("name", "Shop"),
        ])])
}

pub struct Linked {
    pub store: Arc<DeviceStore>,
    pub repo: Arc<SignalRepository>,
    pub client: Arc<Client>,
    pub events: mpsc::Receiver<ClientEvent>,
    pub conn: ServerConn,
    pub upload: Node,
    pub _dir: tempfile::TempDir,
}

/// Pairs a new device with a QR code, restarts, logs in and serves the login queries.
pub async fn link(server: &mut MockServer) -> Linked {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DeviceStore::open(&dir.path().join("store.db"), &[7u8; 32], system_clock()).unwrap());
    let repo = Arc::new(SignalRepository::new(Arc::clone(&store)));
    let dialer = WsDialer::local(server.address.clone());
    let (client, mut events, driver) = Client::connect(&dialer, Arc::clone(&store), Arc::clone(&repo), config(server))
        .await
        .expect("handshake with the mock server");
    // The test owns the driver (pattern D7 in the crate; a test may spawn).
    tokio::spawn(driver.run(tokio_util::sync::CancellationToken::new()));
    let mut conn = server.next_conn().await;
    assert!(conn.payload.device_pairing_data.is_some(), "a new device registers");
    assert_eq!(server.origins.lock().unwrap().last().map(String::as_str), Some("https://web.whatsapp.com"));

    conn.send(
        Node::new("iq").attr("from", "s.whatsapp.net").attr("type", "set").attr("id", "qr-1").children(vec![
            Node::new("pair-device").children(vec![
                Node::new("ref").bytes(b"2@first".to_vec()),
                Node::new("ref").bytes(b"2@second".to_vec()),
            ]),
        ]),
    );
    let ack = conn.wait_for("pair-device ack", |n| n.tag == "iq" && n.get_attr("id") == Some("qr-1")).await;
    assert_eq!(ack.get_attr("type"), Some("result"));
    let ClientEvent::Qr(qr) = next_event(&mut events, "a QR code", |e| matches!(e, ClientEvent::Qr(_))).await else {
        unreachable!()
    };
    let creds = store.creds();
    let fields: Vec<&str> = qr.split('#').nth(1).unwrap().split(',').collect();
    assert_eq!(fields[0], "2@first");
    assert_eq!(fields[1], B64.encode(creds.noise_key.public));
    assert_eq!(fields[2], B64.encode(creds.signed_identity_key.public));
    assert_eq!(fields[4], "9", "an unknown browser name (CodeBot) is OTHER_WEB_CLIENT, as in Baileys");
    let adv_secret = B64.decode(fields[3]).unwrap();

    // companion_reg_refresh: a new secret, the same code drawn again.
    conn.send(
        Node::new("notification")
            .attr("from", "s.whatsapp.net")
            .attr("type", "companion_reg_refresh")
            .attr("id", "n-1")
            .children(vec![Node::new("companion_reg_refresh")]),
    );
    let ClientEvent::Qr(again) = next_event(&mut events, "the QR redrawn", |e| matches!(e, ClientEvent::Qr(_))).await else {
        unreachable!()
    };
    let fields_again: Vec<&str> = again.split('#').nth(1).unwrap().split(',').collect();
    assert_eq!(fields_again[0], "2@first");
    assert_ne!(fields_again[3], fields[3], "the adv secret changed");
    conn.wait_for("the refresh ack", |n| n.tag == "ack" && n.get_attr("id") == Some("n-1")).await;
    let adv_secret_new = B64.decode(fields_again[3]).unwrap();
    // The old secret no longer verifies.
    let phone = generate_key_pair();
    let _ = adv_secret;
    conn.send(pair_success(&adv_secret_new, &creds.signed_identity_key.public, &phone));
    let sign_reply = conn.wait_for("pair-device-sign", |n| n.get_attr("id") == Some("pair-1")).await;
    next_event(&mut events, "paired", |e| matches!(e, ClientEvent::Paired)).await;
    let identity_node = &sign_reply.all_children()[0].all_children()[0];
    assert_eq!(identity_node.get_attr("key-index"), Some("3"));
    let signed = proto::AdvSignedDeviceIdentity::decode(identity_node.content_bytes().unwrap()).unwrap();
    assert!(signed.account_signature_key.is_none(), "the reply leaves out the account key");
    let mut device_message = vec![6u8, 1];
    device_message.extend(signed.details.clone().unwrap());
    device_message.extend(creds.signed_identity_key.public);
    device_message.extend(phone.public);
    assert!(verify(&creds.signed_identity_key.public, &device_message, signed.device_signature.as_ref().unwrap()));
    let creds = store.creds();
    assert_eq!(creds.me.as_ref().unwrap().id, ME);
    assert_eq!(creds.me.as_ref().unwrap().name.as_deref(), Some("Shop"));
    assert_eq!(creds.platform.as_deref(), Some("android"));
    assert!(creds.account.is_some());

    // The server asks for a restart.
    conn.send(Node::new("stream:error").attr("code", "515"));
    let ClientEvent::Closed(why) = next_event(&mut events, "close", |e| matches!(e, ClientEvent::Closed(_))).await else {
        unreachable!()
    };
    assert_eq!(why.code, reason::RESTART_REQUIRED);
    drop(client);

    // Login with the saved credentials (the store is reopened as after an app restart).
    let path = dir.path().join("store.db");
    drop(repo);
    let store = Arc::try_unwrap(store).expect("one owner");
    store.close();
    drop(store);
    let store = Arc::new(DeviceStore::open(&path, &[7u8; 32], system_clock()).unwrap());
    let repo = Arc::new(SignalRepository::new(Arc::clone(&store)));
    let (client, mut events, driver) = Client::connect(&dialer, Arc::clone(&store), Arc::clone(&repo), config(server))
        .await
        .expect("login handshake");
    tokio::spawn(driver.run(tokio_util::sync::CancellationToken::new()));
    let mut conn = server.next_conn().await;
    assert_eq!(conn.payload.username, Some(15550001111));
    assert_eq!(conn.payload.device, Some(7));
    assert_eq!(conn.payload.passive, Some(true));
    conn.send(Node::new("success").attr("t", "1700000000").attr("lid", ME_LID));
    let upload = conn.serve_login(0).await.expect("prekeys uploaded");
    assert_eq!(upload.child("list").unwrap().all_children().len(), 812);
    next_event(&mut events, "open", |e| matches!(e, ClientEvent::Open)).await;
    assert_eq!(store.creds().me.unwrap().lid.as_deref(), Some(ME_LID));
    assert_eq!(store.creds().next_pre_key_id, 813);
    Linked {
        store,
        repo,
        client,
        events,
        conn,
        upload,
        _dir: dir,
    }
}


// ---- the server's side of the app flows (host and connect tests) ----

/// The account's LID user (device 0 is the phone, device 7 this client).
pub const OWN_LID_USER: &str = "999888777666555@lid";
pub const OWN_PN: &str = "15550001111@s.whatsapp.net";
pub const CONTACT_LID: &str = "777000111@lid";
pub const OTHER: &str = "15558880000@s.whatsapp.net";
pub const OTHER_LID: &str = "777000222@lid";

pub fn device_list(jid: &str, ids: &[u32]) -> Node {
    Node::new("user").attr("jid", jid).children(vec![Node::new("devices").children(vec![Node::new("device-list")
        .children(
            ids.iter()
                .map(|id| {
                    let device = Node::new("device").attr("id", id.to_string());
                    if *id == 0 { device } else { device.attr("key-index", "1") }
                })
                .collect(),
        )])])
}

/// The LID of a number the mock server knows.
pub fn lid_of(pn: &str) -> &'static str {
    match pn {
        CONTACT => CONTACT_LID,
        OTHER => OTHER_LID,
        OWN_PN => OWN_LID_USER,
        other => panic!("no LID for {other}"),
    }
}

fn list_users(list: Option<&Node>) -> Vec<Node> {
    list.map(|list| list.all_children().to_vec()).unwrap_or_default()
}

/// Answers the queries a post makes (account check, LID, devices, keys) in whatever order they come, until the
/// message stanza; returns it. The keys asked for are the phone's (the own number, by LID or by phone number) and
/// the contact's.
pub async fn serve_post(conn: &mut ServerConn, phone: &FakeDevice, contact: &FakeDevice) -> Node {
    loop {
        let node = conn.wait_for("a query or the post", |n| n.tag == "iq" || n.tag == "message").await;
        if node.tag == "message" {
            return node;
        }
        match node.get_attr("xmlns") {
            Some("usync") => {
                let usync = node.child("usync").expect("usync");
                let query = usync.child("query").expect("usync query");
                let answered: Vec<Node> = list_users(usync.child("list"))
                    .iter()
                    .map(|user| {
                        if query.child("contact").is_some() {
                            let number = user.child("contact").and_then(Node::content_string).unwrap_or_default();
                            let jid = format!("{}@s.whatsapp.net", number.trim_start_matches('+'));
                            Node::new("user").attr("jid", jid).children(vec![Node::new("contact").attr("type", "in")])
                        } else if query.child("devices").is_some() {
                            let jid = user.get_attr("jid").unwrap();
                            device_list(jid, if jid == OWN_LID_USER { &[0, 7] } else { &[0] })
                        } else {
                            let jid = user.get_attr("jid").unwrap();
                            Node::new("user").attr("jid", jid).children(vec![Node::new("lid").attr("val", lid_of(jid))])
                        }
                    })
                    .collect();
                conn.reply(&node, vec![Node::new("usync").children(vec![Node::new("list").children(answered)])]);
            }
            Some("encrypt") if node.child("key").is_some() => {
                let bundles = list_users(node.child("key"))
                    .iter()
                    .map(|user| {
                        let jid = user.get_attr("jid").unwrap();
                        let device = if jid == OWN_LID_USER || jid == OWN_PN { phone } else { contact };
                        device.bundle_node(jid)
                    })
                    .collect();
                conn.reply(&node, vec![Node::new("list").children(bundles)]);
            }
            _ => conn.reply(&node, vec![]),
        }
    }
}

/// The text of a post as a device gets it (the own phone gets it inside a device-sent message).
pub fn text_of(message: &proto::Message) -> String {
    let message = message
        .device_sent_message
        .as_ref()
        .and_then(|sent| sent.message.as_deref())
        .unwrap_or(message);
    message
        .conversation
        .clone()
        .or_else(|| message.extended_text_message.as_ref().and_then(|e| e.text.clone()))
        .unwrap_or_default()
}

/// The text a post carries for this device of the stanza's participants.
pub fn text_for(stanza: &Node, device_jid: &str, device: &mut FakeDevice) -> String {
    let participants = stanza.child("participants").expect("participants");
    let to = participants
        .all_children()
        .iter()
        .find(|to| to.get_attr("jid") == Some(device_jid))
        .unwrap_or_else(|| panic!("nothing for {device_jid} in {stanza:?}"));
    let enc = &to.all_children()[0];
    text_of(&unpadded(&device.decrypt("client", enc.get_attr("type").unwrap(), enc.content_bytes().unwrap())))
}

/// A login on the next connection: `success`, then the login queries.
pub async fn log_in(server: &mut MockServer, prekeys: u32) -> (ServerConn, Option<Node>) {
    let mut conn = server.next_conn().await;
    conn.send(Node::new("success").attr("t", "1700000000").attr("lid", ME_LID));
    let upload = conn.serve_login(prekeys).await;
    (conn, upload)
}

/// The server shows the code to scan (one ref).
pub fn show_qr(conn: &ServerConn) {
    conn.send(
        Node::new("iq").attr("from", "s.whatsapp.net").attr("type", "set").attr("id", "qr-1").children(vec![
            Node::new("pair-device").children(vec![Node::new("ref").bytes(b"2@first".to_vec())]),
        ]),
    );
}

/// The phone scans the QR code: pair success, the restart, the login of the new device. Returns the new
/// connection.
pub async fn scan(server: &mut MockServer, conn: &mut ServerConn, qr: &str) -> ServerConn {
    pair(conn, qr).await;
    let (conn, upload) = log_in(server, 0).await;
    assert!(upload.is_some(), "the new device uploads its prekeys");
    conn
}

/// The pairing part of [`scan`]: `pair-success`, the client's signed answer, then the restart (515).
pub async fn pair(conn: &mut ServerConn, qr: &str) {
    assert!(qr.starts_with("https://wa.me/settings/linked_devices#2@first,"), "{qr}");
    let fields: Vec<&str> = qr.split('#').nth(1).unwrap().split(',').collect();
    let identity: [u8; 32] = B64.decode(fields[2]).unwrap().try_into().unwrap();
    let adv_secret = B64.decode(fields[3]).unwrap();
    conn.send(pair_success(&adv_secret, &identity, &generate_key_pair()));
    conn.wait_for("pair-device-sign", |n| n.get_attr("id") == Some("pair-1")).await;
    conn.send(Node::new("stream:error").attr("code", "515"));
}

/// A login on the next connection that the client may leave at any point: `success`, then the answers of
/// [`ServerConn::serve_login`] (no prekeys on the server) until the client hangs up or stays quiet.
pub async fn log_in_until_closed(server: &mut MockServer) {
    let mut conn = server.next_conn().await;
    conn.send(Node::new("success").attr("t", "1700000000").attr("lid", ME_LID));
    while let Some(node) = conn.recv().await {
        if node.tag != "iq" {
            continue;
        }
        let answer = match node.get_attr("xmlns") {
            Some("encrypt") if node.child("count").is_some() => vec![Node::new("count").attr("value", "0")],
            Some("encrypt") if node.child("digest").is_some() => vec![Node::new("digest")],
            Some("abt") => vec![Node::new("props").attr("hash", "h1")],
            _ => vec![],
        };
        conn.reply(&node, answer);
    }
}
