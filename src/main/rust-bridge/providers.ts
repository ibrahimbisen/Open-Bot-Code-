import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";

/** Off by default. Set CODEBOT_RUST_PROVIDERS=1 to use the Rust provider clients (crate codebot-providers). */
export function rustProvidersEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  const value = env.CODEBOT_RUST_PROVIDERS?.trim().toLowerCase();
  return value === "1" || value === "true" || value === "on";
}

export function resolveProviderProbeBinary(env: NodeJS.ProcessEnv = process.env): string {
  if (env.CODEBOT_PROVIDER_PROBE_BIN) return env.CODEBOT_PROVIDER_PROBE_BIN;
  const name = process.platform === "win32" ? "provider-probe.exe" : "provider-probe";
  const candidates = [
    ...(env.CARGO_TARGET_DIR ? [join(env.CARGO_TARGET_DIR, "release", name), join(env.CARGO_TARGET_DIR, "debug", name)] : []),
    join(process.cwd(), "target", "release", name),
    join(process.cwd(), "target", "debug", name),
  ];
  return candidates.find((candidate) => existsSync(candidate)) ?? candidates[0] ?? name;
}

export interface ProbeTraceLine {
  event?: string;
  method?: string;
  step?: string;
  [key: string]: unknown;
}

/**
 * Runs the scripted conversation with the Rust client and returns its event trace, one object per
 * line. Used to compare against traces from the TypeScript client. This is a probe, not the
 * production path: the long-running IPC to the Rust client comes with the bridge from WP1.
 */
export function runProviderProbe(
  kind: "codex" | "acp",
  executable: string,
  args: readonly string[] = [],
  env: NodeJS.ProcessEnv = process.env,
): Promise<ProbeTraceLine[]> {
  return new Promise((resolve, reject) => {
    const child = spawn(resolveProviderProbeBinary(env), [kind, executable, ...args], { env, windowsHide: true });
    let out = "";
    child.stdout.on("data", (chunk: Buffer) => {
      out += chunk.toString("utf8");
    });
    child.once("error", reject);
    child.once("close", (code) => {
      if (code !== 0) return reject(new Error(`provider-probe exited with code ${code}.`));
      resolve(
        out
          .split("\n")
          .filter((line) => line.trim() !== "")
          .map((line) => JSON.parse(line) as ProbeTraceLine),
      );
    });
  });
}
