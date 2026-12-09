//! `team:egress.*` over the real line protocol: the core owns both ends of a browser egress data channel (a client
//! link and a host link), the test plays the WebRTC channel between them by passing each `team:egress.frame` event
//! of one channel to `team:egress.receive` of the other, a site runs on this computer, and a loopback bridge speaks
//! the handshake of the Rust browser host's `BridgeLink` (crates/browser `computer.rs`).
use codebot_bridge::server::{Registry, ServerConfig, serve};
use codebot_core::egress_endpoints::{EgressChannels, MAX_EARLY_FRAMES, register_egress};
use codebot_team::egress::{Control, Refusal, encode_control};
use codebot_team::egress_link::Connector;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

const WAIT: Duration = Duration::from_secs(15);

type Waiters = Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>;

/// A client of the core server: calls, events, and the "data channel" that relays frames between two channels.
struct Wire {
    out: mpsc::UnboundedSender<String>,
    waiters: Waiters,
    next: AtomicU64,
    events: tokio::sync::Mutex<mpsc::UnboundedReceiver<Value>>,
    relays: Arc<Mutex<HashMap<String, String>>>,
    relay_failures: Arc<AtomicU64>,
    /// The next frame number of each channel that frames were relayed to.
    next_in: Arc<Mutex<HashMap<String, u64>>>,
}

impl Wire {
    fn start(registry: Registry) -> Self {
        let (client, server_side) = tokio::io::duplex(1 << 20);
        let (sr, sw) = tokio::io::split(server_side);
        tokio::spawn(serve(BufReader::new(sr), sw, registry, ServerConfig::default(), CancellationToken::new()));
        let (cr, mut cw) = tokio::io::split(client);
        // Lines to the server go through one queue, so the reader never waits on the writer.
        let (out, mut lines_out) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            while let Some(line) = lines_out.recv().await {
                if cw.write_all(line.as_bytes()).await.is_err() {
                    return;
                }
            }
        });
        let waiters: Waiters = Arc::default();
        let relays: Arc<Mutex<HashMap<String, String>>> = Arc::default();
        let relay_failures = Arc::new(AtomicU64::new(0));
        let (events_tx, events) = mpsc::unbounded_channel();
        let next_in: Arc<Mutex<HashMap<String, u64>>> = Arc::default();
        let (reader_waiters, reader_relays, failures, relay_out, reader_next_in) =
            (waiters.clone(), relays.clone(), relay_failures.clone(), out.clone(), next_in.clone());
        tokio::spawn(async move {
            let relay_ids: Arc<Mutex<HashSet<u64>>> = Arc::default();
            let mut next_relay = 1_000_000_000u64;
            let mut lines = BufReader::new(cr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let frame: Value = serde_json::from_str(&line).unwrap();
                if let Some(id) = frame.get("id").and_then(Value::as_u64) {
                    if relay_ids.lock().unwrap().remove(&id) {
                        if frame["result"]["closed"] != json!(false) {
                            failures.fetch_add(1, Ordering::Relaxed);
                        }
                    } else if let Some(waiter) = reader_waiters.lock().unwrap().remove(&id) {
                        let _ = waiter.send(frame);
                    }
                    continue;
                }
                let event = frame["event"].as_str().unwrap_or_default().to_owned();
                let payload = frame["payload"].clone();
                let target = (event == "team:egress.frame")
                    .then(|| reader_relays.lock().unwrap().get(payload["channelId"].as_str().unwrap()).cloned())
                    .flatten();
                match target {
                    Some(target) => {
                        let seq = payload["seq"].as_u64().unwrap();
                        reader_next_in.lock().unwrap().insert(target.clone(), seq + 1);
                        let mut params = payload.clone();
                        params["channelId"] = json!(target);
                        next_relay += 1;
                        relay_ids.lock().unwrap().insert(next_relay);
                        let request = json!({ "id": next_relay, "method": "team:egress.receive", "params": params });
                        let _ = relay_out.send(format!("{request}\n"));
                    }
                    None => {
                        let _ = events_tx.send(json!({ "event": event, "payload": payload }));
                    }
                }
            }
        });
        Self {
            out,
            waiters,
            next: AtomicU64::new(1),
            events: tokio::sync::Mutex::new(events),
            relays,
            relay_failures,
            next_in,
        }
    }

    /// The whole reply frame (`result` or `error`).
    async fn call(&self, method: &str, params: Value) -> Value {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.waiters.lock().unwrap().insert(id, tx);
        self.out.send(format!("{}\n", json!({ "id": id, "method": method, "params": params }))).unwrap();
        tokio::time::timeout(WAIT, rx).await.expect("no reply in time").unwrap()
    }

    async fn result(&self, method: &str, params: Value) -> Value {
        let reply = self.call(method, params).await;
        assert!(reply.get("error").is_none(), "{method}: {reply}");
        reply["result"].clone()
    }

    /// Send a request without waiting for its answer (the server may run it before earlier ones).
    fn send(&self, method: &str, params: Value) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.out.send(format!("{}\n", json!({ "id": id, "method": method, "params": params }))).unwrap();
        id
    }

    /// The data channel between `a` and `b`: each frame event of one goes to the other.
    fn link(&self, a: &str, b: &str) {
        let mut relays = self.relays.lock().unwrap();
        relays.insert(a.into(), b.into());
        relays.insert(b.into(), a.into());
    }

    async fn next_event(&self) -> Value {
        tokio::time::timeout(WAIT, self.events.lock().await.recv()).await.expect("no event in time").unwrap()
    }

    /// The next event with this name (frames that were not relayed are skipped).
    async fn next_event_named(&self, name: &str) -> Value {
        loop {
            let event = self.next_event().await;
            if event["event"] == name {
                return event;
            }
        }
    }

    /// The number of the next frame for channel `id` (0 when no frame was relayed to it).
    fn next_seq(&self, id: &str) -> u64 {
        self.next_in.lock().unwrap().get(id).copied().unwrap_or(0)
    }

    async fn streams(&self) -> Vec<(String, u64)> {
        let status = self.result("team:egress.status", json!({})).await;
        status["channels"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c["channelId"].as_str().unwrap().to_owned(), c["streams"].as_u64().unwrap()))
            .collect()
    }
}

