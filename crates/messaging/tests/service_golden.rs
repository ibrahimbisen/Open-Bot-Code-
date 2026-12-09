//! Replays tests/fixtures/service.json, recorded from the TypeScript service parts by tools/record-service.ts.
use codebot_messaging::service::orchestrators::{orchestrator_memories, orchestrator_profile};
use codebot_messaging::service::outcome::{
    final_post, is_quiet_answer, refusal, role_name, too_large, FinalContext, RefusalCause,
    TurnEnd, TurnStatus,
};
use codebot_messaging::service::status_posts::StatusPosts;
use codebot_messaging::types::Platform;
use serde_json::{json, Value};
use std::collections::HashSet;

fn fixture() -> Value {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/service.json"
    ))
    .expect("fixture");
    serde_json::from_str(&text).expect("json")
}

fn s(value: &Value) -> Option<String> {
    value.as_str().map(str::to_string)
}

#[test]
fn orchestrators_match() {
    let d = fixture();
    for (name, platform) in [
        ("slack", Platform::Slack),
        ("discord", Platform::Discord),
        ("telegram", Platform::Telegram),
    ] {
        let recorded = &d["orchestrators"][name];
        let profile = orchestrator_profile(platform).expect("profile");
        assert_eq!(
            serde_json::to_value(profile).expect("json"),
            recorded["profile"],
            "{name} profile"
        );
        assert_eq!(
            json!(orchestrator_memories(platform)),
            recorded["memories"],
            "{name} memories"
        );
    }
    assert!(orchestrator_profile(Platform::Whatsapp).is_none());
}

#[test]
fn final_posts_match() {
    let d = fixture();
    let redactions = d["redactions"].as_object().expect("redactions");
    let redact = |text: &str| s(&redactions[text]).expect("recorded redaction");
    let finals = d["finals"].as_array().expect("finals");
    assert!(finals.len() > 2000);
    for case in finals {
        let input = &case["input"];
        let end = if input["type"] == "cancelled" {
            TurnEnd::Cancelled
        } else {
            TurnEnd::Finished {
                status: match input["status"].as_str() {
                    Some("completed") => TurnStatus::Completed,
                    Some("failed") => TurnStatus::Failed,
                    _ => TurnStatus::Interrupted,
                },
                follow_up: input["followUp"] == true,
                teammate_request: input["teammateRequest"] == true,
                answer: s(&input["answer"]),
                files: input["files"].as_u64().expect("files") as usize,
                reason: s(&input["reason"]),
            }
        };
        let context = FinalContext {
            awaits_teammate: input["awaitsTeammate"] == true,
            quiet: input["quiet"] == true,
            answer_only: input["answerOnly"] == true,
            sends_files: input["sendsFiles"] == true,
        };
        let out = final_post(&end, context, redact);
        assert_eq!(
            serde_json::to_value(&out).expect("json"),
            case["output"],
            "{input}"
        );
    }
}

