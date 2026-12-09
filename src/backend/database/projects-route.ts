// CODEBOT_RUST_DB_PROJECTS: the project store and the project chat queries run on the Rust database only outside TS
// save steps (same rule as threads-route.ts and mcp-route.ts; lifted when the TS modules that use `.connection` are ported).
import { type AreaRust, areaGoesToRust } from "./area-route";
import type { DatabaseCore } from "./database-core";

let rust: AreaRust | null = null;

/** `null` restores the TypeScript implementation everywhere. */
export function setProjectsRust(next: AreaRust | null): void {
  rust = next;
}

export function projectsGoToRust(core: Pick<DatabaseCore, "connection">): AreaRust | null {
  return areaGoesToRust(rust, core);
}
