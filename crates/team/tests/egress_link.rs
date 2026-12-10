//! The egress mux with sockets (src/egress_link.rs): a browser-side link and a computer-side link wired back to back
//! (as over the WebRTC data channel), a site on this computer, and a loopback bridge that speaks the handshake of
//! the Rust browser host's `BridgeLink` (crates/browser `computer.rs`).
use codebot_team::egress::{Frame, Refusal, Role};
use codebot_team::egress_link::{BridgeRefusal, Connector, EgressLink, EgressOpen, bridge_port};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};

const WAIT: Duration = Duration::from_secs(10);

/// Frames of one link go to the other, in order.
fn wire(from: mpsc::UnboundedReceiver<Frame>, to: Arc<EgressLink>) {
    let mut from = from;
    tokio::spawn(async move {
        while let Some(frame) = from.recv().await {
            to.receive(&frame);
        }
        to.close();
    });
}

/// A site that sends back what it gets.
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

type Waiters = Arc<Mutex<HashMap<String, oneshot::Sender<TcpStream>>>>;

/// The loopback bridge of `BridgeLink`: reads `<token> <requestId>\n` byte by byte, then hands the socket over.
async fn bridge(token: &'static str) -> (String, Waiters) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
    let waiters: Waiters = Arc::default();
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

fn expect_stream(waiters: &Waiters, request_id: &str) -> oneshot::Receiver<TcpStream> {
    let (tx, rx) = oneshot::channel();
    waiters.lock().unwrap().insert(request_id.to_owned(), tx);
    rx
}

/// The computer side opens 127.0.0.1 ports and refuses `nowhere.test` as a failed lookup.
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

/// A browser-side link wired to a serving computer-side link.
fn linked() -> (Arc<EgressLink>, Arc<EgressLink>) {
    let (browser, browser_out) = EgressLink::new(Role::Client);
    let (computer, computer_out) = EgressLink::new(Role::Host);
    wire(browser_out, computer.clone());
    wire(computer_out, browser.clone());
    tokio::spawn(computer.clone().serve(local_connector()));
    (browser, computer)
}

fn open(request_id: &str, host: &str, port: u16, bridge: &str, token: &str) -> EgressOpen {
    EgressOpen {
        request_id: request_id.into(),
        member_id: "member-1".into(),
        host: host.into(),
        port,
        bridge: bridge.into(),
        token: token.into(),
    }
}

async fn eventually(check: impl Fn() -> bool) {
    tokio::time::timeout(WAIT, async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the condition did not come true");
}

#[test]
fn events_and_bridge_addresses_are_read_strictly() {
    let event = json!({ "requestId": "e1", "memberId": "m", "host": "example.com", "port": 443, "bridge": "127.0.0.1:4100", "token": "t" });
    assert_eq!(
        EgressOpen::from_event(&event),
        Some(open("e1", "example.com", 443, "127.0.0.1:4100", "t")).map(|mut o| {
            o.member_id = "m".into();
            o
        })
    );
    for broken in [
        json!({}),
        json!({ "requestId": "", "memberId": "m", "host": "h", "port": 1, "bridge": "b", "token": "t" }),
        json!({ "requestId": "e", "memberId": "m", "host": "h", "port": 70000, "bridge": "b", "token": "t" }),
    ] {
        assert_eq!(EgressOpen::from_event(&broken), None, "{broken}");
    }
    assert_eq!(bridge_port("127.0.0.1:4100"), Some(4100));
    for bad in
        ["10.0.0.1:4100", "localhost:4100", "127.0.0.1:0", "127.0.0.1:70000", "127.0.0.1:", "127.0.0.1:+80", "[::1]:80"]
    {
        assert_eq!(bridge_port(bad), None, "{bad}");
    }
    assert_eq!(
        [
            BridgeRefusal::Address,
            BridgeRefusal::Lookup,
            BridgeRefusal::Connect,
            BridgeRefusal::Streams,
            BridgeRefusal::Closed
        ]
        .map(BridgeRefusal::as_str),
        ["address", "lookup", "connect", "streams", "closed"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_browser_bytes_reach_the_site_and_come_back_through_the_credit_windows() {
    let site = echo_site().await;
    let (address, waiters) = bridge("token-1").await;
    let (browser, computer) = linked();
    let arrived = expect_stream(&waiters, "e1");
    browser.open_to_bridge(&open("e1", "127.0.0.1", site, &address, "token-1")).await.unwrap();
    let mut stream = tokio::time::timeout(WAIT, arrived).await.unwrap().unwrap();
    assert_eq!((browser.stream_count(), computer.stream_count()), (1, 1));

    stream.write_all(b"hello").await.unwrap();
    let mut hello = [0u8; 5];
    tokio::time::timeout(WAIT, stream.read_exact(&mut hello)).await.unwrap().unwrap();
    assert_eq!(&hello, b"hello");

    // Four times the 256 KiB window, written while it is read: both sides must wait for credit.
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
    eventually(|| browser.stream_count() == 0 && computer.stream_count() == 0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_site_closing_ends_the_bridge_connection() {
    // A site that answers once and closes.
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let site = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        socket.write_all(b"bye").await.unwrap();
    });
    let (address, waiters) = bridge("token-1").await;
    let (browser, computer) = linked();
    let arrived = expect_stream(&waiters, "e2");
    browser.open_to_bridge(&open("e2", "127.0.0.1", site, &address, "token-1")).await.unwrap();
    let mut stream = tokio::time::timeout(WAIT, arrived).await.unwrap().unwrap();
    let mut all = Vec::new();
    tokio::time::timeout(WAIT, stream.read_to_end(&mut all)).await.unwrap().unwrap();
    assert_eq!(all, b"bye");
    eventually(|| browser.stream_count() == 0 && computer.stream_count() == 0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_that_does_not_work_gives_the_reason_for_egress_refuse() {
    let site = echo_site().await;
    let (address, _waiters) = bridge("token-1").await;
    let (browser, computer) = linked();
    let refused = |request: &str, host: &str, port: u16, bridge: &str| {
        let browser = browser.clone();
        let open = open(request, host, port, bridge, "token-1");
        async move { browser.open_to_bridge(&open).await }
    };
    assert_eq!(refused("a", "nowhere.test", site, &address).await, Err(BridgeRefusal::Lookup));
    assert_eq!(refused("b", "bad host", site, &address).await, Err(BridgeRefusal::Address));
    assert_eq!(refused("c", "127.0.0.1", site, &format!("10.0.0.1:{site}")).await, Err(BridgeRefusal::Connect));
    // Nothing listens on the bridge port: the opened stream ends on both sides.
    let gone = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let gone_port = gone.local_addr().unwrap().port();
    drop(gone);
    assert_eq!(refused("d", "127.0.0.1", site, &format!("127.0.0.1:{gone_port}")).await, Err(BridgeRefusal::Connect));
    eventually(|| browser.stream_count() == 0 && computer.stream_count() == 0).await;
    // The data channel closes: no more opens.
    browser.close();
    assert!(browser.closed());
    assert_eq!(refused("e", "127.0.0.1", site, &address).await, Err(BridgeRefusal::Closed));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unanswered_open_times_out_and_a_closing_channel_ends_a_waiting_open() {
    let (address, _waiters) = bridge("token-1").await;
    // A peer that never answers: the frames go nowhere, but the receiver stays.
    let (browser, browser_out) = EgressLink::new(Role::Client);
    let silent = open("t1", "127.0.0.1", 80, &address, "token-1");
    let started = std::time::Instant::now();
    assert_eq!(browser.open_to_bridge_with(&silent, Duration::from_millis(50)).await, Err(BridgeRefusal::Connect));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(browser.stream_count(), 0);

    let waiting = {
        let browser = browser.clone();
        let open = open("t2", "127.0.0.1", 80, &address, "token-1");
        tokio::spawn(async move { browser.open_to_bridge(&open).await })
    };
    eventually(|| browser.stream_count() == 1).await;
    browser.close();
    assert_eq!(tokio::time::timeout(WAIT, waiting).await.unwrap().unwrap(), Err(BridgeRefusal::Closed));
    drop(browser_out);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_channel_that_cannot_send_fails_the_link() {
    let (address, _waiters) = bridge("token-1").await;
    let (browser, browser_out) = EgressLink::new(Role::Client);
    drop(browser_out);
    let result = browser.open_to_bridge(&open("f1", "127.0.0.1", 80, &address, "token-1")).await;
    assert_eq!(result, Err(BridgeRefusal::Closed));
    assert!(browser.closed());
}

/// A peer that answers an open with `close` (not `refused`): the open fails as closed and its stream place is freed,
/// so such answers cannot use up the 256 streams of the channel.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_answered_with_close_frees_its_stream() {
    use codebot_team::egress::{Control, decode_control, encode_control};
    let (address, _waiters) = bridge("token-1").await;
    let (browser, mut browser_out) = EgressLink::new(Role::Client);
    for round in 0..3 {
        let waiting = {
            let browser = browser.clone();
            let open = open(&format!("c{round}"), "127.0.0.1", 80, &address, "token-1");
            tokio::spawn(async move { browser.open_to_bridge(&open).await })
        };
        let Some(Frame::Control(text)) = tokio::time::timeout(WAIT, browser_out.recv()).await.unwrap() else {
            panic!("the open frame")
        };
        let id = decode_control(&text).unwrap().stream_id();
        browser.receive(&Frame::Control(encode_control(&Control::Close { stream_id: id })));
        assert_eq!(tokio::time::timeout(WAIT, waiting).await.unwrap().unwrap(), Err(BridgeRefusal::Closed));
        assert_eq!(browser.stream_count(), 0, "round {round}");
    }
    assert!(!browser.closed());
}
