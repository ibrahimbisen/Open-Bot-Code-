import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";

/** Off by default. Set CODEBOT_RUST_CLAUDE=1 to use the Rust Claude client (crate codebot-claude). */
export function rustClaudeEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  const value = env.CODEBOT_RUST_CLAUDE?.trim().toLowerCase();
  return value === "1" || value === "true" || value === "on";
}

export function resolveClaudeProbeBinary(env: NodeJS.ProcessEnv = process.env): string {
  if (env.CODEBOT_CLAUDE_PROBE_BIN) return env.CODEBOT_CLAUDE_PROBE_BIN;
  const name = process.platform === "win32" ? "claude-probe.exe" : "claude-probe";
  const candidates = [
    ...(env.CARGO_TARGET_DIR ? [join(env.CARGO_TARGET_DIR, "release", name), join(env.CARGO_TARGET_DIR, "debug", name)] : []),
    join(process.cwd(), "target", "release", name),
    join(process.cwd(), "target", "debug", name),
  ];
  return candidates.find((candidate) => existsSync(candidate)) ?? candidates[0] ?? name;
}

/** Runs one probe scenario (see crates/claude/src/scenarios.rs) and writes the wire trace to outDir. */
export function runClaudeProbe(
  scenario: string,
  outDir: string,
  claudeExecutable = "claude",
  env: NodeJS.ProcessEnv = process.env,
): Promise<string> {
  return new Promise((resolve, reject) => {
    const child = spawn(resolveClaudeProbeBinary(env), ["run", scenario, "--out", outDir, "--exe", claudeExecutable], {
      env,
      windowsHide: true,
    });
    let out = "";
    child.stdout.on("data", (chunk: Buffer) => {
      out += chunk.toString("utf8");
    });
    child.once("error", reject);
    child.once("close", (code) => (code === 0 ? resolve(out) : reject(new Error(`claude-probe exited with code ${code}: ${out}`))));
  });
}
