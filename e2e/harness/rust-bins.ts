import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { CARGO_TARGET, HEAVY_LOCK, REPO } from "./paths";

export interface RustBinary {
  name: string;
  crate: string;
  override: string;
}

export interface StagedBinary {
  name: string;
  path: string | null;
  builtAt: string | null;
  bytes: number | null;
  sha256: string | null;
}

export const APP_BINARIES: RustBinary[] = [
  { name: "codebot-core", crate: "codebot-core", override: "CODEBOT_RUST_CORE_BIN" },
  { name: "codebot-db-host", crate: "codebot-db", override: "CODEBOT_DB_HOST_BIN" },
  { name: "codebot-main-db", crate: "codebot-db", override: "CODEBOT_MAIN_DB_BIN" },
  { name: "claude-host", crate: "codebot-claude", override: "CODEBOT_CLAUDE_HOST_BIN" },
  { name: "provider-host", crate: "codebot-providers", override: "CODEBOT_PROVIDER_HOST_BIN" },
  { name: "codebot-browser-host", crate: "codebot-browser", override: "CODEBOT_BROWSER_HOST_BIN" },
  { name: "codebot-remote-host", crate: "codebot-remote", override: "CODEBOT_REMOTE_HOST_BIN" },
  { name: "codebot-os-host", crate: "codebot-os", override: "CODEBOT_OS_HOST_BIN" },
  { name: "catalog-probe", crate: "codebot-catalog", override: "CODEBOT_CATALOG_PROBE_BIN" },
  { name: "workflows-probe", crate: "codebot-workflows", override: "CODEBOT_WORKFLOWS_PROBE_BIN" },
];

export const TAURI_SHELL: RustBinary = { name: "codebot-tauri-shell", crate: "codebot-tauri-shell", override: "" };

function exe(name: string): string {
  return process.platform === "win32" ? `${name}.exe` : name;
}

export function cargoBuild(binaries: RustBinary[]): { ok: boolean; ms: number; command: string; tail: string } {
  const started = Date.now();
  const args = ["cargo", "build", "--offline"];
  for (const binary of binaries) args.push("-p", binary.crate, "--bin", binary.name);
  const underLock = Boolean(process.env.HEAVY_LOCK_SLOT);
  const [program = "cargo", ...rest] = underLock ? args : [HEAVY_LOCK, ...args];
  const result = spawnSync(program, rest, {
    cwd: REPO,
    encoding: "utf8",
    env: { ...process.env, CARGO_TARGET_DIR: CARGO_TARGET },
    maxBuffer: 64 << 20,
  });
  const output = `${result.stdout ?? ""}${result.stderr ?? ""}`;
  return {
    ok: result.status === 0,
    ms: Date.now() - started,
    command: `${underLock ? "" : `${HEAVY_LOCK} `}${args.join(" ")}`,
    tail: output.split("\n").slice(-25).join("\n"),
  };
}

function sha256(path: string): string {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

export function stageBinaries(binaries: RustBinary[], folder: string): StagedBinary[] {
  mkdirSync(folder, { recursive: true });
  return binaries.map((binary) => {
    const source = join(CARGO_TARGET, "debug", exe(binary.name));
    if (!existsSync(source)) return { name: binary.name, path: null, builtAt: null, bytes: null, sha256: null };
    const target = join(folder, exe(binary.name));
    copyFileSync(source, target);
    const stat = statSync(source);
    return {
      name: binary.name,
      path: target,
      builtAt: new Date(stat.mtimeMs).toISOString(),
      bytes: stat.size,
      sha256: sha256(target),
    };
  });
}

export function binaryOverrides(staged: StagedBinary[]): Record<string, string> {
  const env: Record<string, string> = {};
  for (const binary of APP_BINARIES) {
    const found = staged.find((entry) => entry.name === binary.name);
    if (found?.path && binary.override) env[binary.override] = found.path;
  }
  return env;
}
