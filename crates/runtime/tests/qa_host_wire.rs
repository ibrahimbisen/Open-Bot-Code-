//! QA-RT: the sidecar wire of the runtime engines (`codebot_bridge::server::serve` with `codebot_runtime::rpc`), fed the
//! exact bytes the TypeScript side writes (`RustBridgeClient.request` is `JSON.stringify({id, method, params})`).
//!
//! JS strings are UTF-16 and may hold a lone surrogate: `"🎉".slice(0, 1)`, which is what any `.slice(0, n)` cut of an
//! emoji leaves (the TS turn loop clamps plan texts, ids and previews with `.slice`). `JSON.stringify` writes it as the
//! escape `\ud83c` (ES2019 well-formed JSON.stringify). serde_json refuses that escape, so the whole frame is a parse
//! error with `id: null`; `RustBridgeClient.handleLine` drops an answer without a numeric id, so the TS request waits
//! for its 30 s timeout, and a `runtime:host.reply` frame never reaches the waiting host call (120 s limit).
#![cfg(feature = "rpc")]

use codebot_bridge::server::{Registry, ServerConfig, serve};
use codebot_runtime::service::RuntimeService;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines, ReadHalf, WriteHalf, duplex};
use tokio_util::sync::CancellationToken;

struct Raw {
    write: WriteHalf<tokio::io::DuplexStream>,
    lines: Lines<BufReader<ReadHalf<tokio::io::DuplexStream>>>,
    _stop: CancellationToken,
}

impl Raw {
    async fn start() -> Raw {
        let (client_io, server_io) = duplex(1 << 20);
        let (server_read, server_write) = tokio::io::split(server_io);
        let (client_read, client_write) = tokio::io::split(client_io);
        let mut registry = Registry::with_builtin();
        codebot_runtime::rpc::register(&mut registry, Arc::new(RuntimeService::new()));
        let stop = CancellationToken::new();
        tokio::spawn(serve(BufReader::new(server_read), server_write, registry, ServerConfig::default(), stop.clone()));
        Raw { write: client_write, lines: BufReader::new(client_read).lines(), _stop: stop }
    }

    /// Writes one frame (the exact text) and returns the first answer that is not an event.
    async fn send(&mut self, frame: &str) -> Value {
        self.write.write_all(format!("{frame}\n").as_bytes()).await.unwrap();
        loop {
            let line = tokio::time::timeout(Duration::from_secs(10), self.lines.next_line()).await.expect("an answer in time").unwrap().unwrap();
            let message: Value = serde_json::from_str(&line).unwrap();
            if message.get("event").is_none() {
                return message;
            }
        }
    }
}

/// What V8 writes for `JSON.stringify({id: 5, method: "runtime:host.reply", params: {id: 1, result: {text: "Plan 🎉".slice(0, 6)}}})`.
const REPLY_WITH_LONE_SURROGATE: &str = r#"{"id":5,"method":"runtime:host.reply","params":{"id":1,"result":{"text":"Plan \ud83c"}}}"#;
/// The same answer with the whole emoji.
const REPLY_WITH_PAIR: &str = r#"{"id":6,"method":"runtime:host.reply","params":{"id":1,"result":{"text":"Plan 🎉"}}}"#;

#[tokio::test]
async fn qa_frames_with_escaped_surrogate_pairs_are_read() {
    let mut wire = Raw::start().await;
    let answer = wire.send(REPLY_WITH_PAIR).await;
    assert_eq!(answer["id"], 6, "{answer}");
}

/// QA bug #6 (as it is today): the frame is refused and the error carries no id, so the TS side cannot settle it.
#[tokio::test]
async fn qa_bug_6_today_a_lone_surrogate_makes_an_answer_without_id() {
    let mut wire = Raw::start().await;
    let answer = wire.send(REPLY_WITH_LONE_SURROGATE).await;
    assert!(answer["id"].is_null(), "{answer}");
    assert_eq!(answer["error"]["code"], -32700, "{answer}");
    assert!(answer["error"]["message"].as_str().unwrap().contains("hex escape"), "{answer}");
}

/// QA bug #6: a frame the TS side wrote must get an answer with its id (accepted, with U+FFFD for the lone surrogate
/// as `String::from_utf16_lossy` and the Rust `utf16_head` do, or refused as a bad request of that id).
#[tokio::test]
#[ignore = "QA bug #6"]
async fn qa_bug_6_a_frame_with_a_lone_surrogate_is_answered_with_its_id() {
    let mut wire = Raw::start().await;
    let answer = wire.send(REPLY_WITH_LONE_SURROGATE).await;
    assert_eq!(answer["id"], 5, "{answer}");
}
