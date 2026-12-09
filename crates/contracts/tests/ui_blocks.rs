//! Replays `tests/fixtures/ui-blocks.json`, recorded from the real `packages/contracts/src/ui-blocks.ts`
//! (`tools/record-ui-blocks.ts`). Every result must equal the TS one, key order included (compared as JSON text).
use codebot_contracts::ui_blocks::{self as ui, js};
use serde_json::{Value, json};

fn text(value: &Value) -> String {
    serde_json::to_string(value).unwrap()
}

fn same(at: &str, what: &str, expected: &Value, actual: &Value) {
    assert_eq!(
        text(actual),
        text(expected),
        "{at}: {what} differs\nexpected {expected}\nactual   {actual}"
    );
}

fn opt(value: Option<Value>) -> Value {
    value.unwrap_or(Value::Null)
}

#[test]
fn ui_blocks_match_ts() {
    let path = format!(
        "{}/tests/fixtures/ui-blocks.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let (mut specs, mut blocks, mut answered) = (0, 0, 0);
    for (n, case) in all["cases"].as_array().unwrap().iter().enumerate() {
        let at = format!("case {n}");
        let spec = opt(ui::normalize_ui_block_spec(&case["raw"]));
        same(&at, "normalizeUiBlockSpec", &case["spec"], &spec);
        same(
            &at,
            "normalizeConversationUiBlock",
            &case["normalizedBlock"],
            &opt(ui::normalize_conversation_ui_block(&case["block"])),
        );
        if case["normalizedBlock"].is_object() {
            blocks += 1;
        }
        if spec.is_null() {
            continue;
        }
        specs += 1;
        same(
            &at,
            "uiBlockFallbackQuestions",
            &case["questions"],
            &Value::Array(ui::ui_block_fallback_questions(&spec)),
        );
        same(
            &at,
            "uiBlockResponseFromAnswers",
            &case["fromAnswers"]["ok"],
            &opt(ui::ui_block_response_from_answers(&spec, &case["answers"])),
        );
        let edit = ui::ui_confirm_preview_edit(&spec, &case["answers"]).map(|edit| {
            let mut value = json!({ "answers": edit.answers });
            if let Some(preview) = edit.preview {
                value["preview"] = json!(preview);
            }
            value
        });
        same(
            &at,
            "uiConfirmPreviewEdit",
            &case["previewEdit"]["ok"],
            &opt(edit),
        );
        assert_eq!(
            ui::ui_confirm_preview_editable(&spec),
            case["editable"].as_bool().unwrap(),
            "{at}: editable"
        );
        same(
            &at,
            "validateUiBlockResponse",
            &case["valid"],
            &opt(ui::validate_ui_block_response(&spec, &case["response"])),
        );
        for (id, expected) in case["privileged"].as_object().unwrap() {
            assert_eq!(
                ui::ui_block_action_is_privileged(&spec, id),
                expected.as_bool().unwrap(),
                "{at}: privileged {id}"
            );
        }
        assert_eq!(
            ui::ui_block_has_privileged_action(&spec),
            case["hasPrivileged"].as_bool().unwrap(),
            "{at}: hasPrivileged"
        );
        let Some(response) = case.get("answered") else {
            continue;
        };
        answered += 1;
        same(
            &at,
            "uiBlockAnswersFromResponse",
            &case["answersFromResponse"],
            &ui::ui_block_answers_from_response(&spec, response),
        );
        same(
            &at,
            "uiBlockOutcomeText",
            &case["outcome"],
            &json!(ui::ui_block_outcome_text(&spec, response)),
        );
        let listed = |items: &[String]| {
            items
                .iter()
                .map(|x| format!("[{x}]"))
                .collect::<Vec<_>>()
                .join(" + ")
        };
        same(
            &at,
            "uiBlockOutcomeText(list)",
            &case["outcomeListed"],
            &json!(ui::ui_block_outcome_text_with(&spec, response, &listed)),
        );
        same(
            &at,
            "uiConfirmAnswersWithPreview",
            &case["withPreview"],
            &ui::ui_confirm_answers_with_preview(&spec, response, case["preview"].as_str()),
        );
        same(
            &at,
            "normalizeConversationUiBlock(answered)",
            &case["normalizedAnsweredBlock"],
            &opt(ui::normalize_conversation_ui_block(&case["answeredBlock"])),
        );
        if case["normalizedAnsweredBlock"].is_object() {
            blocks += 1;
        }
    }
    for entry in all["ids"].as_array().unwrap() {
        assert_eq!(
            ui::is_ui_block_id(&entry["value"]),
            entry["ok"].as_bool().unwrap(),
            "isUiBlockId {}",
            entry["value"]
        );
    }
    assert!(
        specs > 400 && blocks > 400 && answered > 300,
        "{specs} {blocks} {answered}"
    );
}

#[test]
fn json_length_counts_like_js() {
    // `JSON.stringify` prints 400.0 as 400 and counts UTF-16 units.
    let value: Value =
        serde_json::from_str(r#"{"a":400.0,"b":"😀\n","c":[1e21,null,true]}"#).unwrap();
    assert_eq!(
        js::json_length(&value),
        r#"{"a":400,"b":"😀\n","c":[1e+21,null,true]}"#.encode_utf16().count()
    );
}
