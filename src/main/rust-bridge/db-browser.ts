// Browser profile and proxy rows on the Rust `db:browser.*` endpoints (CODEBOT_RUST_DB_BROWSER). Rule: database/browser-route.ts.
import { setBrowserRust } from "../../backend/database/browser-route";
import type { SyncRustDb } from "./db-sync";

export function useRustBrowserBackend(db: SyncRustDb): void {
  setBrowserRust({ call: (method, params) => db.call(method, params) });
}
