import { homedir } from "node:os";
import { join, resolve } from "node:path";

export const REPO = resolve(import.meta.dirname, "../..");
export const E2E_OUT = join(REPO, ".codebot-build", "e2e");
export const APP_OUT = join(REPO, "out-e2e-app");
export const VITE_CACHE = join(E2E_OUT, "vite-cache");
// On the OBC-Finish Mac (`$OBC`, set by `tools/env.sh`) the cache, the cargo slot and the lock wrapper live in `$OBC`.
const OBC = process.env.OBC?.trim() || null;
export const CACHE =
  process.env.CODEBOT_E2E_CACHE?.trim() ||
  (OBC ? join(OBC, "cache", "e2e") : join(homedir(), "Developer", ".codebot-e2e-cache"));
/** The cargo slot of `$OBC/tools/heavy.sh` the harness builds into and reads from (`CODEBOT_E2E_CARGO_SLOT`, default 1). */
export const CARGO_SLOT = process.env.CODEBOT_E2E_CARGO_SLOT?.trim() || "1";
export const CARGO_TARGET =
  process.env.CODEBOT_E2E_CARGO_TARGET?.trim() ||
  (OBC ? join(OBC, "target", `slot${CARGO_SLOT}`) : null) ||
  process.env.CARGO_TARGET_DIR?.trim() ||
  join(homedir(), "Developer", ".cargo-target-obc");
export const HEAVY_LOCK =
  process.env.CODEBOT_E2E_HEAVY_LOCK?.trim() ||
  (OBC ? join(OBC, "tools", "heavy.sh") : join(homedir(), "Developer", "heavy-lock.sh"));
export const NODE_BIN = process.execPath;
export const TSX_CLI = join(REPO, "node_modules", "tsx", "dist", "cli.mjs");

export function runFolder(runId: string): string {
  return join(E2E_OUT, "runs", runId);
}
