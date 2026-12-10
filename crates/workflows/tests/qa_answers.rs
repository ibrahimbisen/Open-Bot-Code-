//! QA (QA-WT): check texts of workflow nodes (`parseWorkflowCheck` of `packages/contracts/src/ipc-workflow-answers.ts`).
//! QA bug #10 (fixed during the QA run; regression test): `answers::unquote` sliced `&value[1..value.len() - 1]` before
//! it checked for quotes, so a compared value that starts or ends with a character of more than one UTF-8 byte
//! panicked. In codebot-core a panic becomes "The endpoint panicked." and the workflow run plan (`plan.rs` reads node
//! checks with `parse_check`) fell back to TypeScript; the probe exited.
use codebot_workflows::answers::parse_check;
use codebot_workflows::dispatch::call;
use serde_json::json;

fn parses_without_panic(text: &str) -> bool {
    std::panic::catch_unwind(|| parse_check(text)).is_ok_and(|check| check.is_some())
}

#[test]
fn checks_with_ascii_values() {
    for text in ["title = cafe", "title is 'x y'", "tags contains a or count > 2", "title = x"] {
        assert!(parses_without_panic(text), "{text:?}");
    }
}

#[test]
fn checks_whose_values_start_or_end_with_a_non_ascii_character() {
    for text in ["title = café", "title is ſtraße", "title contains 😀", "title = é", "title = 'x' or pick = ü"] {
        assert!(parses_without_panic(text), "{text:?}");
    }
    let reply = std::panic::catch_unwind(|| {
        call("workflows:answers.call", &json!({ "fn": "parseCheck", "args": { "text": "title = café" } }))
    });
    assert!(matches!(reply, Ok(Ok(_))), "the probe method answers");
}
