//! `native-runtime.lock.json` as `parseAgentRuntimeLock` (scripts/agent-runtime-lock.ts) gives it: only the keys of
//! the schema, in the schema's order (zod builds its output in shape order; records keep the file's order). The
//! verification key of an installed runtime hashes `JSON.stringify` of a lock entry, so the order must be the same.
use serde_json::{Map, Value};

const TARGETS: [&str; 5] = ["darwin-arm64", "darwin-x64", "linux-x64", "linux-arm64", "win32-x64"];

#[derive(Clone, Copy)]
enum Shape {
    Leaf,
    Record,
    Object(&'static [(&'static str, Shape)]),
    Targets(&'static Shape),
}

const NATIVE_ARTIFACT: Shape = Shape::Object(&[
    ("url", Shape::Leaf),
    ("assetSha256", Shape::Leaf),
    ("downloadBytes", Shape::Leaf),
    ("installedBytes", Shape::Leaf),
    ("executable", Shape::Leaf),
    ("files", Shape::Record),
]);
const NATIVE: Shape = Shape::Object(&[
    ("version", Shape::Leaf),
    ("license", Shape::Leaf),
    ("licenseUrl", Shape::Leaf),
    ("artifacts", Shape::Targets(&NATIVE_ARTIFACT)),
]);
const CODEX_ARTIFACT: Shape = Shape::Object(&[
    ("asset", Shape::Leaf),
    ("assetSha256", Shape::Leaf),
    ("downloadBytes", Shape::Leaf),
    ("installedBytes", Shape::Leaf),
    ("executable", Shape::Leaf),
]);
const CLAUDE_ARTIFACT: Shape = Shape::Object(&[
    ("package", Shape::Leaf),
    ("asset", Shape::Leaf),
    ("assetSha256", Shape::Leaf),
    ("binarySha256", Shape::Leaf),
    ("downloadBytes", Shape::Leaf),
    ("installedBytes", Shape::Leaf),
    ("executable", Shape::Leaf),
    ("platformDirectory", Shape::Leaf),
]);
const BUN_ARTIFACT: Shape = Shape::Object(&[
    ("package", Shape::Leaf),
    ("asset", Shape::Leaf),
    ("assetSha256", Shape::Leaf),
    ("binarySha256", Shape::Leaf),
    ("downloadBytes", Shape::Leaf),
    ("installedBytes", Shape::Leaf),
    ("executable", Shape::Leaf),
]);
const GROK_ARTIFACT: Shape = Shape::Object(&[
    ("asset", Shape::Leaf),
    ("assetSha256", Shape::Leaf),
    ("downloadBytes", Shape::Leaf),
    ("installedBytes", Shape::Leaf),
    ("executable", Shape::Leaf),
    ("platformDirectory", Shape::Leaf),
]);
const CURSOR_ARTIFACT: Shape = Shape::Object(&[
    ("platformDirectory", Shape::Leaf),
    ("architecture", Shape::Leaf),
    ("asset", Shape::Leaf),
    ("assetSha256", Shape::Leaf),
    ("downloadBytes", Shape::Leaf),
    ("installedBytes", Shape::Leaf),
    ("executable", Shape::Leaf),
    ("files", Shape::Record),
]);
const CLINE_ARTIFACT: Shape = Shape::Object(&[
    ("package", Shape::Leaf),
    ("asset", Shape::Leaf),
    ("assetSha256", Shape::Leaf),
    ("binarySha256", Shape::Leaf),
    ("bootstrapSha256", Shape::Leaf),
    ("downloadBytes", Shape::Leaf),
    ("installedBytes", Shape::Leaf),
    ("executable", Shape::Leaf),
]);
const KIMI_ARTIFACT: Shape = Shape::Object(&[
    ("asset", Shape::Leaf),
    ("assetSha256", Shape::Leaf),
    ("downloadBytes", Shape::Leaf),
    ("installedBytes", Shape::Leaf),
    ("executable", Shape::Leaf),
    ("files", Shape::Record),
]);

