//! Conformance of the version adapters: every case recorded by `tests/ts/record-*.ts` runs through the Rust port and
//! the exact JSON text must equal the TypeScript text (compared as SHA-256), errors compare the message.
mod common;

use codebot_team::js::stringify;
use codebot_team::v1_http::{self, Profile, V4_BASE, V5_BASE, V6_BASE, V7_BASE, V8_BASE};
use codebot_team::v1_adapter;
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

#[test]
fn provider_aware_base_codecs_v4_to_v8() {
    let profiles: [(&str, &Profile); 5] = [("v4", &V4_BASE), ("v5", &V5_BASE), ("v6", &V6_BASE), ("v7", &V7_BASE), ("v8", &V8_BASE)];
    let count = replay_adapter("adapter-base.json", |name, s: &AdapterSample, input: &Value| {
        let (version, function) = name.split_once('.').unwrap();
        let profile = profiles.iter().find(|(v, _)| *v == version).unwrap().1;
        match function {
            "req" => text(v1_http::decode_request_with(profile, &s.method, &s.path, input)),
            "res" => text(v1_http::decode_response_with(profile, &s.method, &s.path, s.status, input)),
            "decReq" => text(v1_adapter::decode_request_current(profile, &s.method, &s.path, input)),
            "decRes" => text(v1_adapter::decode_response_current(profile, &s.method, &s.path, s.status, input)),
            "encReq" => flat(v1_adapter::encode_request_with(profile, &s.method, &s.path, input, false)),
            "encRes" => flat(v1_adapter::encode_response_with(profile, &s.method, &s.path, s.status, input, false)),
            other => panic!("unknown function {other}"),
        }
    });
    assert!(count > 40_000, "{count}");
}

#[test]
fn conversation_codec_routes() {
    let count = replay_adapter("adapter-conversation.json", |name, s: &AdapterSample, input: &Value| {
        assert_eq!(name, "route");
        let codec = codebot_team::wire::route_codec(&s.path).unwrap_or_else(|| panic!("{}: no codec", s.path));
        if s.kind == "req" {
            text(codec.decode_request(input))
        } else {
            text(codec.decode_response(s.status, input))
        }
    });
    assert!(count > 6_000, "{count}");
}

#[test]
fn v2_webrtc_http_adapter() {
    use codebot_team::v2_adapter;
    let count = replay_adapter("adapter-v2.json", |name, s: &AdapterSample, input: &Value| match name {
        "v2.encReq" => text(v2_adapter::encode_request(&s.method, &s.path, input, false)),
        "v2.encReqP" => text(v2_adapter::encode_request(&s.method, &s.path, input, true)),
        "v2.decReq" => text(v2_adapter::decode_request(&s.method, &s.path, input, false)),
        "v2.decReqP" => text(v2_adapter::decode_request(&s.method, &s.path, input, true)),
        "v2.encRes" => text(v2_adapter::encode_response(&s.method, &s.path, s.status, input, false)),
        "v2.encResP" => text(v2_adapter::encode_response(&s.method, &s.path, s.status, input, true)),
        "v2.decRes" => text(v2_adapter::decode_response(&s.method, &s.path, s.status, input)),
        other => panic!("unknown function {other}"),
    });
    assert!(count > 15_000, "{count}");
}

#[test]
fn feature_adapters_v4_to_v8() {
    use codebot_team::v4_adapter::{Adapter, RequestOptions, ResponseOptions, V4, V5, V6, V7, V8};
    let adapters: [(&str, Adapter, &str); 5] =
        [("v4", V4, "adapter-v4.json"), ("v5", V5, "adapter-v5.json"), ("v6", V6, "adapter-v6.json"), ("v7", V7, "adapter-v7.json"), ("v8", V8, "adapter-v8.json")];
    let mut total = 0;
    for (version, adapter, file) in adapters {
        total += replay_adapter(file, |name, s: &AdapterSample, input: &Value| {
            let (_, function) = name.split_once('.').unwrap();
            let request = |preserve, model| RequestOptions { preserve_semantic_tags: preserve, agent_create_model: model };
            let response = |preserve| ResponseOptions { preserve_semantic_tags: preserve, ..Default::default() };
            let all = ResponseOptions {
                history_extent: true,
                ui_blocks: true,
                subagents: true,
                prompt_multi_select: true,
                video_generation: true,
                usage_tertiary: true,
                usage_groups: true,
                usage_read_failed: true,
                agent_pending_runtime: true,
                memory_changes: true,
                ..Default::default()
            };
            assert!(name.starts_with(version), "{name}");
            match function {
                "encReq" => flat(adapter.encode_request(&s.method, &s.path, input, &request(false, false))),
                "encReqP" => flat(adapter.encode_request(&s.method, &s.path, input, &request(true, false))),
                "encReqM" => flat(adapter.encode_request(&s.method, &s.path, input, &request(false, true))),
                "decReq" => text(adapter.decode_request(&s.method, &s.path, input, &request(false, false))),
                "decReqP" => text(adapter.decode_request(&s.method, &s.path, input, &request(true, false))),
                "decReqM" => text(adapter.decode_request(&s.method, &s.path, input, &request(false, true))),
                "encRes" => flat(adapter.encode_response(&s.method, &s.path, s.status, input, &response(false))),
                "encResP" => flat(adapter.encode_response(&s.method, &s.path, s.status, input, &response(true))),
                "encResX" => flat(adapter.encode_response(&s.method, &s.path, s.status, input, &all)),
                "encResH" => flat(adapter.encode_response(&s.method, &s.path, s.status, input, &ResponseOptions { history_extent: true, subagents: true, ..Default::default() })),
                "encResQ" => flat(adapter.encode_response(&s.method, &s.path, s.status, input, &ResponseOptions { queue_hold: true, ..Default::default() })),
                "encResS" => flat(adapter.encode_response(
                    &s.method,
                    &s.path,
                    s.status,
                    input,
                    &ResponseOptions { queue_hold: true, queue_hold_sign_in: true, usage_groups: true, ..Default::default() },
                )),
                "decRes" => text(adapter.decode_response(&s.method, &s.path, s.status, input)),
                other => panic!("unknown function {other}"),
            }
        });
    }
    assert!(total > 30_000, "{total}");
}

#[test]
fn v3_adapter() {
    use codebot_team::v4_adapter::{RequestOptions, ResponseOptions, V3};
    let count = replay_adapter("adapter-v3.json", |name, s: &AdapterSample, input: &Value| {
        let request = |preserve| RequestOptions { preserve_semantic_tags: preserve, agent_create_model: false };
        let response = |preserve| ResponseOptions { preserve_semantic_tags: preserve, ..Default::default() };
        match name {
            "v3.encReq" => flat(V3.encode_request(&s.method, &s.path, input, &request(false))),
            "v3.encReqP" => flat(V3.encode_request(&s.method, &s.path, input, &request(true))),
            "v3.decReq" => text(V3.decode_request(&s.method, &s.path, input, &request(false))),
            "v3.decReqP" => text(V3.decode_request(&s.method, &s.path, input, &request(true))),
            "v3.encRes" => flat(V3.encode_response(&s.method, &s.path, s.status, input, &response(false))),
            "v3.encResP" => flat(V3.encode_response(&s.method, &s.path, s.status, input, &response(true))),
            "v3.decRes" => text(V3.decode_response(&s.method, &s.path, s.status, input)),
            other => panic!("unknown function {other}"),
        }
    });
    assert!(count > 10_000, "{count}");
}
