// CODEBOT_RUST_DB_THREADS: the one guard that decides whether a threads method runs on the Rust database or on the
// TypeScript code. Rule "threads go to Rust only outside TS save steps" (status/p4-db.md, main-db-plan.md).
//
// Why the guard looks at `connection.isTransaction`: a TS save step (BEGIN IMMEDIATE on this connection, for example
// `withDatabaseTransaction` or `workflowTransaction`) holds the write lock of codebot.db. A Rust call made inside it
// would use the Rust connection, wait on that lock and fail after busy_timeout (deadlock), and it would also write
// outside the TS save step (so a rollback could not undo it). Inside a save step the TS code runs instead: same file,
// same semantics, and it sees the rows of its own transaction. The rule is lifted when the stores that open those
// save steps (the 44 TS modules that use `.connection`) are ported to Rust.
import type { DatabaseCore } from "./database-core";

export interface ThreadsRust {
  call<T = never>(method: string, params?: unknown): T;
}

let rust: ThreadsRust | null = null;

/** `null` restores the TypeScript implementation everywhere. */
export function setThreadsRust(next: ThreadsRust | null): void {
  rust = next;
}

/** The Rust calls when the threads switch is on AND no TS transaction is open on this connection; else `null`. */
export function threadsGoToRust(core: Pick<DatabaseCore, "connection">): ThreadsRust | null {
  return rust !== null && !core.connection.isTransaction ? rust : null;
}
