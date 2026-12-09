// CODEBOT_RUST_DB_ROUTINEEXTRAS: the routine flow store and the routine result store run on the Rust database only
// outside TS save steps (same rule as threads-route.ts and mcp-route.ts; lifted when the TS modules that use
// `.connection` are ported).
import { type AreaRust, areaGoesToRust } from "./area-route";
import type { DatabaseCore } from "./database-core";

let rust: AreaRust | null = null;

/** `null` restores the TypeScript implementation everywhere. */
export function setRoutineExtrasRust(next: AreaRust | null): void {
  rust = next;
}

export function routineExtrasGoToRust(core: Pick<DatabaseCore, "connection">): AreaRust | null {
  return areaGoesToRust(rust, core);
}
