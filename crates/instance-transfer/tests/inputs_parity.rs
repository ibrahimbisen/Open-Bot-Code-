//! The request checks of the `instanceTransfer` channels against the TypeScript parsers (`tools/transfer-fixtures.ts`).
use codebot_instance_transfer::inputs::{parse_apply_input, parse_copy_input, parse_export_input, parse_token};
use serde_json::{Value, json};

fn outcome<T: Into<Value>>(result: Result<T, String>) -> Value {
    match result {
        Ok(value) => json!({ "value": value.into() }),
        Err(error) => json!({ "error": error }),
    }
}

#[test]
fn transfer_requests_are_checked_like_the_app() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/transfer-inputs.json")).expect("fixture");
    let values = fixture["values"].as_array().expect("values");
    assert_eq!(values.len(), 41);
    let parsers: [(&str, fn(&Value) -> Result<Value, String>); 3] =
        [("export", parse_export_input), ("apply", parse_apply_input), ("copy", parse_copy_input)];
    for (name, parse) in parsers {
        for (index, value) in values.iter().enumerate() {
            let got = serde_json::to_string(&outcome(parse(value))).ok();
            assert_eq!(got, serde_json::to_string(&fixture["results"][name][index]).ok(), "{name} {index}: {value}");
        }
    }
    let tokens = fixture["tokens"].as_array().expect("tokens");
    assert_eq!(tokens.len(), 12);
    for (index, value) in tokens.iter().enumerate() {
        assert_eq!(outcome(parse_token(value)), fixture["tokenResults"][index], "token {index}: {value}");
    }
}