/// The computer side opens ports on this computer (the app's connector refuses them, see the last test) and
/// refuses `nowhere.test` as a failed lookup.
fn local_connector() -> Connector {
    Arc::new(|host: String, port: u16| {
        Box::pin(async move {
            if host == "nowhere.test" {
                return Err(Refusal::Lookup);
            }
            TcpStream::connect(("127.0.0.1", port)).await.map_err(|_| Refusal::Connect)
        })
    })
}

fn wire_with(connector: Connector) -> Wire {
    let mut registry = Registry::with_builtin();
    register_egress(&mut registry, EgressChannels::with_connector(connector));
    Wire::start(registry)
}

async fn echo_site() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (mut reader, mut writer) = socket.split();
                let _ = tokio::io::copy(&mut reader, &mut writer).await;
            });
        }
    });
    port
}

type Bridged = Arc<Mutex<HashMap<String, oneshot::Sender<TcpStream>>>>;

/// The loopback bridge of `BridgeLink`: reads `<token> <requestId>\n` byte by byte, then hands the socket over.
async fn bridge(token: &'static str) -> (String, Bridged) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
    let waiters: Bridged = Arc::default();
    let shared = waiters.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let shared = shared.clone();
            tokio::spawn(async move {
                let mut line = Vec::new();
                let mut byte = [0u8; 1];
                loop {
                    if socket.read_exact(&mut byte).await.is_err() || line.len() > 128 {
                        return;
                    }
                    if byte[0] == b'\n' {
                        break;
                    }
                    line.push(byte[0]);
                }
                let text = String::from_utf8_lossy(&line).to_string();
                let mut parts = text.split(' ');
                let (Some(given), Some(id), None) = (parts.next(), parts.next(), parts.next()) else { return };
                if given != token {
                    return;
                }
                if let Some(waiter) = shared.lock().unwrap().remove(id) {
                    let _ = waiter.send(socket);
                }
            });
        }
    });
    (address, waiters)
}