fn entry_shape(runtime: &str) -> Option<Shape> {
    Some(match runtime {
        "codex" => Shape::Object(&[
            ("repository", Shape::Leaf),
            ("version", Shape::Leaf),
            ("tag", Shape::Leaf),
            ("license", Shape::Leaf),
            ("licenseSha256", Shape::Leaf),
            ("artifacts", Shape::Targets(&CODEX_ARTIFACT)),
        ]),
        "claude" => Shape::Object(&[
            ("registry", Shape::Leaf),
            ("sdkVersion", Shape::Leaf),
            ("version", Shape::Leaf),
            ("license", Shape::Leaf),
            ("licenseSha256", Shape::Leaf),
            ("artifacts", Shape::Targets(&CLAUDE_ARTIFACT)),
        ]),
        "opencode" => Shape::Object(&[
            ("registry", Shape::Leaf),
            ("repository", Shape::Leaf),
            ("version", Shape::Leaf),
            ("license", Shape::Leaf),
            ("licensePackage", Shape::Object(&[("name", Shape::Leaf), ("version", Shape::Leaf)])),
            ("licenseSha256", Shape::Leaf),
            ("artifacts", Shape::Targets(&CLAUDE_ARTIFACT)),
        ]),
        "bun" => Shape::Object(&[
            ("registry", Shape::Leaf),
            ("repository", Shape::Leaf),
            ("version", Shape::Leaf),
            ("tag", Shape::Leaf),
            ("license", Shape::Leaf),
            ("licenseSha256", Shape::Leaf),
            ("artifacts", Shape::Targets(&BUN_ARTIFACT)),
        ]),
        "grok" => Shape::Object(&[
            ("repository", Shape::Leaf),
            ("distribution", Shape::Leaf),
            ("version", Shape::Leaf),
            ("sourceCommit", Shape::Leaf),
            ("license", Shape::Leaf),
            ("licenseSha256", Shape::Leaf),
            ("noticesSha256", Shape::Leaf),
            ("artifacts", Shape::Targets(&GROK_ARTIFACT)),
        ]),
        "cursor" => Shape::Object(&[
            ("registry", Shape::Leaf),
            ("distribution", Shape::Leaf),
            ("version", Shape::Leaf),
            ("license", Shape::Leaf),
            ("licenseUrl", Shape::Leaf),
            ("artifacts", Shape::Targets(&CURSOR_ARTIFACT)),
        ]),
        "cline" => Shape::Object(&[
            ("registry", Shape::Leaf),
            ("repository", Shape::Leaf),
            ("version", Shape::Leaf),
            ("license", Shape::Leaf),
            ("licenseSha256", Shape::Leaf),
            ("artifacts", Shape::Targets(&CLINE_ARTIFACT)),
        ]),
        "kimi" => Shape::Object(&[
            ("repository", Shape::Leaf),
            ("version", Shape::Leaf),
            ("tag", Shape::Leaf),
            ("license", Shape::Leaf),
            ("licenseSha256", Shape::Leaf),
            ("artifacts", Shape::Targets(&KIMI_ARTIFACT)),
        ]),
        "antigravity" | "pi" | "muse" | "devin" | "copilot" | "mistral" => NATIVE,
        _ => return None,
    })
}

fn normalize(value: &Value, shape: Shape, path: &str) -> Result<Value, String> {
    match shape {
        Shape::Leaf => match value {
            Value::String(_) | Value::Number(_) => Ok(value.clone()),
            _ => Err(format!("{path} is missing")),
        },
        Shape::Record => {
            let object = value.as_object().ok_or_else(|| format!("{path} is not an object"))?;
            if !object.values().all(Value::is_string) {
                return Err(format!("{path} has a value that is not text"));
            }
            Ok(value.clone())
        }
        Shape::Object(fields) => {
            let object = value.as_object().ok_or_else(|| format!("{path} is not an object"))?;
            let mut out = Map::new();
            for (name, field) in fields {
                let child = object.get(*name).ok_or_else(|| format!("{path}.{name} is missing"))?;
                out.insert((*name).to_owned(), normalize(child, *field, &format!("{path}.{name}"))?);
            }
            Ok(Value::Object(out))
        }
        Shape::Targets(artifact) => {
            let object = value.as_object().ok_or_else(|| format!("{path} is not an object"))?;
            let mut out = Map::new();
            for target in TARGETS {
                let child = object.get(target).ok_or_else(|| format!("{path}.{target} is missing"))?;
                out.insert(target.to_owned(), normalize(child, *artifact, &format!("{path}.{target}"))?);
            }
            Ok(Value::Object(out))
        }
    }
}

