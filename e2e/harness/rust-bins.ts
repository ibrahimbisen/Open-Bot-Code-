import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { CARGO_SLOT, CARGO_TARGET, HEAVY_LOCK, REPO } from "./paths";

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

function exe(name: string): string {
  return process.platform === "win32" ? `${name}.exe` : name;
}

export interface CrateBuild {
  crate: string;
  bins: string[];
  ok: boolean;
  ms: number;
  error: string | null;
}

export interface CargoBuild {
  ok: boolean;
  ms: number;
  command: string;
  tail: string;
  crates: CrateBuild[];
}

function firstErrors(output: string): string {
  const lines = output.split("\n");
  const errors = lines.filter((line) => /^error(\[E\d+\])?:/u.test(line)).slice(0, 4);
  return (errors.length > 0 ? errors : lines.slice(-6)).join(" | ").slice(0, 900);
}

export function cargoBuild(binaries: RustBinary[]): CargoBuild {
  const started = Date.now();
  const underLock = Boolean(process.env.HEAVY_LOCK_SLOT);
  const groups = new Map<string, string[]>();
  for (const binary of binaries) groups.set(binary.crate, [...(groups.get(binary.crate) ?? []), binary.name]);
  const crates: CrateBuild[] = [];
  const commands: string[] = [];
  for (const [crate, bins] of groups) {
    const crateStarted = Date.now();
    const args = ["cargo", "build", "--offline", "-p", crate, ...bins.flatMap((bin) => ["--bin", bin])];
    commands.push(args.join(" "));
    const [program = "cargo", ...rest] = underLock ? args : [HEAVY_LOCK, ...args];
    const result = spawnSync(program, rest, {
      cwd: REPO,
      encoding: "utf8",
      // `$OBC/tools/heavy.sh` sets CARGO_TARGET_DIR from its lane: HEAVY_SLOT keeps it on the slot the harness reads.
      env: { ...process.env, CARGO_TARGET_DIR: CARGO_TARGET, HEAVY_SLOT: CARGO_SLOT },
      maxBuffer: 64 << 20,
    });
    const ok = result.status === 0;
    crates.push({
      crate,
      bins,
      ok,
      ms: Date.now() - crateStarted,
      error: ok ? null : firstErrors(`${result.stdout ?? ""}${result.stderr ?? ""}`),
    });
  }
  const failed = crates.filter((entry) => !entry.ok);
  return {
    ok: failed.length === 0,
    ms: Date.now() - started,
    command: `${underLock ? "" : `${HEAVY_LOCK} `}${commands.join(" ; ")}`,
    tail: failed.map((entry) => `${entry.crate}: ${entry.error}`).join("\n"),
    crates,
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