fn expect_stream(waiters: &Bridged, request_id: &str) -> oneshot::Receiver<TcpStream> {
    let (tx, rx) = oneshot::channel();
    waiters.lock().unwrap().insert(request_id.to_owned(), tx);
    rx
}

fn open(request_id: &str, member: &str, host: &str, port: u16, bridge: &str) -> Value {
    json!({ "requestId": request_id, "memberId": member, "host": host, "port": port, "bridge": bridge, "token": "token-1" })
}

async fn eventually(check: impl AsyncFn() -> bool) {
    tokio::time::timeout(WAIT, async {
        while !check().await {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the condition did not come true");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_bytes_reach_the_site_and_come_back_through_core_owned_links() {
    let wire = wire_with(local_connector());
    let site = echo_site().await;
    let (address, waiters) = bridge("token-1").await;
    assert_eq!(wire.result("team:egress.attach", json!({ "channelId": "c1", "role": "client", "memberId": "m1" })).await, json!({ "attached": true }));
    assert_eq!(wire.result("team:egress.attach", json!({ "channelId": "h1", "role": "host" })).await, json!({ "attached": true }));
    wire.link("c1", "h1");

    // The open names the member only: the newest client channel of that member takes it (`BrowserEgressHost.exit`).
    let arrived = expect_stream(&waiters, "e1");
    assert_eq!(wire.result("team:egress.open", open("e1", "m1", "127.0.0.1", site, &address)).await, json!({ "opened": true }));
    let mut stream = tokio::time::timeout(WAIT, arrived).await.unwrap().unwrap();
    assert_eq!(wire.streams().await, [("c1".to_owned(), 1), ("h1".to_owned(), 1)]);

    stream.write_all(b"hello").await.unwrap();
    let mut hello = [0u8; 5];
    tokio::time::timeout(WAIT, stream.read_exact(&mut hello)).await.unwrap().unwrap();
    assert_eq!(&hello, b"hello");

    // Four times the 256 KiB window, written while it is read: both links wait for credit, every frame crosses the
    // line protocol (data as base64) and runs side by side on the server, so the frame numbers keep the order.
    let big: Vec<u8> = (0..(1024 * 1024 + 7)).map(|i| (i * 31 % 251) as u8).collect();
    let (mut reader, mut writer) = stream.into_split();
    let sent = big.clone();
    let writing = tokio::spawn(async move {
        writer.write_all(&sent).await.unwrap();
        writer
    });
    let mut back = vec![0u8; big.len()];
    tokio::time::timeout(WAIT, reader.read_exact(&mut back)).await.unwrap().unwrap();
    assert!(back == big, "the echoed bytes differ");
    let writer = writing.await.unwrap();

    // The browser closes its connection: both links drop the stream.
    drop(writer);
    drop(reader);
    eventually(async || wire.streams().await == [("c1".to_owned(), 0), ("h1".to_owned(), 0)]).await;
    assert_eq!(wire.relay_failures.load(Ordering::Relaxed), 0);

    // The data channel closes: no more opens for the member.
    assert_eq!(wire.result("team:egress.close", json!({ "channelId": "c1" })).await, json!({ "closed": true }));
    assert_eq!(wire.result("team:egress.close", json!({ "channelId": "h1" })).await, json!({ "closed": true }));
    assert_eq!(wire.result("team:egress.close", json!({ "channelId": "h1" })).await, json!({ "closed": false }));
    assert_eq!(wire.result("team:egress.open", open("e2", "m1", "127.0.0.1", site, &address)).await, json!({ "refused": "closed" }));
    assert!(wire.streams().await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusals_bad_requests_and_a_broken_peer() {
    let wire = wire_with(local_connector());
    let site = echo_site().await;
    let (address, _waiters) = bridge("token-1").await;
    wire.result("team:egress.attach", json!({ "channelId": "c1", "role": "client", "memberId": "m1" })).await;
    wire.result("team:egress.attach", json!({ "channelId": "h1", "role": "host" })).await;
    wire.link("c1", "h1");

    // Each reason the browser host gets in `egressRefuse`.
    let refused = async |params: Value| wire.result("team:egress.open", params).await["refused"].clone();
    assert_eq!(refused(open("a", "nobody", "127.0.0.1", site, &address)).await, "closed");
    assert_eq!(refused(open("b", "m1", "nowhere.test", site, &address)).await, "lookup");
    assert_eq!(refused(open("c", "m1", "bad host", site, &address)).await, "address");
    assert_eq!(refused(open("d", "m1", "127.0.0.1", site, &format!("10.0.0.1:{site}"))).await, "connect");
    let gone = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let gone_port = gone.local_addr().unwrap().port();
    drop(gone);
    assert_eq!(refused(open("e", "m1", "127.0.0.1", site, &format!("127.0.0.1:{gone_port}"))).await, "connect");
    // A host channel never opens; a named client channel does.
    let mut named = open("f", "m1", "nowhere.test", site, &address);
    named["channelId"] = json!("h1");
    assert_eq!(refused(named.clone()).await, "closed");
    named["channelId"] = json!("c1");
    assert_eq!(refused(named).await, "lookup");

    // Bad requests are refused before anything happens.
    let code = async |method: &str, params: Value| wire.call(method, params).await["error"]["code"].clone();
    let invalid = json!(codebot_bridge::protocol::code::INVALID_PARAMS);
    assert_eq!(code("team:egress.attach", json!({ "channelId": "c1", "role": "client" })).await, invalid);
    assert_eq!(code("team:egress.attach", json!({ "channelId": "x", "role": "peer" })).await, invalid);
    assert_eq!(code("team:egress.attach", json!({ "channelId": "x", "role": "client", "memberId": 3 })).await, invalid);
    assert_eq!(code("team:egress.open", json!({ "requestId": "g", "memberId": "m1" })).await, invalid);
    assert_eq!(code("team:egress.receive", json!({ "channelId": "c1", "text": "{}" })).await, invalid);
    assert_eq!(code("team:egress.receive", json!({ "channelId": "c1", "seq": 0, "data": "%" })).await, invalid);
    assert_eq!(code("team:egress.close", json!({})).await, invalid);
    // A frame for a channel that is not attached: closed.
    assert_eq!(
        wire.result("team:egress.receive", json!({ "channelId": "zz", "seq": 0, "text": "{}" })).await,
        json!({ "closed": true })
    );

    // A peer that breaks the protocol (an `open` sent to the browser side) fails the link: the caller hears it and
    // closes the data channel. The links are quiet first (the last refused stream is gone on both sides), then the
    // test takes the channel's place and sends the frame with the next number of `c1`.
    eventually(async || wire.streams().await == [("c1".to_owned(), 0), ("h1".to_owned(), 0)]).await;
    wire.relays.lock().unwrap().clear();
    let status = wire.result("team:egress.status", json!({})).await;
    let c1 = status["channels"].as_array().unwrap().iter().find(|c| c["channelId"] == "c1").unwrap().clone();
    assert_eq!(c1["role"], "client");
    assert_eq!(c1["memberId"], "m1");
    let next_seq = wire.next_seq("c1");
    let violation = encode_control(&Control::Open { stream_id: 1, host: "example.com".into(), port: 443 });
    assert_eq!(
        wire.result("team:egress.receive", json!({ "channelId": "c1", "seq": next_seq, "text": violation })).await,
        json!({ "closed": true })
    );
    let closed = wire.next_event_named("team:egress.closed").await;
    assert_eq!(closed, json!({ "event": "team:egress.closed", "payload": { "channelId": "c1", "reason": "failed" } }));
    assert_eq!(wire.streams().await, [("h1".to_owned(), 0)]);
    // The id is free again.
    assert_eq!(wire.result("team:egress.attach", json!({ "channelId": "c1", "role": "client" })).await, json!({ "attached": true }));
}

#[tokio::test(flavor = "current_thread")]
async fn frames_that_arrive_out_of_order_wait_for_the_earlier_ones() {
    // The computer side writes down the sites it is asked for, in order, and refuses them.
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let record = asked.clone();
    let connector: Connector = Arc::new(move |host: String, _port: u16| {
        record.lock().unwrap().push(host);
        Box::pin(async { Err(Refusal::Connect) })
    });
    let wire = wire_with(connector);
    wire.result("team:egress.attach", json!({ "channelId": "h1", "role": "host" })).await;
    // Frames 2, 1, 0 are sent in that order. On this one-thread runtime the server runs the requests in the order
    // they came, so without the numbers the sites would be asked for as c, b, a.
    let ids: Vec<u64> = [(2, 3, "c.test"), (1, 2, "b.test"), (0, 1, "a.test")]
        .iter()
        .map(|(seq, stream, host)| {
            let text = encode_control(&Control::Open { stream_id: *stream, host: (*host).into(), port: 443 });
            wire.send("team:egress.receive", json!({ "channelId": "h1", "seq": seq, "text": text }))
        })
        .collect();
    assert_eq!(ids.len(), 3);
    let done = asked.clone();
    eventually(async || done.lock().unwrap().len() == 3).await;
    assert_eq!(*asked.lock().unwrap(), ["a.test", "b.test", "c.test"]);
    // Each refusal went back to the peer as a frame, numbered from 0.
    let mut refused = Vec::new();
    for _ in 0..3 {
        let event = wire.next_event_named("team:egress.frame").await;
        refused.push((event["payload"]["seq"].as_u64().unwrap(), event["payload"]["text"].as_str().unwrap().to_owned()));
    }
    let seqs: Vec<u64> = refused.iter().map(|(seq, _)| *seq).collect();
    assert_eq!(seqs, [0, 1, 2]);
    for (_, text) in &refused {
        let control = codebot_team::egress::decode_control(text).unwrap();
        assert!(matches!(control, Control::Refused { reason: Refusal::Connect, .. }), "{text}");
    }

    // A gap larger than the server can have in flight means a lost frame: the link fails.
    let credit = encode_control(&Control::Credit { stream_id: 999, bytes: 1 });
    for seq in 4..(4 + MAX_EARLY_FRAMES as u64) {
        let early = wire.result("team:egress.receive", json!({ "channelId": "h1", "seq": seq, "text": credit })).await;
        assert_eq!(early, json!({ "closed": false }));
    }
    let over = 4 + MAX_EARLY_FRAMES as u64;
    assert_eq!(
        wire.result("team:egress.receive", json!({ "channelId": "h1", "seq": over, "text": credit })).await,
        json!({ "closed": true })
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_app_connector_never_opens_this_computer() {
    // The registry the sidecar and the shell use (`Services::register_with`): its host side has the public connector.
    let services = codebot_core::Services::register_with(codebot_core::ServicesConfig::with_shared_folders(vec![]));
    let wire = Wire::start(services.registry);
    let site = echo_site().await;
    wire.result("team:egress.attach", json!({ "channelId": "h1", "role": "host" })).await;
    let text = encode_control(&Control::Open { stream_id: 1, host: "127.0.0.1".into(), port: site });
    assert_eq!(wire.result("team:egress.receive", json!({ "channelId": "h1", "seq": 0, "text": text })).await, json!({ "closed": false }));
    let event = wire.next_event_named("team:egress.frame").await;
    assert_eq!(event["payload"]["seq"], 0);
    let control = codebot_team::egress::decode_control(event["payload"]["text"].as_str().unwrap()).unwrap();
    assert_eq!(control, Control::Refused { stream_id: 1, reason: Refusal::Address });
    services.background.shutdown().await;
    assert!(wire.streams().await.is_empty(), "shutdown closes every channel");
}
