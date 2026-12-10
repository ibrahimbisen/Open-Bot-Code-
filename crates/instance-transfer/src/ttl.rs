//! The time limits of an upload (`UPLOAD_TTL_MS` in `instance-transfer-service.ts`, `IDLE_TTL_MS` in
//! `instance-transfer-chunks.ts`). A file that a joined server's member uploaded (a `temporary` stage) is dropped
//! 30 minutes after it was staged if it is still staged then: a transfer that was applied or discarded, or one
//! that a later stage of the same owner replaced, is not touched. A file that the user picked on this computer
//! (not `temporary`) never expires.
use std::time::Duration;

/// `UPLOAD_TTL_MS = 30 * 60_000`.
pub const UPLOAD_TTL_MS: u64 = 30 * 60_000;
/// `IDLE_TTL_MS = 30 * 60_000`: how long an unused chunked upload or export is kept (the chunk store of the server
/// refreshes it on each use).
pub const IDLE_TTL_MS: u64 = 30 * 60_000;

pub const UPLOAD_TTL: Duration = Duration::from_millis(UPLOAD_TTL_MS);
