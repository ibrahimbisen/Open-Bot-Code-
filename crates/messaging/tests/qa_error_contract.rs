//! QA-MSG: the Rust half of the adapter error contract. `src/main/rust-bridge/qa-messaging-error-contract.json`
//! lists each `AdapterError` with the JSON-RPC message and data the host sends; the TypeScript half
//! (`qa-messaging-error-contract.test.ts`) checks that `adapterCause` turns the same data into the right error class.
use codebot_messaging::host::adapter_error_data;
use codebot_messaging::types::{AdapterError, ConnectionState};
use serde_json::Value;

fn error_of(value: &Value) -> AdapterError {
    let (kind, v) = value.as_object().unwrap().iter().next().unwrap();
    match kind.as_str() {
        "telegram" => AdapterError::Telegram {
            error_code: v["errorCode"].as_i64().unwrap(),
            description: v["description"].as_str().unwrap().into(),
            retry_after: v["retryAfter"].as_u64(),
        },
        "discord" => AdapterError::Discord {
            op: v["op"].as_str().unwrap().into(),
            code: v["code"].as_str().unwrap().into(),
            retry_after_ms: v["retryAfterMs"].as_u64(),
        },
        "slack" => AdapterError::Slack {
            method: v["method"].as_str().unwrap().into(),
            code: v["code"].as_str().unwrap().into(),
        },
        "connection" => AdapterError::Connection(
            serde_json::from_value::<ConnectionState>(v.clone()).unwrap(),
        ),
        "whatsappRefused" => AdapterError::WhatsAppRefused {
            code: v.as_str().unwrap().into(),
        },
        "whatsappPartlySent" => AdapterError::WhatsAppPartlySent(Box::new(error_of(v))),
        "other" => AdapterError::other(v.as_str().unwrap()),
        other => panic!("unknown kind {other}"),
    }
}

#[test]
fn the_host_sends_the_error_data_the_typescript_side_reads() {
    let path = format!(
        "{}/../../src/main/rust-bridge/qa-messaging-error-contract.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let fixture: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(cases.len() >= 10);
    for case in cases {
        let error = error_of(&case["error"]);
        assert_eq!(adapter_error_data(&error), case["data"], "data of {error:?}");
        assert_eq!(error.to_string(), case["message"], "message of {error:?}");
    }
}
