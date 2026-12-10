#![allow(dead_code)]
use codebot_bridge::server::{Registry, ServerConfig, serve};
use codebot_connectors::effects::{Effects, FileChoice, Pending};
use codebot_connectors::error::ConnError;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf};
use tokio_util::sync::CancellationToken;

pub struct Client {
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
    write: WriteHalf<DuplexStream>,
    next: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub events: Vec<(String, Value)>,
    pub result: Result<Value, Value>,
}

impl Reply {
    pub fn ok(&self) -> &Value {
        self.result.as_ref().unwrap_or_else(|error| panic!("call failed: {error}"))
    }
    pub fn error(&self) -> &Value {
        self.result.as_ref().err().unwrap_or_else(|| panic!("call did not fail: {:?}", self.result))
    }
    pub fn message(&self) -> &str {
        self.error()["message"].as_str().unwrap()
    }
    pub fn reference(&self) -> Option<&str> {
        self.error().get("data").and_then(|data| data.get("reference")).and_then(Value::as_str)
    }
    pub fn event_names(&self) -> Vec<&str> {
        self.events.iter().map(|(name, _)| name.as_str()).collect()
    }
}

impl Client {
    pub fn start(registry: Registry) -> Self {
        let (client, server_side) = tokio::io::duplex(1 << 22);
        let (sr, sw) = tokio::io::split(server_side);
        tokio::spawn(serve(BufReader::new(sr), sw, registry, ServerConfig::default(), CancellationToken::new()));
        let (cr, write) = tokio::io::split(client);
        Self { lines: BufReader::new(cr).lines(), write, next: 1 }
    }

    pub async fn call(&mut self, method: &str, params: Value) -> Reply {
        let id = self.next;
        self.next += 1;
        let frame = format!("{}\n", json!({ "id": id, "method": method, "params": params }));
        self.write.write_all(frame.as_bytes()).await.unwrap();
        let mut events = Vec::new();
        loop {
            let line = tokio::time::timeout(Duration::from_secs(30), self.lines.next_line()).await.expect("timeout").unwrap().expect("closed");
            let message: Value = serde_json::from_str(&line).unwrap();
            if let Some(name) = message.get("event").and_then(Value::as_str) {
                events.push((name.to_owned(), message["payload"].clone()));
                continue;
            }
            if message.get("id").and_then(Value::as_u64) == Some(id) {
                let result = match message.get("error") {
                    Some(error) => Err(error.clone()),
                    None => Ok(message["result"].clone()),
                };
                return Reply { events, result };
            }
        }
    }

    pub async fn events_within(&mut self, wait: Duration) -> Vec<(String, Value)> {
        let mut events = Vec::new();
        while let Ok(Ok(Some(line))) = tokio::time::timeout(wait, self.lines.next_line()).await {
            let message: Value = serde_json::from_str(&line).unwrap();
            if let Some(name) = message.get("event").and_then(Value::as_str) {
                events.push((name.to_owned(), message["payload"].clone()));
            }
        }
        events
    }
}

#[derive(Default)]
pub struct FakeEffects {
    pub links: Mutex<Vec<String>>,
    pub clipboard: Mutex<Vec<String>>,
    pub choices: Mutex<Vec<FileChoice>>,
    pub answer: Mutex<Option<PathBuf>>,
    pub link_error: Mutex<Option<String>>,
    pub capabilities: Mutex<Vec<String>>,
    pub remote_answers: Mutex<std::collections::HashMap<String, Value>>,
    pub remote_calls: Mutex<Vec<(String, String, Value)>>,
}

impl Effects for FakeEffects {
    fn open_link(&self, url: String) -> Pending<Result<(), ConnError>> {
        self.links.lock().unwrap().push(url);
        let error = self.link_error.lock().unwrap().clone();
        Box::pin(async move { error.map_or(Ok(()), |message| Err(ConnError::new(message))) })
    }
    fn write_clipboard(&self, text: String) -> Pending<Result<(), ConnError>> {
        self.clipboard.lock().unwrap().push(text);
        Box::pin(async { Ok(()) })
    }
    fn choose_file(&self, choice: FileChoice) -> Pending<Result<Option<PathBuf>, ConnError>> {
        self.choices.lock().unwrap().push(choice);
        let answer = self.answer.lock().unwrap().clone();
        Box::pin(async move { Ok(answer) })
    }
    fn remote_supports(&self, server_id: String, capability: &'static str) -> Pending<bool> {
        let known = self.capabilities.lock().unwrap().iter().any(|entry| *entry == format!("{server_id}:{capability}"));
        Box::pin(async move { known })
    }
    fn remote_post(&self, server_id: String, path: &'static str, body: Value, decode: codebot_connectors::effects::Decoder) -> Pending<Result<Value, ConnError>> {
        self.remote_calls.lock().unwrap().push((server_id.clone(), path.to_owned(), body));
        let answer = self.remote_answers.lock().unwrap().get(&format!("{server_id}{path}")).cloned();
        Box::pin(async move {
            match answer {
                None => Err(ConnError::new("Remote server not found.")),
                Some(value) => decode(&value).map_err(|_| ConnError { message: "The host returned data that this app could not safely use.".into(), reference: Some("code/protocol_error".into()) }),
            }
        })
    }
}

pub fn scoped(payload: Value) -> Value {
    json!({ "serverId": "local", "payload": payload })
}

pub fn use_test_keys() {
    codebot_services::secret_cipher::set_key_source(codebot_services::secret_cipher::KeySource::Test(Some("connector-tests".into())));
}
