//! One preference file of this module, kept like a `PreferenceStore` of src/main/preference-file.ts (the reply rule
//! store of reply-rule-preference-store.ts follows the same rules): the file is read at the first use and then kept; a
//! missing file and a file that is not JSON keep the default, content that the decoder refuses keeps the default, and
//! every other read error is the call's error (the Electron app stops its start then; here the next call reads again).
//! A change writes `{version: 1, ...value}` and a line end atomically, one write at a time, and the kept value changes
//! only after the write.
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde_json::Value;

use super::fail::Outcome;
use super::files::{self, Text};
use crate::app_prefs::{Kind, file_text};

pub struct FileStore {
    kind: &'static Kind,
    path: PathBuf,
    kept: Mutex<Option<Value>>,
    writes: Mutex<()>,
}

impl FileStore {
    pub fn new(kind: &'static Kind, folder: &Path) -> Self {
        Self { kind, path: folder.join(kind.file), kept: Mutex::new(None), writes: Mutex::new(()) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// `get()`: the kept value (blocking: the first call reads the file).
    pub fn get(&self) -> Outcome<Value> {
        let mut slot = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(value) = slot.as_ref() {
            return Ok(value.clone());
        }
        let default = (self.kind.default)();
        let value = match files::read_text(&self.path) {
            Text::Missing => default,
            Text::Failed(failure) => return Err(failure),
            Text::Read(text) => match codebot_bridge::line_json::parse_value(text.as_bytes()) {
                Ok(parsed) => (self.kind.decode)(&parsed).unwrap_or(default),
                Err(_) => default,
            },
        };
        *slot = Some(value.clone());
        Ok(value)
    }

    /// `set(value)`: writes the checked value, keeps it and gives it back (blocking).
    pub fn set(&self, value: Value) -> Outcome<Value> {
        let _one_at_a_time = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        files::write_atomically(&self.path, file_text(1, &value).as_bytes())?;
        *self.kept.lock().unwrap_or_else(PoisonError::into_inner) = Some(value.clone());
        Ok(value)
    }
}
