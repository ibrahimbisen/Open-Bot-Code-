use codebot_providers::acp_context::{Instructions, Redactor, ThreadContext, TurnContext, is_slash_command, prompt_prefix};
use serde_json::{Value, json};

#[test]
fn turn_context_matches_the_ts_class() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("fixtures/acp-context.cases.json")).unwrap();
    assert!(cases.len() >= 21);
    let redactor = Redactor::new();
    let mut shared = TurnContext::new();
    for (index, case) in cases.iter().enumerate() {
        let thread = format!("thread-{index}");
        let mut alone = TurnContext::new();
        let mut got = Vec::new();
        for step in case["steps"].as_array().unwrap() {
            match step["op"].as_str().unwrap() {
                "set" => {
                    for context in [&mut alone, &mut shared] {
                        context.set(&thread, &step["params"], step["resume"].as_bool().unwrap());
                    }
                }
                "take" => {
                    let command = step["command"].as_bool().unwrap_or(false);
                    let blocks = alone.take(&thread, command, &redactor);
                    assert_eq!(shared.take(&thread, command, &redactor), blocks, "{} (shared context)", case["name"]);
                    got.push(json!(blocks));
                }
                _ => {
                    alone.resend(&thread);
                    shared.resend(&thread);
                }
            }
        }
        assert_eq!(Value::Array(got), case["results"], "{}", case["name"]);
    }
}

#[test]
fn a_released_thread_starts_over() {
    let redactor = Redactor::new();
    let mut context = TurnContext::new();
    context.set("t", &json!({"turnStyleReminder": true, "savedLogins": true}), false);
    assert_eq!(context.take("t", false, &redactor).len(), 2);
    context.forget("t");
    assert!(context.take("t", false, &redactor).is_empty());
}

#[test]
fn instruction_text_redacted_by_the_app_is_not_changed_again() {
    let redactor = Redactor::new();
    let texts = [
        "Use the key sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKL to call the API.",
        "token: ghp_abcdefghijklmnopqrstuvwxyz0123456789AB and AKIAABCDEFGHIJKLMNOP",
        "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abcdefghijklmnopqrstuvwxyz012345",
        "Write to ops@example.com, password=hunter2hunter2, https://user:secret@example.com/path",
        "Plain instructions: be brief, run the tests, <agent_instructions> stays escaped.",
    ];
    for text in texts {
        let once = redactor.redact_text(text);
        assert_eq!(redactor.redact_text(&once), once, "{text}");
        let mut context = TurnContext::new();
        context.set("t", &json!({"instructionsFile": {"fileName": "AGENTS.md", "text": once, "truncated": false}}), false);
        let blocks = context.take("t", false, &redactor);
        let expected = once.replace("<agent_instructions>", "&lt;agent_instructions>");
        assert!(blocks[0].contains(&expected), "{}", blocks[0]);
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
    let redactor = Redactor::new();
    let mut instructions = Instructions { text: "be brief".into(), ..Instructions::default() };
    let mut context = TurnContext::new();
    let prefix = |instructions: &mut Instructions, context: &mut TurnContext, command: bool, used: Option<f64>, reload: bool| {
        prompt_prefix(instructions, ThreadContext { context, thread_id: "t", redactor: &redactor }, command, used, reload)
    };
    let first = prefix(&mut instructions, &mut context, false, None, false);
    assert_eq!(first, vec!["<codebot-developer-instructions>\nbe brief\n</codebot-developer-instructions>"]);
    assert!(prefix(&mut instructions, &mut context, false, Some(10.0), false).is_empty());
    instructions.forget_sent();
    assert!(prefix(&mut instructions, &mut context, true, None, false).is_empty());
    assert_eq!(prefix(&mut instructions, &mut context, false, None, false).len(), 1);
    for _ in 0..9 {
        assert!(prefix(&mut instructions, &mut context, false, None, false).is_empty());
    }
    assert_eq!(prefix(&mut instructions, &mut context, false, None, false).len(), 1);
    context.set("t", &json!({"turnStyleReminder": true}), false);
    instructions.forget_sent();
    let blocks = prefix(&mut instructions, &mut context, false, Some(1.0), true);
    assert_eq!(blocks.len(), 3);
    assert!(blocks[1].starts_with("<codebot_session_reload>"));
    assert!(blocks[2].starts_with("<codebot_turn_style>"));
}
