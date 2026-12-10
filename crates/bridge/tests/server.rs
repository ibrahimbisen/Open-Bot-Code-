use codebot_bridge::conformance::{load_dir, replay_through_server};
use codebot_bridge::server::{EventSink, ExitReason, Registry, ServerConfig, serve};
use codebot_bridge::stub::stub_registry;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/conformance/fixtures")
}

#[tokio::test]
async fn fixtures_replay_through_the_server() {
    let fixtures = load_dir(&fixtures_dir()).expect("fixtures load");
    assert!(fixtures.len() >= 20, "expected at least 20 fixtures, got {}", fixtures.len());
    let problems = replay_through_server(stub_registry(fixtures), &load_dir(&fixtures_dir()).unwrap()).await;
    assert!(problems.is_empty(), "{problems:#?}");
}

/// Real endpoint payloads and results must parse into the generated types.
#[test]
fn fixtures_match_generated_types() {
    use codebot_contracts::generated::check_endpoint_json;
    let mut checked = 0;
    for fixture in load_dir(&fixtures_dir()).unwrap() {
        let is_ok = matches!(fixture.outcome, codebot_bridge::conformance::Outcome::Result { .. });
        if !is_ok {
            continue;
        }
        if let Some(result) = check_endpoint_json(&fixture.method, false, &fixture.params) {
            result.unwrap_or_else(|e| panic!("{} params: {e}", fixture.name));
            checked += 1;
        }
        if let codebot_bridge::conformance::Outcome::Result { result } = &fixture.outcome
            && let Some(r) = check_endpoint_json(&fixture.method, true, result)
        {
            r.unwrap_or_else(|e| panic!("{} result: {e}", fixture.name));
            checked += 1;
        }
    }
    assert!(checked >= 10, "only {checked} checks ran");
}

struct Harness {
    write: tokio::io::WriteHalf<tokio::io::DuplexStream>,
    lines: tokio::io::Lines<BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>>,
    server: tokio::task::JoinHandle<codebot_bridge::server::ExitReason>,
}

async fn start(registry: Registry, config: ServerConfig) -> Harness {
    let (client, server_side) = tokio::io::duplex(1 << 16);
    let (sr, sw) = tokio::io::split(server_side);
    let server = tokio::spawn(serve(BufReader::new(sr), sw, registry, config, CancellationToken::new()));
    let (cr, write) = tokio::io::split(client);
    let mut lines = BufReader::new(cr).lines();
    let ready: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(ready["event"], "$/ready");
    Harness { write, lines, server }
}

impl Harness {
    async fn send(&mut self, v: Value) {
        self.write.write_all(format!("{v}\n").as_bytes()).await.unwrap();
    }
    async fn recv(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(5), self.lines.next_line()).await.expect("timeout").unwrap().expect("closed");
        serde_json::from_str(&line).unwrap()
    }
}

#[tokio::test]
async fn ping_echo_unknown_and_bad_frames() {
    let mut h = start(Registry::with_builtin(), ServerConfig::default()).await;
    h.send(json!({"id":1,"method":"ping"})).await;
    let r = h.recv().await;
    assert_eq!(r["id"], 1);
    assert_eq!(r["result"]["pong"], true);
    h.send(json!({"id":2,"method":"echo","params":{"a":[1,2]}})).await;
    assert_eq!(h.recv().await["result"], json!({"a":[1,2]}));
    h.send(json!({"id":3,"method":"nope"})).await;
    assert_eq!(h.recv().await["error"]["code"], -32601);
    h.write.write_all(b"{broken\n").await.unwrap();
    let r = h.recv().await;
    assert_eq!(r["error"]["code"], -32700);
    assert_eq!(r["id"], Value::Null);
    h.send(json!({"id":4,"method":"shutdown"})).await;
    assert_eq!(h.recv().await["result"]["ok"], true);
    assert_eq!(h.server.await.unwrap(), codebot_bridge::server::ExitReason::Requested);
}

#[tokio::test]
async fn cancel_ends_a_running_request() {
    let mut h = start(Registry::with_builtin(), ServerConfig::default()).await;
    h.send(json!({"id":1,"method":"debug.sleep","params":{"ms":60000}})).await;
    h.send(json!({"method":"$/cancel","params":{"id":1}})).await;
    let r = h.recv().await;
    assert_eq!(r["id"], 1);
    assert_eq!(r["error"]["code"], -32800);
}

