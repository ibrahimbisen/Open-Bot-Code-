// Channel-area rows on the Rust `db:channels.*` endpoints (CODEBOT_RUST_DB_CHANNELS). Rule: database/channels-route.ts.
import { setChannelsRust } from "../../backend/database/channels-route";
import type { SyncRustDb } from "./db-sync";

export function useRustChannelsBackend(db: SyncRustDb): void {
  setChannelsRust({ call: (method, params) => db.call(method, params) });
}
