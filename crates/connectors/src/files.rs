use crate::error::ConnError;
use std::path::Path;

pub fn write_json_atomically(path: &Path, content: &str) -> Result<(), ConnError> {
    if let Some(parent) = path.parent() {
        codebot_services::fsutil::create_dir_private(parent).map_err(|error| ConnError::io(&error, "mkdir", Some(parent)))?;
    }
    codebot_services::fsutil::write_atomically(path, content, false).map_err(|error| ConnError::io(&error, "open", Some(path)))
}

pub fn remove_forced(path: &Path) -> Result<(), ConnError> {
    codebot_services::fsutil::remove_all(path).map_err(|error| ConnError::io(&error, "unlink", Some(path)))
}