#[tokio::test]
async fn a_panicking_endpoint_gets_an_error_and_the_server_lives() {
    let mut h = start(Registry::with_builtin(), ServerConfig::default()).await;
    h.send(json!({"id":1,"method":"debug.panic"})).await;
    assert_eq!(h.recv().await["error"]["code"], -32603);
    h.send(json!({"id":2,"method":"ping"})).await;
    assert_eq!(h.recv().await["result"]["pong"], true);
}

#[tokio::test]
async fn too_many_requests_get_busy() {
    let config = ServerConfig { max_inflight: 1, ..ServerConfig::default() };
    let mut h = start(Registry::with_builtin(), config).await;
    h.send(json!({"id":1,"method":"debug.sleep","params":{"ms":60000}})).await;
    h.send(json!({"id":2,"method":"ping"})).await;
    let r = h.recv().await;
    assert_eq!(r["id"], 2);
    assert_eq!(r["error"]["code"], -32001);
}

#[tokio::test]
async fn oversized_frames_are_rejected_and_the_stream_continues() {
    let config = ServerConfig { max_frame_bytes: 64, ..ServerConfig::default() };
    let mut h = start(Registry::with_builtin(), config).await;
    let big = format!("{{\"id\":1,\"method\":\"echo\",\"params\":\"{}\"}}\n", "x".repeat(500));
    h.write.write_all(big.as_bytes()).await.unwrap();
    let r = h.recv().await;
    assert_eq!(r["error"]["code"], -32002);
    // The id is read from the first bytes, so the TS request is settled now (not at its time limit).
    assert_eq!(r["id"], 1);
    let big = format!("{{\"method\":\"echo\",\"params\":\"{}\"}}\n", "x".repeat(500));
    h.write.write_all(big.as_bytes()).await.unwrap();
    assert_eq!(h.recv().await["id"], Value::Null);
    h.send(json!({"id":2,"method":"ping"})).await;
    assert_eq!(h.recv().await["id"], 2);
}

/// What V8 writes for a string cut inside an emoji (`"🎉".slice(0, 1)`): the frame is read with U+FFFD (QA-RT bug #6),
/// and a frame that is still not JSON or has a wrong shape is answered with its id.
#[tokio::test]
async fn lone_surrogates_and_bad_frames_keep_their_id() {
    let mut h = start(Registry::with_builtin(), ServerConfig::default()).await;
    h.write.write_all(b"{\"id\":1,\"method\":\"echo\",\"params\":{\"text\":\"Plan \\ud83c\",\"\\udc00\":\"\\ud83c\\udf89\"}}\n").await.unwrap();
    let r = h.recv().await;
    assert_eq!(r["id"], 1, "{r}");
    assert_eq!(r["result"], json!({"text": "Plan \u{FFFD}", "\u{FFFD}": "🎉"}));
    h.write.write_all(b"{\"id\":2,\"method\":\"echo\",\"params\":{\"text\":\n").await.unwrap();
    let r = h.recv().await;
    assert_eq!((r["id"].clone(), r["error"]["code"].clone()), (json!(2), json!(-32700)), "{r}");
    h.send(json!({"id":3,"method":7})).await;
    let r = h.recv().await;
    assert_eq!((r["id"].clone(), r["error"]["code"].clone()), (json!(3), json!(-32600)), "{r}");
    h.send(json!({"id":4,"method":"ping"})).await;
    assert_eq!(h.recv().await["result"]["pong"], true);
}

#[tokio::test]
async fn events_arrive_before_the_reply() {
    let mut h = start(Registry::with_builtin(), ServerConfig::default()).await;
    h.send(json!({"id":1,"method":"debug.emit","params":{"count":3,"channel":"t:e"}})).await;
    for i in 0..3 {
        let e = h.recv().await;
        assert_eq!(e["event"], "t:e");
        assert_eq!(e["payload"]["index"], i);
    }
    assert_eq!(h.recv().await["result"]["emitted"], 3);
}

#[tokio::test]
async fn input_close_stops_the_server() {
    let mut h = start(Registry::with_builtin(), ServerConfig::default()).await;
    h.write.shutdown().await.unwrap();
    assert_eq!(h.server.await.unwrap(), codebot_bridge::server::ExitReason::InputClosed);
}

