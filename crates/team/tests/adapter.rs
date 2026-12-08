//! Conformance of the version adapters: every case recorded by `tests/ts/record-*.ts` runs through the Rust port and
//! the exact JSON text must equal the TypeScript text (compared as SHA-256), errors compare the message.
mod common;

use codebot_team::js::stringify;
use codebot_team::{v1_adapter, v1_http};
use common::{replay_adapter, AdapterSample};
use serde_json::Value;

fn text(result: Result<Value, codebot_team::error::ProtocolError>) -> Result<String, String> {
    result.map(|v| stringify(&v)).map_err(|e| e.0)
}

fn flat(result: Result<String, codebot_team::error::ProtocolError>) -> Result<String, String> {
    result.map_err(|e| e.0)
}

#[test]
fn v1_http_and_current_adapter() {
    let count = replay_adapter("adapter-v1.json", |name, s: &AdapterSample, input: &Value| match name {
        "v1.req" => text(v1_http::decode_request(&s.method, &s.path, input)),
        "v1.res" => text(v1_http::decode_response(&s.method, &s.path, s.status, input)),
        "cur.decReq" => text(v1_adapter::decode_request(&s.method, &s.path, input)),
        "cur.decRes" => text(v1_adapter::decode_response(&s.method, &s.path, s.status, input)),
        "cur.encReq" => flat(v1_adapter::encode_request(&s.method, &s.path, input, false)),
        "cur.encReqP" => flat(v1_adapter::encode_request(&s.method, &s.path, input, true)),
        "cur.encRes" => flat(v1_adapter::encode_response(&s.method, &s.path, s.status, input, false)),
        "cur.encResP" => flat(v1_adapter::encode_response(&s.method, &s.path, s.status, input, true)),
        other => panic!("unknown function {other}"),
    });
    assert!(count > 30_000, "{count}");
}
