//! `TurnContext` and the instruction rules against the TypeScript code (`tests/ts/record-acp-context.ts`).
use codebot_providers::acp_context::{Instructions, TurnContext, is_slash_command, prompt_prefix};
use serde_json::{Value, json};

#[test]
fn turn_context_matches_the_ts_class() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("fixtures/acp-context.cases.json")).unwrap();
    assert!(cases.len() >= 21);
    for case in cases {
        let mut context = TurnContext::default();
        let mut got = Vec::new();
        for step in case["steps"].as_array().unwrap() {
            match step["op"].as_str().unwrap() {
                "set" => context.set(&step["params"], step["resume"].as_bool().unwrap()),
                "take" => got.push(json!(context.take(step["command"].as_bool().unwrap_or(false)))),
                _ => context.resend(),
            }
        }
        assert_eq!(Value::Array(got), case["results"], "{}", case["name"]);
    }
}

#[test]
fn slash_commands_are_told_like_ts() {
    assert!(is_slash_command("/review"));
    assert!(is_slash_command("/review the code"));
    assert!(!is_slash_command("/a/b"));
    assert!(!is_slash_command("/ x"));
    assert!(!is_slash_command("text /review"));
}

#[test]
fn instructions_go_out_once_and_again_after_a_reset_or_ten_silent_prompts() {
    let mut instructions = Instructions { text: "be brief".into(), ..Instructions::default() };
    let mut context = TurnContext::default();
    let first = prompt_prefix(&mut instructions, &mut context, false, None, false);
    assert_eq!(first, vec!["<codebot-developer-instructions>\nbe brief\n</codebot-developer-instructions>"]);
    assert!(prompt_prefix(&mut instructions, &mut context, false, Some(10.0), false).is_empty());
    // A slash command never carries instructions.
    instructions.forget_sent();
    assert!(prompt_prefix(&mut instructions, &mut context, true, None, false).is_empty());
    assert_eq!(prompt_prefix(&mut instructions, &mut context, false, None, false).len(), 1);
    // Without a reported context size the text is refreshed after ten more prompts.
    for _ in 0..9 {
        assert!(prompt_prefix(&mut instructions, &mut context, false, None, false).is_empty());
    }
    assert_eq!(prompt_prefix(&mut instructions, &mut context, false, None, false).len(), 1);
    // The session reload note comes after the instructions and before the context.
    context.set(&json!({"turnStyleReminder": true}), false);
    instructions.forget_sent();
    let blocks = prompt_prefix(&mut instructions, &mut context, false, Some(1.0), true);
    assert_eq!(blocks.len(), 3);
    assert!(blocks[1].starts_with("<codebot_session_reload>"));
    assert!(blocks[2].starts_with("<codebot_turn_style>"));
}