/// A registry whose `t.keep` emits one event, keeps the call's event sink in `kept` and answers.
fn keeping_registry(kept: &Arc<Mutex<Option<EventSink>>>) -> Registry {
    let mut registry = Registry::with_builtin();
    let kept = Arc::clone(kept);
    registry.register("t.keep", move |call| {
        let kept = Arc::clone(&kept);
        async move {
            call.events.emit("t:kept", json!({ "n": 1 })).await;
            *kept.lock().unwrap() = Some(call.events);
            Ok(json!({ "kept": true }))
        }
    });
    registry
}

/// QA-E2E (4): services keep the event sink of a call (the runtime link, messaging, WhatsApp). `shutdown` must not
/// wait for them: the queued lines are written, the output ends, and the kept sink is refused from then on. The grace
/// is 30 s, so the old wait for every sender would fail the 5 s limit.
#[tokio::test]
async fn shutdown_does_not_wait_for_a_kept_event_sink() {
    let kept: Arc<Mutex<Option<EventSink>>> = Arc::default();
    let config = ServerConfig { shutdown_grace: Duration::from_secs(30), ..ServerConfig::default() };
    let mut h = start(keeping_registry(&kept), config).await;
    h.send(json!({"id":1,"method":"t.keep"})).await;
    assert_eq!(h.recv().await["event"], "t:kept");
    assert_eq!(h.recv().await["result"]["kept"], true);
    let sink = kept.lock().unwrap().clone().expect("the endpoint kept its sink");
    assert!(sink.emit("t:kept", json!({ "n": 2 })).await, "the kept sink works while the server runs");
    assert_eq!(h.recv().await["payload"]["n"], 2);

    h.send(json!({"id":2,"method":"shutdown"})).await;
    assert_eq!(h.recv().await["result"]["ok"], true);
    let reason = tokio::time::timeout(Duration::from_secs(5), h.server).await.expect("serve waited for the kept sink");
    assert_eq!(reason.unwrap(), ExitReason::Requested);
    assert!(!sink.emit("t:late", json!({})).await, "the kept sink is refused after the shutdown");
    let end = tokio::time::timeout(Duration::from_secs(5), h.lines.next_line()).await.expect("the output stays open");
    let end = end.unwrap();
    assert!(end.is_none(), "nothing follows the reply: {end:?}");
}

/// A service that sends events all the time (a running turn) when the input closes: the server ends, every line it
/// wrote is whole, and the service's next `emit` returns false, so its loop ends.
#[tokio::test]
async fn a_service_that_streams_events_stops_with_the_server() {
    let kept: Arc<Mutex<Option<EventSink>>> = Arc::default();
    let config = ServerConfig { shutdown_grace: Duration::from_secs(30), ..ServerConfig::default() };
    let mut h = start(keeping_registry(&kept), config).await;
    h.send(json!({"id":1,"method":"t.keep"})).await;
    assert_eq!(h.recv().await["event"], "t:kept");
    assert_eq!(h.recv().await["result"]["kept"], true);
    let sink = kept.lock().unwrap().clone().expect("the endpoint kept its sink");
    let streamer = tokio::spawn(async move {
        let mut sent = 0_u64;
        while sink.emit("t:stream", json!({ "n": sent })).await {
            sent += 1;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        sent
    });
    for _ in 0..5 {
        assert_eq!(h.recv().await["event"], "t:stream");
    }

    h.write.shutdown().await.unwrap();
    let reason = tokio::time::timeout(Duration::from_secs(5), h.server).await.expect("serve waited for the stream");
    assert_eq!(reason.unwrap(), ExitReason::InputClosed);
    let sent = tokio::time::timeout(Duration::from_secs(5), streamer).await.expect("the stream did not stop").unwrap();
    let mut read = 5;
    while let Some(line) = tokio::time::timeout(Duration::from_secs(5), h.lines.next_line()).await.unwrap().unwrap() {
        let value: Value = serde_json::from_str(&line).expect("a whole JSON line");
        assert_eq!(value["payload"]["n"], read, "{value}");
        read += 1;
    }
    assert_eq!(read, sent, "every event that `emit` accepted was written");
}
