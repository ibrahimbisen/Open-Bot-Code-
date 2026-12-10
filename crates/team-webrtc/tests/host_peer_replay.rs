//! The host peer against the recording of the TS `TeamWebRtcHostPeer` (`tests/ts/record-host-peer.ts` wrote
//! `fixtures/host-peer.json`). Each scenario runs the same inputs here: a fake bridge page, a team store in memory and a
//! fake local Team API on 127.0.0.1 that serves the recorded routes and events. Per step, the frames sent, the peers
//! disconnected, the HTTP requests and event scopes the Team API saw, and the callbacks must equal the recording (after
//! the same placeholders). Header differences that are on purpose: `connection` and `accept-encoding` (see
//! `local_fetch`).
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use codebot_team::framing::{AuthTranscript, authentication_transcript};
use codebot_team::store::{MemoryIo, SharedTeamStore, TeamStore, sign_message};
use codebot_team_webrtc::bridge::Bridge;
use codebot_team_webrtc::bridge::fake::{FakeHost, FakePoster};
use codebot_team_webrtc::error::{RtcError, RtcResult};
use codebot_team_webrtc::hooks::{HostHooks, VerifiedTicket};
use codebot_team_webrtc::host_peer::{HostPeer, HostPeerConfig};
use codebot_team_webrtc::messages::{IcePolicy, IncomingConnection, Role};
use codebot_team_webrtc::page::PageMessage;
use futures_util::future::BoxFuture;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

/// What the peer did in one step (the recording's keys).
#[derive(Default, Debug)]
struct Seen {
    sends: Vec<Value>,
    disconnects: Vec<Value>,
    http: Vec<Value>,
    scopes: Vec<Value>,
    hooks: Vec<Value>,
}

type Shared = Arc<Mutex<Seen>>;

struct Hooks {
    seen: Shared,
    claims: VerifiedTicket,
    ticket: String,
}

impl HostHooks for Hooks {
    fn has_verify_client_ticket(&self) -> bool {
        true
    }

    fn verify_client_ticket(&self, ticket: String) -> BoxFuture<'static, RtcResult<VerifiedTicket>> {
        let result = if ticket == self.ticket { Ok(self.claims.clone()) } else { Err(RtcError::plain("Unknown ticket.")) };
        Box::pin(async move { result })
    }

    fn member_connected(&self, membership_id: &str, role: Role) {
        self.seen.lock().unwrap().hooks.push(json!(["memberConnected", membership_id, role.as_str()]));
    }

    fn peer_member_changed(&self, peer_id: &str, membership_id: Option<&str>) {
        self.seen.lock().unwrap().hooks.push(json!(["peerMemberChanged", peer_id, membership_id]));
    }

    fn path_changed(&self, session_id: &str, lost: bool) {
        self.seen.lock().unwrap().hooks.push(json!(["pathChanged", session_id, lost]));
    }
}

/// Reads one HTTP/1.1 request: method, target, lowercased headers, body (by `content-length`).
async fn read_request(stream: &mut TcpStream) -> Option<(String, String, BTreeMap<String, String>, Vec<u8>)> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break end;
        }
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head = String::from_utf8_lossy(&buffer[..end]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target) = (first.next()?.to_string(), first.next()?.to_string());
    let headers: BTreeMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_string()))
        .collect();
    let length = headers.get("content-length").and_then(|value| value.parse::<usize>().ok()).unwrap_or(0);
    let mut body = buffer[end + 4..].to_vec();
    while body.len() < length {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    Some((method, target, headers, body))
}

