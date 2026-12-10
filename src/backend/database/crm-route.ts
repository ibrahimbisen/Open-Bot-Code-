// CODEBOT_RUST_DB_CRM: the CRM store, its source store and its agent view run their statements on the Rust database
// only outside TS save steps (same rule as threads-route.ts and messaging-route.ts). The writes of the CRM run inside
// `CrmStore.transaction`, so they stay on TS until the CRM rules move to Rust (crates/db/src/crm.rs, p4-db.md "CRM").
import { type AreaRust, areaGoesToRust } from "./area-route";
import type { DatabaseCore } from "./database-core";

let rust: AreaRust | null = null;

/** `null` restores the TypeScript implementation everywhere. */
export function setCrmRust(next: AreaRust | null): void {
  rust = next;
}

export function crmGoesToRust(core: Pick<DatabaseCore, "connection">): AreaRust | null {
  return areaGoesToRust(rust, core);
}
