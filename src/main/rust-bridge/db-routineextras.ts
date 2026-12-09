// Routine flow and routine result rows on the Rust `db:routineextras.*` endpoints (CODEBOT_RUST_DB_ROUTINEEXTRAS).
// Rule: database/routine-extras-route.ts.
import { setRoutineExtrasRust } from "../../backend/database/routine-extras-route";
import type { SyncRustDb } from "./db-sync";

export function useRustRoutineExtrasBackend(db: SyncRustDb): void {
  setRoutineExtrasRust({ call: (method, params) => db.call(method, params) });
}