/// The fake local Team API: the recorded routes (else the fallback) and the `/v1/events` socket that sends the
/// recorded events after each scope.
async fn fake_team_api(fixture: Arc<Value>, seen: Shared) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else { return };
            let fixture = fixture.clone();
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut peek = vec![0u8; 64];
                let read = stream.peek(&mut peek).await.unwrap_or(0);
                if peek[..read].starts_with(b"GET /v1/events ") {
                    let seen_header = seen.clone();
                    let callback = move |request: &Request, mut response: Response| {
                        let protocols =
                            request.headers().get("sec-websocket-protocol").map(|v| v.to_str().unwrap().to_string());
                        seen_header.lock().unwrap().http.push(json!({
                            "method": "WS", "path": request.uri().path(),
                            "headers": { "sec-websocket-protocol": protocols }, "body": null,
                        }));
                        response.headers_mut().insert("sec-websocket-protocol", "codebot-team-v1".parse().unwrap());
                        Ok(response)
                    };
                    let Ok(mut socket) = tokio_tungstenite::accept_hdr_async(stream, callback).await else { return };
                    while let Some(Ok(message)) = socket.next().await {
                        if let Message::Text(text) = message {
                            seen.lock().unwrap().scopes.push(serde_json::from_str(&text).unwrap());
                            for event in fixture["events"].as_array().unwrap() {
                                socket.send(Message::text(event.to_string())).await.unwrap();
                            }
                        }
                    }
                    return;
                }
                while let Some((method, target, headers, body)) = read_request(&mut stream).await {
                    let mut recorded = headers.clone();
                    recorded.remove("connection");
                    seen.lock().unwrap().http.push(json!({
                        "method": method, "path": target, "headers": recorded,
                        "body": if body.is_empty() { Value::Null } else { Value::String(String::from_utf8(body).unwrap()) },
                    }));
                    let route = fixture["routes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|route| route["method"] == method.as_str() && route["path"] == target.as_str())
                        .unwrap_or(&fixture["fallback"]);
                    let status = route["status"].as_u64().unwrap();
                    let body = match &route["body"] {
                        _ if status == 204 => String::new(),
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    };
                    let content_type = route["contentType"].as_str().unwrap();
                    let mut response = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\n", body.len());
                    if !content_type.is_empty() {
                        response.push_str(&format!("Content-Type: {content_type}\r\n"));
                    }
                    response.push_str("\r\n");
                    response.push_str(&body);
                    if stream.write_all(response.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    port
}

/// The bridge with its page open; the page's `send` and `disconnect-peer` commands go to `seen`.
async fn open_bridge(seen: Shared) -> (Bridge, FakePoster) {
    let (host, mut pages) = FakeHost::new(true);
    let bridge = Bridge::new(host, IcePolicy::All);
    let starter = tokio::spawn({
        let bridge = bridge.clone();
        async move { bridge.start().await }
    });
    let mut page = pages.recv().await.unwrap();
    page.ready();
    starter.await.unwrap().unwrap();
    let poster = page.poster();
    tokio::spawn(async move {
        loop {
            let command: PageMessage = page.complete_next().await;
            let peer = command.fields.get("peerId").cloned().unwrap_or(Value::Null);
            match command.fields.get("type").and_then(Value::as_str) {
                Some("send") => {
                    let data = match (&command.binary, command.fields.get("data")) {
                        (Some(bytes), _) => json!({ "base64": base64::engine::general_purpose::STANDARD.encode(bytes) }),
                        (None, Some(text)) => text.clone(),
                        (None, None) => Value::Null,
                    };
                    let channel = command.fields.get("channel").cloned().unwrap_or(Value::Null);
                    seen.lock().unwrap().sends.push(json!({ "peerId": peer, "channel": channel, "data": data }));
                }
                Some("disconnect-peer") => seen.lock().unwrap().disconnects.push(peer),
                _ => {}
            }
        }
    });
    (bridge, poster)
}

fn counts(seen: &Seen) -> [usize; 5] {
    [seen.sends.len(), seen.disconnects.len(), seen.http.len(), seen.scopes.len(), seen.hooks.len()]
}

fn expected_counts(step: &Value) -> [usize; 5] {
    ["sends", "disconnects", "http", "scopes", "hooks"].map(|key| step[key].as_array().unwrap().len())
}

/// Ed25519 verification of a host signature (SPKI PEM key, base64url signature).
fn verifies(public_key_pem: &str, message: &str, signature: &str) -> bool {
    let body: String = public_key_pem.lines().filter(|line| !line.starts_with("-----")).collect();
    let der = base64::engine::general_purpose::STANDARD.decode(body).unwrap();
    let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(signature).unwrap();
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, &der[12..]).verify(message.as_bytes(), &signature).is_ok()
}

fn test_data(name: &str) -> std::path::PathBuf {
    let root = std::env::var("OBC").map_or_else(
        |_| std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")),
        |obc| std::path::PathBuf::from(obc).join("data"),
    );
    root.join("team-rtc").join(name)
}

async fn run_scenario(fixture: Arc<Value>, index: usize) {
    let scenario = &fixture["scenarios"][index];
    let name = scenario["name"].as_str().unwrap();
    let text = |key: &str| fixture[key].as_str().unwrap().to_string();
    let (peer_id, ticket, session_id, client_nonce) = (text("peerId"), text("ticket"), text("sessionId"), text("clientNonce"));
    let local_fingerprint = fixture["fingerprints"]["localFingerprint"].as_str().unwrap();
    let remote_fingerprint = fixture["fingerprints"]["remoteFingerprint"].as_str().unwrap();
    let expires = fixture["expires"].as_i64().unwrap();
    let client_public = fixture["client"]["publicKey"].as_str().unwrap();
    let client_private = fixture["client"]["privateKey"].as_str().unwrap();

    let now = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;
    let mut store = TeamStore::new(MemoryIo::new(), now);
    store.initialize().unwrap();
    store.configure("Loopback Server", "Owner.One", "a long enough password").unwrap();
    let identity = store.identity().unwrap();
    let host_id = identity.server_id.clone();
    let owner = store.owner_member_id().unwrap();
    let store = SharedTeamStore::new(store);

    let seen: Shared = Arc::default();
    let port = fake_team_api(fixture.clone(), seen.clone()).await;
    let (bridge, poster) = open_bridge(seen.clone()).await;
    let hooks = Arc::new(Hooks {
        seen: seen.clone(),
        ticket: ticket.clone(),
        claims: VerifiedTicket {
            session_id: session_id.clone(),
            host_id: host_id.clone(),
            user_id: "user-1".into(),
            membership_id: owner.clone(),
            role: Role::Owner,
            session_expires_at: expires as f64,
            client_public_key: client_public.to_string(),
        },
    });
    let config = Arc::new(HostPeerConfig {
        bridge,
        store,
        app_version: text("appVersion"),
        transfer_directory: test_data(&format!("host-peer-replay-{index}")),
        hooks,
    });
    let peer = HostPeer::new(config, &peer_id, &host_id, port);
    let (mut host_nonce, mut host_signature, mut token) = (String::new(), String::new(), String::new());

    for (number, step) in scenario["steps"].as_array().unwrap().iter().enumerate() {
        *seen.lock().unwrap() = Seen::default();
        let input = &step["input"];
        let post_data = |channel: &str, data: &str| {
            poster.post(json!({ "type": "data", "peerId": peer_id, "channel": channel, "data": data }), None);
        };
        match input["kind"].as_str().unwrap() {
            "incoming" => {
                peer.incoming(IncomingConnection {
                    host_id: host_id.clone(),
                    connection_id: "connection-1".into(),
                    session_id: session_id.clone(),
                    user_id: "user-1".into(),
                    membership_id: owner.clone(),
                    role: Role::Owner,
                    session_expires_at: expires,
                })
                .await
            }
            "connected" => poster.post(
                json!({ "type": "peer-connected", "peerId": peer_id,
                        "localFingerprint": local_fingerprint, "remoteFingerprint": remote_fingerprint }),
                None,
            ),
            "auth-init" => {
                let transcript = authentication_transcript(&AuthTranscript {
                    host_id: &host_id,
                    session_id: &session_id,
                    ticket: &ticket,
                    client_public_key: client_public,
                    client_nonce: &client_nonce,
                    host_nonce: None,
                    client_fingerprint: remote_fingerprint,
                    host_fingerprint: local_fingerprint,
                });
                let signed = if input["signature"] == "valid" { transcript } else { format!("{transcript}x") };
                let signature = sign_message(client_private, &signed).unwrap();
                let frame = json!({ "version": 2, "type": "auth-init", "ticket": ticket,
                                    "clientPublicKey": client_public, "clientNonce": client_nonce, "signature": signature });
                post_data("rpc", &frame.to_string());
            }
            "auth-complete" => {
                let frame = json!({ "version": 2, "type": "auth-complete", "clientNonce": client_nonce, "hostNonce": host_nonce });
                post_data("rpc", &frame.to_string());
            }
            "data" => post_data(input["channel"].as_str().unwrap(), input["data"].as_str().unwrap()),
            "disconnected" => poster.post(json!({ "type": "peer-disconnected", "peerId": peer_id }), None),
            other => panic!("unknown input {other}"),
        }
        // Wait for what the recording has, then a little longer for anything more.
        let expected = expected_counts(step);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let now = counts(&seen.lock().unwrap());
            if now.iter().zip(expected).all(|(now, expected)| *now >= expected) || tokio::time::Instant::now() > deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;

        let seen_now = std::mem::take(&mut *seen.lock().unwrap());
        for send in &seen_now.sends {
            let Some(data) = send["data"].as_str() else { continue };
            let frame: Value = serde_json::from_str(data).unwrap_or(Value::Null);
            if frame["type"] == "auth-ready" {
                host_nonce = frame["hostNonce"].as_str().unwrap().to_string();
                host_signature = frame["signature"].as_str().unwrap().to_string();
                let transcript = authentication_transcript(&AuthTranscript {
                    host_id: &host_id,
                    session_id: &session_id,
                    ticket: &ticket,
                    client_public_key: client_public,
                    client_nonce: &client_nonce,
                    host_nonce: Some(&host_nonce),
                    client_fingerprint: remote_fingerprint,
                    host_fingerprint: local_fingerprint,
                });
                assert!(verifies(&identity.public_key, &transcript, &host_signature), "{name}: the host signature");
            }
        }
        for http in &seen_now.http {
            if let Some(bearer) = http["headers"]["authorization"].as_str().and_then(|value| value.strip_prefix("Bearer ")) {
                token = bearer.to_string();
            }
        }
        let mut text = json!({
            "sends": seen_now.sends, "disconnects": seen_now.disconnects, "http": seen_now.http,
            "scopes": seen_now.scopes, "hooks": seen_now.hooks,
        })
        .to_string();
        for (value, placeholder) in [
            (host_signature.clone(), "<hostSignature>".to_string()),
            (host_nonce.clone(), "<hostNonce>".to_string()),
            (token.clone(), "<token>".to_string()),
            (host_id.clone(), "<hostId>".to_string()),
            (owner.clone(), "<owner>".to_string()),
            (format!("127.0.0.1:{port}"), "127.0.0.1:<port>".to_string()),
        ] {
            if !value.is_empty() {
                text = text.replace(&value, &placeholder);
            }
        }
        let actual: Value = serde_json::from_str(&text).unwrap();
        for key in ["sends", "disconnects", "http", "scopes", "hooks"] {
            let mut expected = step[key].clone();
            if key == "http" {
                for request in expected.as_array_mut().unwrap() {
                    let headers = request["headers"].as_object_mut().unwrap();
                    headers.remove("connection");
                    headers.remove("accept-encoding");
                }
            }
            assert_eq!(actual[key], expected, "{name}, step {number} ({input}): {key}");
        }
    }
    peer.dispose().await;
}

fn fixture() -> Arc<Value> {
    Arc::new(serde_json::from_str(include_str!("fixtures/host-peer.json")).unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signs_in_forwards_requests_and_streams_events_as_recorded() {
    run_scenario(fixture(), 0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bad_signature_is_refused_as_recorded() {
    run_scenario(fixture(), 1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_before_the_sign_in_ends_the_connection_as_recorded() {
    run_scenario(fixture(), 2).await;
}
