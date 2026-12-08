//! `EXPLORER_LIMITS` from packages/contracts/src/ipc-explorer.ts.
pub const ROOTS: usize = 64;
pub const NAME: usize = 255;
pub const DIRECTORY_PAGE: usize = 1_000;
pub const EDITABLE_BYTES: u64 = 5 * 1_024 * 1_024;
pub const TRUNCATED_BYTES: u64 = 1_024 * 1_024;
pub const PREVIEW_BYTES: u64 = 64 * 1_024 * 1_024;
pub const EXPANDED_DIRECTORIES: usize = 1_000;
pub const CHANGED_PATHS: usize = 400;
pub const GIT_FILES: usize = 5_000;
pub const GIT_COMMIT_FILES: usize = 2_000;
pub const GIT_DIFF_BYTES: usize = 2 * 1_024 * 1_024;
pub const GIT_TEXT: usize = 2_000;
pub const GIT_REFS: usize = 64;
pub const GIT_PARENTS: usize = 16;
