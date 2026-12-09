import { homedir } from "node:os";
import { join, resolve } from "node:path";

export const REPO = resolve(import.meta.dirname, "../..");
export const E2E_OUT = join(REPO, ".codebot-build", "e2e");
export const APP_OUT = join(REPO, "out-e2e-app");
export const VITE_CACHE = join(E2E_OUT, "vite-cache");
export const CACHE = process.env.CODEBOT_E2E_CACHE?.trim() || join(homedir(), "Developer", ".codebot-e2e-cache");
export const CARGO_TARGET = process.env.CARGO_TARGET_DIR?.trim() || join(homedir(), "Developer", ".cargo-target-obc");
export const HEAVY_LOCK = process.env.CODEBOT_E2E_HEAVY_LOCK?.trim() || join(homedir(), "Developer", "heavy-lock.sh");
export const NODE_BIN = process.execPath;
export const TSX_CLI = join(REPO, "node_modules", "tsx", "dist", "cli.mjs");

export function runFolder(runId: string): string {
  return join(E2E_OUT, "runs", runId);
}
