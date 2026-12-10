//! The registry of the whole process (`registerSecretValue(s)`, `registerPublicValues` and the module functions of
//! `@codebot/logging`). This file is its own test binary, so its registrations stay in its own process. Each test uses
//! values of its own: the tests run in parallel on one registry.
use codebot_runtime::redaction::{self, Redactor};
use serde_json::json;
use std::sync::mpsc;
use std::time::Duration;

/// The same registrations on a redactor of its own: the free functions must answer as it does.
fn local(secrets: &[&str], allow_short: bool, public: &[&str]) -> Redactor {
    let mut redactor = Redactor::new();
    redactor.register_secret_values(secrets.iter().copied(), allow_short);
    redactor.register_public_values(public.iter().copied());
    redactor
}

#[test]
fn a_registered_value_is_hidden_by_every_free_function() {
    let value = "zebra-violet-4711-quartz";
    let text = format!("the run used {value} for the call");
    assert_eq!(redaction::redact_text(&text), text, "nothing is registered yet");
    assert!(!redaction::contains_secret(&text));

    redaction::register_secret_value(value, false);
    let same = local(&[value], false, &[]);
    assert_eq!(redaction::redact_text(&text), "the run used [redacted] for the call");
    assert_eq!(redaction::redact_text(&text), same.redact_text(&text));
    assert_eq!(redaction::redact_secrets(&text), same.redact_secrets(&text));
    assert!(redaction::contains_secret(&text));
    assert_eq!(redaction::redact_post_text(&text), same.redact_post_text(&text));
    assert!(!redaction::redact_post_text(&text).contains(value));
    let record = json!({ "note": text, "list": [value] });
    assert_eq!(redaction::redact_value(&record), same.redact_value(&record));
    assert_eq!(redaction::to_secret_safe_value(&record), same.to_secret_safe_value(&record));
    assert!(!redaction::redact_value(&record).to_string().contains(value));
    assert!(!redaction::to_secret_safe_value(&record).to_string().contains(value));
}

#[test]
fn a_copy_of_the_registry_keeps_what_was_registered_before_it() {
    let before = "heron-copper-3141-moss";
    let after = "heron-copper-2718-moss";
    redaction::register_secret_value(before, false);
    let copy = redaction::process_redactor();
    redaction::register_secret_value(after, false);
    assert_eq!(copy.redact_text(&format!("a {before} b")), "a [redacted] b");
    assert_eq!(copy.redact_text(&format!("a {after} b")), format!("a {after} b"), "a later registration");
    assert_eq!(redaction::redact_text(&format!("a {after} b")), "a [redacted] b");
}

#[test]
fn a_short_value_needs_allow_short_and_the_length_counts_utf16_units() {
    // 7 UTF-16 units: not registered without `allowShort`.
    let short = "kq7wxzt";
    redaction::register_secret_value(short, false);
    assert!(!redaction::contains_secret(&format!("seen {short} here")));
    redaction::register_secret_value(short, true);
    assert!(redaction::contains_secret(&format!("seen {short} here")));
    assert_eq!(redaction::redact_text(&format!("seen {short} here")), "seen [redacted] here");

    // 5 chars, but 8 UTF-16 units (JavaScript's `value.length`): registered.
    let wide = "mx\u{1F600}\u{1F601}\u{1F602}";
    assert_eq!(wide.encode_utf16().count(), 8);
    redaction::register_secret_value(wide, false);
    let text = format!("seen {wide} here");
    assert!(redaction::contains_secret(&text));
    assert_eq!(redaction::redact_text(&text), local(&[wide], false, &[]).redact_text(&text));
    // The empty value is never registered.
    redaction::register_secret_value("", true);
    assert!(!redaction::contains_secret("seen  here"));
}

#[test]
fn a_public_value_around_a_registered_value_is_kept() {
    let value = "walrus-amber-5150-pine";
    let public = "builds/walrus-amber-5150-pine/output";
    redaction::register_secret_value(value, false);
    redaction::register_public_values([public]);
    let same = local(&[value], false, &[public]);
    let kept = format!("path {public} done");
    assert_eq!(redaction::redact_text(&kept), same.redact_text(&kept));
    assert!(redaction::redact_text(&kept).contains(public), "{}", redaction::redact_text(&kept));
    let hidden = format!("value {value} done");
    assert_eq!(redaction::redact_text(&hidden), "value [redacted] done");
    assert_eq!(redaction::redact_text(&hidden), same.redact_text(&hidden));
}

#[test]
fn the_json_and_uri_forms_of_a_registered_value_are_hidden_too() {
    let value = "night owl \"heron\" 8086";
    redaction::register_secret_value(value, false);
    let same = local(&[value], false, &[]);
    for text in [
        format!("raw {value} end"),
        "json night owl \\\"heron\\\" 8086 end".to_owned(),
        "uri night%20owl%20%22heron%22%208086 end".to_owned(),
    ] {
        assert_eq!(redaction::redact_text(&text), same.redact_text(&text), "{text}");
        assert!(redaction::contains_secret(&text), "{text}");
    }
}

#[test]
fn the_values_of_a_caller_are_read_before_the_registry_is_locked() {
    // An iterator that redacts while it gives values would wait for ever if the write lock were held during it.
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let values = ["otter-cobalt-2718-fern"].into_iter().inspect(|_| {
            let _ = redaction::redact_text("a probe from inside the iterator");
        });
        redaction::register_secret_values(values, false);
        redaction::register_public_values(["builds/otter-cobalt-2718-fern"].into_iter().inspect(|_| {
            let _ = redaction::contains_secret("a probe from inside the iterator");
        }));
        done.send(()).unwrap();
    });
    finished.recv_timeout(Duration::from_secs(30)).expect("the registration finished");
    assert_eq!(redaction::redact_text("x otter-cobalt-2718-fern y"), "x [redacted] y");
}

#[test]
fn threads_register_and_redact_at_the_same_time() {
    let threads: Vec<_> = (0..8)
        .map(|index| {
            std::thread::spawn(move || {
                let value = format!("lynx-thread-{index}-saffron-{index}{index}");
                for _ in 0..20 {
                    redaction::register_secret_value(&value, false);
                    assert_eq!(redaction::redact_text(&format!("a {value} b")), "a [redacted] b");
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().expect("no thread panicked");
    }
    for index in 0..8 {
        assert!(redaction::contains_secret(&format!("lynx-thread-{index}-saffron-{index}{index}")));
    }
}
