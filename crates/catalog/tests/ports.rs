use codebot_catalog::collate::LocaleCollator;
use codebot_catalog::{agents, is_js_space, js_number, js_ordered, nodepath, password, skills};
use serde_json::{Value, json};
use std::path::PathBuf;

fn recorded() -> Value {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/node-recorded.json");
    serde_json::from_str(&std::fs::read_to_string(file).expect("read recorded data")).expect("json")
}

fn texts(value: &Value) -> Vec<String> {
    value.as_array().expect("array").iter().map(|item| item.as_str().expect("string").to_owned()).collect()
}

#[test]
fn numbers_match_node() {
    let data = recorded();
    let mut problems = Vec::new();
    for case in data["numbers"].as_array().expect("numbers") {
        let text = case["text"].as_str().expect("text");
        let expected = case["value"].as_str().expect("value");
        let got = js_number(text);
        let same = match expected {
            "NaN" => got.is_nan(),
            "-0" => got == 0.0 && got.is_sign_negative(),
            "Infinity" => got == f64::INFINITY,
            "-Infinity" => got == f64::NEG_INFINITY,
            other => other.parse::<f64>().is_ok_and(|value| value.to_bits() == got.to_bits()),
        };
        if !same {
            problems.push(format!("{text:?}: node {expected}, rust {got}"));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn path_joins_match_node() {
    let data = recorded();
    let mut problems = Vec::new();
    for case in data["joins"].as_array().expect("joins") {
        let parts = texts(&case["parts"]);
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        let posix = nodepath::posix_join(&parts);
        let win32 = nodepath::win32_join(&parts);
        if posix != case["posix"].as_str().expect("posix") {
            problems.push(format!("posix {parts:?}: node {}, rust {posix:?}", case["posix"]));
        }
        if win32 != case["win32"].as_str().expect("win32") {
            problems.push(format!("win32 {parts:?}: node {}, rust {win32:?}", case["win32"]));
        }
    }
    for case in data["normalizes"].as_array().expect("normalizes") {
        let path = case["path"].as_str().expect("path");
        let posix = nodepath::posix_normalize(path);
        let win32 = nodepath::win32_normalize(path);
        if posix != case["posix"].as_str().expect("posix") {
            problems.push(format!("posix normalize {path:?}: node {}, rust {posix:?}", case["posix"]));
        }
        if win32 != case["win32"].as_str().expect("win32") {
            problems.push(format!("win32 normalize {path:?}: node {}, rust {win32:?}", case["win32"]));
        }
    }
    assert!(problems.is_empty(), "{} differences:\n{}", problems.len(), problems.join("\n"));
}

#[test]
fn platform_join_uses_the_platform_rules() {
    let joined = nodepath::join(&["a/b/..", "op"]);
    if cfg!(windows) {
        assert_eq!(joined, "a\\op");
    } else {
        assert_eq!(joined, "a/op");
    }
}

#[test]
fn collation_matches_node_for_each_locale() {
    let data = recorded();
    let words = texts(&data["words"]);
    let mut problems = Vec::new();
    for case in data["collation"].as_array().expect("collation") {
        let expected = texts(&case["sorted"]);
        for locale in [case["locale"].as_str().expect("locale"), case["resolved"].as_str().expect("resolved")] {
            let collator = LocaleCollator::new(Some(locale));
            let mut sorted = words.clone();
            sorted.sort_by(|a, b| collator.compare(a, b));
            if sorted != expected {
                problems.push(format!("{locale}:\n  node {expected:?}\n  rust {sorted:?}"));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn unknown_locales_use_the_root_order() {
    let words = ["b", "A", "a", "\u{e4}", "z"];
    let root = LocaleCollator::new(None);
    for locale in [Some("not a locale"), Some(""), None] {
        let collator = LocaleCollator::new(locale);
        let mut sorted = words.to_vec();
        sorted.sort_by(|a, b| collator.compare(a, b));
        let mut expected = words.to_vec();
        expected.sort_by(|a, b| root.compare(a, b));
        assert_eq!(sorted, expected);
        assert_eq!(sorted, ["a", "A", "\u{e4}", "b", "z"]);
    }
}

#[test]
fn js_space_set_matches_ecmascript() {
    for c in ['\t', '\n', '\u{0B}', '\u{0C}', '\r', ' ', '\u{A0}', '\u{1680}', '\u{2000}', '\u{200A}', '\u{2028}', '\u{2029}', '\u{202F}', '\u{205F}', '\u{3000}', '\u{FEFF}'] {
        assert!(is_js_space(c), "{c:?} is JS white space");
    }
    for c in ['\u{85}', '\u{180E}', '\u{200B}', '\u{1C}', 'a', '\u{0}'] {
        assert!(!is_js_space(c), "{c:?} is not JS white space");
    }
    assert_eq!(skills::js_trim("\u{FEFF} a \u{3000}"), "a");
    assert_eq!(skills::js_trim("\u{85}a\u{85}"), "\u{85}a\u{85}");
}

#[test]
fn object_keys_follow_js_order() {
    let value = json!({ "b": 1, "10": 2, "a": 3, "2": 4, "007": 5, "-1": 6, "4294967294": 7, "4294967295": 8, "0": 9 });
    let keys: Vec<&str> = js_ordered(value.as_object().expect("object")).into_iter().map(|(key, _)| key).collect();
    let mut others: Vec<&str> = value.as_object().expect("object").keys().map(String::as_str).filter(|key| !["0", "2", "10", "4294967294"].contains(key)).collect();
    let mut expected = vec!["0", "2", "10", "4294967294"];
    expected.append(&mut others);
    assert_eq!(keys, expected);
}

#[test]
fn timezones_follow_intl() {
    for zone in ["America/New_York", "america/NEW_york", "UTC", "Etc/GMT-14", "US/Pacific-New", "SystemV/AST4ADT", "ACT", "+05:30", "-0800", "+23", "\u{2212}01:00"] {
        assert!(agents::valid_timezone(zone), "{zone} is accepted");
    }
    for zone in ["", "Mars/Base", "Etc/GMT+13", "+24:00", "+5", "+05:60", "05:00", "UTC ", "Local", "Factory", "+\u{0660}5"] {
        assert!(!agents::valid_timezone(zone), "{zone} is refused");
    }
}

#[test]
fn timezones_match_node() {
    let data = recorded();
    let cases = data["timezones"].as_array().expect("timezones");
    let mut problems = Vec::new();
    for case in cases {
        let name = case["name"].as_str().expect("name");
        let accepted = case["accepted"].as_bool().expect("accepted");
        if agents::valid_timezone(name) != accepted {
            problems.push(format!("{name:?}: node {accepted}, rust {}", !accepted));
        }
    }
    let names: std::collections::HashSet<&str> = cases.iter().filter_map(|case| case["name"].as_str()).collect();
    for zone in chrono_tz::TZ_VARIANTS {
        if !names.contains(zone.name()) {
            problems.push(format!("{} is not in the recorded data", zone.name()));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn interval_anchors_follow_date_parse() {
    let data = recorded();
    let mut problems = Vec::new();
    for case in data["anchors"].as_array().expect("anchors") {
        let text = case["text"].as_str().expect("text");
        let valid = case["valid"].as_bool().expect("valid");
        let schedule = json!({ "kind": "interval", "amount": 2, "unit": "hours", "anchorAt": text });
        if agents::is_released_routine_schedule(&schedule) != valid {
            problems.push(format!("{text:?}: node {valid}"));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn proton_parsers_handle_odd_shapes() {
    assert_eq!(password::proton_vault_names(r#"{"vaults":[{"name":"A"},{"title":"B"}]}"#).expect("names"), ["A", "B"]);
    assert_eq!(password::proton_vault_names("[]").expect("names"), Vec::<String>::new());
    assert!(password::proton_vault_names("{").is_err());
    assert_eq!(password::proton_vault_share_ids(r#"[{"share_id":"a=b-c_d"},{"share_id":"bad/id"}]"#).expect("ids"), ["a=b-c_d"]);
    assert_eq!(password::proton_created_access_key("token pst_a::b").as_deref(), Some("pst_a::b"));
    assert_eq!(password::proton_created_access_key(r#"{"token":"pst_x::y"}"#).as_deref(), Some("pst_x::y"));
    assert_eq!(password::proton_created_access_key("none"), None);
    assert!(password::proton_item_active(None));
    assert!(password::proton_item_active(Some(&json!("Active"))));
    assert!(!password::proton_item_active(Some(&json!("Trashed"))));
    assert!(!password::proton_item_active(Some(&json!(false))));
    let view = json!({ "item": { "content": { "content": { "Login": { "email": "me@x.com", "urls": ["https://x.com"], "totp_uri": "" } } } } });
    let details = password::proton_login_details(&view);
    assert_eq!(details.username.as_deref(), Some("me@x.com"));
    assert_eq!(details.urls, ["https://x.com"]);
    assert!(!details.has_totp);
    assert_eq!(password::proton_login_password(&json!({ "a": [{ "password": "p1" }] })).as_deref(), Some("p1"));
    assert_eq!(password::proton_login_password(&json!({ "password": 5 })), None);
}
