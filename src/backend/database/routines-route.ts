// CODEBOT_RUST_DB_ROUTINES: the guard that decides whether a routine-store method runs on the Rust database or on the
// TypeScript code. Same rule as threads ("go to Rust only outside TS save steps", see threads-route.ts): a Rust call made
// while this connection holds a write transaction would wait on the lock TS holds, and its write would escape the
// transaction. Inside a transaction the unchanged TS code runs on the same file. Lifted when the stores that open those
// transactions (the TS modules that use `.connection`) are ported.
import type { DatabaseCore } from "./database-core";

export interface RoutinesRust {
  call<T = never>(method: string, params?: unknown): T;
}

let rust: RoutinesRust | null = null;

/** `null` restores the TypeScript implementation everywhere. */
export function setRoutinesRust(next: RoutinesRust | null): void {
  rust = next;
}

/** The Rust calls when the routines switch is on AND no TS transaction is open on this connection; else `null`. */
export function routinesGoToRust(core: Pick<DatabaseCore, "connection">): RoutinesRust | null {
  return rust !== null && !core.connection.isTransaction ? rust : null;
}
