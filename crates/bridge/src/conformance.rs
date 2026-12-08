//! Fixture format and the Rust replay runner. The TS runner is `tests/conformance/replay.ts`.
//!
//! A fixture file is JSON: `{ "format": 1, "name", "source", "method", "params", "events", "outcome" }`
//! where `outcome` is `{ "result": ... }` or `{ "error": { "code", "message" } }`.
//! Replay sends the request and compares the events (in order) and the outcome.
//! For errors only the code is compared, so message wording can change.
use crate::protocol::RpcError;
use crate::server::{Registry, ServerConfig, serve};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FixtureEvent {
    pub event: String,
    pub payload: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Outcome {
    Result { result: Value },
    Error { error: RpcError },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fixture {
    pub format: u32,
    pub name: String,
    pub source: String,
    pub method: String,
    #[serde(default)]
    pub params: Value,
    #[serde(default)]
    pub events: Vec<FixtureEvent>,
    pub outcome: Outcome,
}

pub fn load_dir(dir: &Path) -> std::io::Result<Vec<Fixture>> {
    let mut paths: Vec<_> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();
    paths
        .iter()
        .map(|p| {
            let text = std::fs::read_to_string(p)?;
            serde_json::from_str(&text).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{}: {e}", p.display())))
        })
        .collect()
}

/// Replay every fixture through the real server loop (framing included) over an in-memory pipe.
/// Returns one message per mismatch. An empty list means all fixtures passed.
pub async fn replay_through_server(registry: Registry, fixtures: &[Fixture]) -> Vec<String> {
    let (client, server_side) = tokio::io::duplex(1 << 20);
    let (server_read, server_write) = tokio::io::split(server_side);
    let server = tokio::spawn(serve(BufReader::new(server_read), server_write, registry, ServerConfig::default(), CancellationToken::new()));
    let (client_read, mut client_write) = tokio::io::split(client);
    let mut lines = BufReader::new(client_read).lines();
    let mut problems = Vec::new();
    // Skip the ready event.
    let _ = lines.next_line().await;
    for (index, fixture) in fixtures.iter().enumerate() {
        let id = index as u64 + 1;
        let request = json!({ "id": id, "method": fixture.method, "params": fixture.params });
        client_write.write_all(format!("{request}\n").as_bytes()).await.expect("write request");
        let mut events = Vec::new();
        let outcome = loop {
            let line = lines.next_line().await.expect("read").expect("server closed early");
            let value: Value = serde_json::from_str(&line).expect("server sent bad JSON");
            if let Some(event) = value.get("event") {
                events.push(FixtureEvent { event: event.as_str().unwrap_or_default().to_owned(), payload: value["payload"].clone() });
            } else if let Some(error) = value.get("error") {
                break Outcome::Error { error: serde_json::from_value(error.clone()).expect("error shape") };
            } else {
                break Outcome::Result { result: value["result"].clone() };
            }
        };
        if events != fixture.events {
            problems.push(format!("{}: events differ: got {events:?}", fixture.name));
        }
        let same = match (&outcome, &fixture.outcome) {
            (Outcome::Result { result: a }, Outcome::Result { result: b }) => a == b,
            (Outcome::Error { error: a }, Outcome::Error { error: b }) => a.code == b.code,
            _ => false,
        };
        if !same {
            problems.push(format!("{}: outcome differs: got {outcome:?}", fixture.name));
        }
    }
    let _ = client_write.shutdown().await;
    let _ = server.await;
    problems
}
