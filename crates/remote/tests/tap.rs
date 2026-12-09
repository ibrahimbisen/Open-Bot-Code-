//! The action tap against transcripts recorded from the real TS `CuaDriverActionTap` (tests/golden/record-tap.mjs): the bytes
//! that reach the driver, the bytes that reach the client, and the last action / pointer after every step must be equal.
//! Then the socket glue against a fake driver (a test-owned Unix socket; the real driver is never started).

use codebot_remote::tap::{ActionTap, Compactor, Connection, TapEvent, TapShared};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

struct FakeJpeg;
impl Compactor for FakeJpeg {
    fn compact(&self, png: &[u8]) -> Option<Vec<u8>> {
        Some(format!("JPEG{}", png.len()).into_bytes())
    }
}

fn expand(text: &str) -> String {
    use base64::Engine;
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{rep:") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 6..];
        let end = after.find("}}").expect("token end");
        let (unit, count) = after[..end].split_once(':').expect("unit:count");
        let unit = String::from_utf8(base64::engine::general_purpose::STANDARD.decode(unit).unwrap()).unwrap();
        out.push_str(&unit.repeat(count.parse().unwrap()));
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

fn step_bytes(step: &Value) -> Vec<u8> {
    use base64::Engine;
    match step.get("gen").and_then(Value::as_str) {
        Some("big") => format!("{{\"method\":\"call\",\"name\":\"click\",\"args\":{{\"pad\":\"{}", "x".repeat(1_100_000)).into_bytes(),
        Some("png-answer") => format!(
            "{{\"ok\":true,\"result\":{{\"content\":[{{\"type\":\"image\",\"mimeType\":\"image/png\",\"data\":\"{}\"}},{{\"type\":\"image\",\"mimeType\":\"image/png\",\"data\":\"QUJD\"}},{{\"type\":\"text\",\"text\":\"shot\"}}],\"structuredContent\":{{\"w\":1}}}}}}\n",
            "A".repeat(262_148)
        )
        .into_bytes(),
        Some(other) => panic!("unknown generator {other}"),
        None => match step.get("b64").and_then(Value::as_str) {
            Some(b64) => base64::engine::general_purpose::STANDARD.decode(b64).unwrap(),
            None => expand(step["data"].as_str().expect("data")).into_bytes(),
        },
    }
}

fn check_summary(name: &str, which: &str, got: &[u8], want: &Value) {
    let text = String::from_utf8_lossy(got).into_owned();
    if let Some(expected) = want.get("text").and_then(Value::as_str) {
        assert_eq!(text, expected, "{name}: {which}");
    } else {
        assert_eq!(got.len() as u64, want["length"].as_u64().unwrap(), "{name}: {which} length");
        let digest: String = Sha256::digest(got).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(digest, want["sha256"].as_str().unwrap(), "{name}: {which} sha256");
        assert!(text.starts_with(want["head"].as_str().unwrap()), "{name}: {which} head");
    }
}

#[test]
fn transcripts_match_the_recorded_ts_tap() {
    let golden: Value = serde_json::from_str(include_str!("golden/golden-tap.json")).unwrap();
    let scenarios = golden["scenarios"].as_array().unwrap();
    assert!(scenarios.len() >= 13);
    for scenario in scenarios {
        let name = scenario["name"].as_str().unwrap();
        let clock = Arc::new(AtomicU64::new(1000));
        let now = clock.clone();
        let compactor: Option<Arc<dyn Compactor>> = (scenario["compact"] == Value::Bool(true)).then(|| Arc::new(FakeJpeg) as Arc<dyn Compactor>);
        let shared = TapShared::new(scenario["foreground"] == Value::Bool(true), compactor, Arc::new(move || now.load(Ordering::SeqCst) as f64));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        shared.set_events(Some(tx));
        let mut connection = Connection::new(shared.clone());
        let (mut upstream, mut client) = (Vec::new(), Vec::new());
        for (index, step) in scenario["steps"].as_array().unwrap().iter().enumerate() {
            match step["t"].as_str().unwrap() {
                "now" => clock.store(step["at"].as_u64().unwrap(), Ordering::SeqCst),
                "client" => upstream.extend(connection.client_chunk(&step_bytes(step))),
                "daemon" => client.extend(connection.daemon_chunk(&step_bytes(step))),
                other => panic!("step {other}"),
            }
            let want = &scenario["after"][index];
            let action = shared.last_action(1e12).map_or(Value::Null, |a| a.to_json());
            let pointer = shared.last_pointer(1e12).map_or(Value::Null, |p| p.to_json());
            assert_eq!(action, want["action"], "{name}: action after step {index}");
            assert_eq!(pointer, want["pointer"], "{name}: pointer after step {index}");
        }
        check_summary(name, "to the driver", &upstream, &scenario["upstream"]);
        check_summary(name, "to the client", &client, &scenario["client"]);
        let (mut calls, mut refused) = (0, 0);
        while let Ok(event) = rx.try_recv() {
            match event {
                TapEvent::ToolCall => calls += 1,
                TapEvent::AccessibilityRefused => refused += 1,
                _ => {}
            }
        }
        assert_eq!(calls, scenario["toolCalls"].as_u64().unwrap(), "{name}: tool calls");
        assert_eq!(refused, scenario["refused"].as_u64().unwrap(), "{name}: accessibility refusals");
    }
}

#[cfg(unix)]
mod sockets {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{UnixListener, UnixStream};

    async fn read_line(stream: &mut UnixStream) -> String {
        let mut out = Vec::new();
        loop {
            let mut byte = [0u8; 1];
            stream.read_exact(&mut byte).await.unwrap();
            out.push(byte[0]);
            if byte[0] == b'\n' {
                return String::from_utf8(out).unwrap();
            }
        }
    }

    #[tokio::test]
    async fn proxies_a_call_rewrites_the_answer_and_remembers_the_action() {
        let dir = tempfile::tempdir().unwrap();
        let (up_path, tap_path) = (dir.path().join("up.sock").to_string_lossy().into_owned(), dir.path().join("tap.sock").to_string_lossy().into_owned());
        let driver = UnixListener::bind(&up_path).unwrap();
        let fake = tokio::spawn(async move {
            let (mut stream, _) = driver.accept().await.unwrap();
            let request = read_line(&mut stream).await;
            stream.write_all(b"{\"ok\":true,\"result\":{\"content\":[],\"structuredContent\":{\"hit\":1}}}\n").await.unwrap();
            request
        });
        let shared = TapShared::new(false, None, Arc::new(codebot_remote::tap::system_now));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        shared.set_events(Some(tx));
        let tap = ActionTap::new(shared);
        tap.listen(&up_path, &tap_path).await.unwrap();
        assert_eq!(tap.address().as_deref(), Some(tap_path.as_str()));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&tap_path).unwrap().permissions().mode() & 0o777, 0o600);
        let mut client = UnixStream::connect(&tap_path).await.unwrap();
        client.write_all(b"{\"method\":\"call\",\"name\":\"click\",\"args\":{\"pid\":5,\"x\":1,\"y\":2}}\n").await.unwrap();
        let answer = tokio::time::timeout(std::time::Duration::from_secs(5), read_line(&mut client)).await.unwrap();
        assert!(answer.contains("copied by CodeBot"), "{answer}");
        assert!(fake.await.unwrap().contains("\"click\""));
        assert_eq!(tap.last_action(10_000.0).map(|a| a.pid), Some(Some(5.0)));
        let mut seen = vec![];
        while let Ok(event) = rx.try_recv() {
            seen.push(event);
        }
        assert!(seen.contains(&TapEvent::ToolCall));
        tap.close().await;
        assert!(tap.address().is_none());
        assert!(tap.last_action(10_000.0).is_none());
        assert!(!std::path::Path::new(&tap_path).exists(), "socket file removed");
    }

    #[tokio::test]
    async fn listen_fails_when_the_address_is_taken_and_connection_ends_without_a_driver() {
        let dir = tempfile::tempdir().unwrap();
        let taken = dir.path().join("t.sock").to_string_lossy().into_owned();
        let _held = UnixListener::bind(&taken).unwrap();
        let tap = ActionTap::new(TapShared::new(false, None, Arc::new(codebot_remote::tap::system_now)));
        assert!(tap.listen("/nowhere", &taken).await.is_err());
        assert!(tap.address().is_none());
        let free = dir.path().join("free.sock").to_string_lossy().into_owned();
        tap.listen("/nowhere/driver.sock", &free).await.unwrap();
        let mut client = UnixStream::connect(&free).await.unwrap();
        let mut sink = Vec::new();
        let read = tokio::time::timeout(std::time::Duration::from_secs(5), client.read_to_end(&mut sink)).await;
        assert!(read.is_ok(), "the tap closes a client when the driver is unreachable");
        tap.close().await;
    }
}
