#![cfg(unix)]

use codebot_claude::sessions::{SessionPlace, list_sessions, project_dir_name, sanitize_path};
use codebot_claude::slash::{SdkSessions, list_claude_sessions};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/sdk-sessions.json")).unwrap()
}

struct Place {
    root: String,
    real: String,
    long: String,
}

impl Place {
    fn config(&self) -> String {
        format!("{}/config", self.root)
    }

    fn project(&self, rel: &str) -> String {
        let rel = if rel == "long" { self.long.as_str() } else { rel };
        format!("{}/{rel}", self.real)
    }

    fn expand(&self, text: &str) -> String {
        let mut out = text.to_string();
        while let Some(start) = out.find("{folder:") {
            let end = start + out[start..].find('}').unwrap();
            let name = project_dir_name(&self.project(&out[start + 8..end]));
            out.replace_range(start..=end, &format!("{}/projects/{name}", self.config()));
        }
        while let Some(start) = out.find("{prefix:") {
            let end = start + out[start..].find('}').unwrap();
            let name: String = sanitize_path(&self.project(&out[start + 8..end])).chars().take(200).collect();
            out.replace_range(start..=end, &format!("{}/projects/{name}", self.config()));
        }
        while let Some(start) = out.find("{pad:") {
            let end = start + out[start..].find('}').unwrap();
            let count: usize = out[start + 5..end].parse().unwrap();
            let lines: Vec<String> =
                (0..count).map(|n| format!("{{\"type\":\"progress\",\"n\":{n},\"pad\":\"{}\"}}", "p".repeat(60))).collect();
            out.replace_range(start..=end, &lines.join("\n"));
        }
        out.replace("{config}", &self.config()).replace("{real}", &self.real).replace("{root}", &self.root)
    }

    fn placeholders(&self, value: &Value) -> Value {
        serde_json::from_str(&value.to_string().replace(&self.real, "{real}").replace(&self.root, "{root}")).unwrap()
    }
}

fn js_numbers(value: Value) -> Value {
    match value {
        Value::Number(number) => json!(number.as_f64().unwrap()),
        Value::Array(items) => Value::Array(items.into_iter().map(js_numbers).collect()),
        Value::Object(fields) => Value::Object(fields.into_iter().map(|(key, value)| (key, js_numbers(value))).collect()),
        other => other,
    }
}

fn build(place: &Place, entries: &[Value]) {
    for entry in entries {
        let path = place.expand(entry["path"].as_str().unwrap());
        match entry["kind"].as_str().unwrap() {
            "dir" => fs::create_dir_all(&path).unwrap(),
            "link" => {
                fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
                std::os::unix::fs::symlink(entry["target"].as_str().unwrap(), &path).unwrap();
            }
            _ => {
                fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
                fs::write(&path, place.expand(entry["content"].as_str().unwrap())).unwrap();
                let micros = (entry["mtimeMs"].as_f64().unwrap() * 1000.0).round() as u64;
                let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
                file.set_modified(UNIX_EPOCH + Duration::from_micros(micros)).unwrap();
            }
        }
    }
}

#[test]
fn folder_names_match_the_sdk() {
    for case in fixture()["names"].as_array().unwrap() {
        assert_eq!(project_dir_name(case["path"].as_str().unwrap()), case["folder"].as_str().unwrap());
    }
}

#[test]
fn listings_match_the_sdk_and_the_app() {
    let fixture = fixture();
    let dir = tempfile::Builder::new().prefix("claude-sdk-sessions-").tempdir().unwrap();
    let real = fs::canonicalize(dir.path()).unwrap().to_string_lossy().into_owned();
    let length = fixture["realLength"].as_u64().unwrap() as usize;
    let pad = "p".repeat(length.checked_sub(real.len() + 1).filter(|pad| *pad > 0).expect("the temporary folder path is too long"));
    fs::create_dir(dir.path().join(&pad)).unwrap();
    let place = Place {
        root: dir.path().join(&pad).to_string_lossy().into_owned(),
        real: format!("{real}/{pad}"),
        long: fixture["long"].as_str().unwrap().to_string(),
    };
    build(&place, fixture["entries"].as_array().unwrap());
    let home = std::env::var("HOME").unwrap_or_default();
    for (index, run) in fixture["runs"].as_array().unwrap().iter().enumerate() {
        let cwd = place.expand(run["cwd"].as_str().unwrap());
        let limit = run["limit"].as_f64().unwrap();
        let folder = run["folderName"].as_str();
        let config = place.config();
        let sdk_place = SessionPlace::new(Some(&config), &home, folder);
        let rows = list_sessions(&sdk_place, &cwd, limit as usize, 0);
        assert_eq!(js_numbers(place.placeholders(&json!(rows))), js_numbers(run["sdk"].clone()), "run {index}: SDK rows");
        let app = list_claude_sessions(&cwd, &config, limit, &SdkSessions::new(Some(&config), &home, folder));
        assert_eq!(js_numbers(place.placeholders(&json!(app))), js_numbers(run["app"].clone()), "run {index}: app rows");
    }
}