#[test]
fn small_helpers_match() {
    let d = fixture();
    for case in d["quiet"].as_array().expect("quiet") {
        assert_eq!(
            json!(is_quiet_answer(case["answer"].as_str().expect("answer"))),
            case["quiet"],
            "{case}"
        );
    }
    for case in d["roles"].as_array().expect("roles") {
        assert_eq!(
            json!(role_name(case["name"].as_str().expect("name"))),
            case["out"]
        );
    }
    let causes = [
        (
            "telegram relay down",
            RefusalCause::Telegram {
                error_code: 503,
                description: "relay_unavailable".into(),
            },
        ),
        (
            "telegram relay timeout",
            RefusalCause::Telegram {
                error_code: 504,
                description: "timeout".into(),
            },
        ),
        (
            "telegram other 503",
            RefusalCause::Telegram {
                error_code: 503,
                description: "other".into(),
            },
        ),
        (
            "telegram 400",
            RefusalCause::Telegram {
                error_code: 400,
                description: "Bad Request: chat not found".into(),
            },
        ),
        (
            "discord unknown guild",
            RefusalCause::Discord {
                code: "unknown_guild".into(),
            },
        ),
        (
            "discord other",
            RefusalCause::Discord {
                code: "missing_access".into(),
            },
        ),
        (
            "slack",
            RefusalCause::Slack {
                code: "channel_not_found".into(),
            },
        ),
        (
            "whatsapp refused",
            RefusalCause::WhatsAppRefused { code: "463".into() },
        ),
        (
            "whatsapp place",
            RefusalCause::Message("place_not_allowed".into()),
        ),
        (
            "whatsapp read only",
            RefusalCause::Message("place_read_only".into()),
        ),
        (
            "whatsapp no account",
            RefusalCause::Message("no_account".into()),
        ),
        (
            "whatsapp not connected",
            RefusalCause::Message("not_connected".into()),
        ),
        (
            "whatsapp not linked",
            RefusalCause::Message("not_linked".into()),
        ),
        (
            "whatsapp not confirmed",
            RefusalCause::Message("not_confirmed".into()),
        ),
        ("plain error", RefusalCause::Message("something".into())),
        ("not an error", RefusalCause::Unknown),
    ];
    let recorded = d["refusals"].as_array().expect("refusals");
    assert_eq!(recorded.len(), causes.len());
    for (case, (name, cause)) in recorded.iter().zip(causes) {
        assert_eq!(case["name"], name);
        assert_eq!(json!(refusal(&cause)), case["text"], "{name}");
    }
    let sized = [
        ("code too_large", Some((Some("too_large"), "x"))),
        ("message file_too_large", Some((None, "file_too_large"))),
        (
            "ends file is too big",
            Some((None, "Telegram: file is too big")),
        ),
        ("other", Some((None, "too big"))),
        ("not an error", None),
    ];
    for (case, (name, input)) in d["tooLarge"]
        .as_array()
        .expect("tooLarge")
        .iter()
        .zip(sized)
    {
        assert_eq!(case["name"], name);
        let got = input.is_some_and(|(code, message)| too_large(code, message));
        assert_eq!(json!(got), case["tooLarge"], "{name}");
    }
}

#[test]
fn status_posts_file_matches() {
    let d = fixture();
    let dir = tempfile::tempdir().expect("dir");
    for (index, case) in d["statusPosts"]
        .as_array()
        .expect("statusPosts")
        .iter()
        .enumerate()
    {
        let name = case["name"].as_str().expect("name");
        let path = dir.path().join(format!("{index}.json"));
        if let Some(text) = case["input"].as_str() {
            std::fs::write(&path, text).expect("write");
        }
        let mut store = StatusPosts::new(Some(path.clone()));
        store.load(&HashSet::from(["c1".to_string()]));
        let loaded = json!({
            "posts": store.posts,
            "stops": store.stops,
            "restored": store.restored_order,
        });
        assert_eq!(loaded, case["loaded"], "{name} loaded");
        let post = |stop: Option<&str>, message: &str| {
            serde_json::from_value(json!({
                "connectionId": "c1",
                "target": { "platformChannelId": "C1", "replyThreadId": null },
                "messageId": message,
                "stopToken": stop,
            }))
            .expect("post")
        };
        store.posts.insert("link-9:900", post(Some("s9"), "m1"));
        store.stops.insert(
            "s9",
            serde_json::from_value(
                json!({ "linkId": "link-9", "authorId": "U9", "connectionId": "c1" }),
            )
            .expect("stop"),
        );
        store.posts.remove("link-1:100");
        if store.posts.contains_key("link-3:300") {
            store.posts.insert("link-3:300", post(None, "m3"));
        }
        store.save();
        assert_eq!(
            std::fs::read_to_string(&path).expect("saved"),
            case["saved"].as_str().expect("saved"),
            "{name} saved"
        );
    }
}