/// The parsed lock: one normalized entry per runtime.
#[derive(Debug, Clone)]
pub struct RuntimeLock {
    entries: Map<String, Value>,
}

impl RuntimeLock {
    /// `parseAgentRuntimeLock(JSON.parse(text))`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
        if value.get("schemaVersion") != Some(&Value::from(1)) {
            return Err("schemaVersion must be 1".to_owned());
        }
        let mut entries = Map::new();
        for runtime in crate::providers::RUNTIMES {
            let shape = entry_shape(runtime).ok_or_else(|| format!("no shape for {runtime}"))?;
            let entry = value.get(runtime).ok_or_else(|| format!("{runtime} is missing"))?;
            entries.insert(runtime.to_owned(), normalize(entry, shape, runtime)?);
        }
        Ok(Self { entries })
    }

    /// The lock of this build (`native-runtime.lock.json` at the repository root).
    pub fn bundled() -> &'static RuntimeLock {
        static LOCK: std::sync::OnceLock<RuntimeLock> = std::sync::OnceLock::new();
        LOCK.get_or_init(|| {
            Self::parse(include_str!("../../../native-runtime.lock.json")).expect("the bundled runtime lock is valid")
        })
    }

    /// The normalized entry of a runtime (`lock[runtime]`).
    pub fn entry(&self, runtime: &str) -> &Value {
        self.entries.get(runtime).unwrap_or(&Value::Null)
    }

    /// A text field of a runtime's entry.
    pub fn text(&self, runtime: &str, field: &str) -> String {
        self.entry(runtime).get(field).and_then(Value::as_str).unwrap_or_default().to_owned()
    }

    /// A target's artifact of a runtime.
    pub fn artifact(&self, runtime: &str, target: &str) -> &Value {
        self.entry(runtime).get("artifacts").and_then(|artifacts| artifacts.get(target)).unwrap_or(&Value::Null)
    }

    /// A text field of a target's artifact.
    pub fn artifact_text(&self, runtime: &str, target: &str, field: &str) -> String {
        self.artifact(runtime, target).get(field).and_then(Value::as_str).unwrap_or_default().to_owned()
    }

    /// A number field of a target's artifact.
    pub fn artifact_number(&self, runtime: &str, target: &str, field: &str) -> u64 {
        self.artifact(runtime, target).get(field).and_then(Value::as_u64).unwrap_or_default()
    }

    /// The `files` record of a target's artifact, in the file's order.
    pub fn artifact_files(&self, runtime: &str, target: &str) -> Vec<(String, String)> {
        self.artifact(runtime, target)
            .get("files")
            .and_then(Value::as_object)
            .map(|files| files.iter().map(|(name, hash)| (name.clone(), hash.as_str().unwrap_or_default().to_owned())).collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_lock_parses_in_schema_order() {
        let lock = RuntimeLock::bundled();
        let keys: Vec<&String> = lock.entry("grok").as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            ["repository", "distribution", "version", "sourceCommit", "license", "licenseSha256", "noticesSha256", "artifacts"]
        );
        let artifact: Vec<&String> = lock.artifact("cursor", "darwin-arm64").as_object().unwrap().keys().collect();
        assert_eq!(artifact[0], "platformDirectory");
        assert!(!lock.text("codex", "version").is_empty());
        assert!(!lock.artifact_files("pi", "linux-x64").is_empty());
    }
}
