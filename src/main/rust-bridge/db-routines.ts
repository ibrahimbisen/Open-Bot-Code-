// Routine storage on the Rust `db:routines.*` endpoints (CODEBOT_RUST_DB_ROUTINES).
// Rule "outside TS save steps only": see database/routines-route.ts and status/p4-db.md.
import { setRoutinesRust } from "../../backend/database/routines-route";
import type { SyncRustDb } from "./db-sync";

export function useRustRoutinesBackend(db: SyncRustDb): void {
  setRoutinesRust({ call: (method, params) => db.call(method, params) });
}
