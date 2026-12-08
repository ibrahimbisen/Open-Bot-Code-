//! Wire trace in the golden format: one `{"d":"in"|"out"|"args","l":"<line>"}` per line.
use std::{io::Write, path::Path, sync::Mutex};

pub struct TraceSink(Mutex<std::fs::File>);

impl TraceSink {
    pub fn create(path: &Path) -> std::io::Result<Self> {
        Ok(Self(Mutex::new(std::fs::File::create(path)?)))
    }
    pub fn append(path: &Path) -> std::io::Result<Self> {
        Ok(Self(Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(path)?)))
    }
    pub fn record(&self, dir: &str, line: &str) {
        let v = serde_json::json!({"d": dir, "l": line});
        if let Ok(mut f) = self.0.lock() {
            let _ = writeln!(f, "{v}");
        }
    }
}
