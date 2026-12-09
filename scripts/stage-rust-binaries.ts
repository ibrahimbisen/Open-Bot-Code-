// Copies the Rust sidecar binaries next to each other in build/rust-bin so electron-builder can ship them as
// <resources>/bin (see extraResources in electron-builder.yml). The folder is always created: when the Rust flags are
// off (the default) the packaged app simply has an empty bin folder.
//
//   bun scripts/stage-rust-binaries.ts [--profile release|debug] [--target-dir <cargo target dir>] [--build]
//
// --build runs `cargo build -p codebot-core -p codebot-claude -p codebot-providers --bin ...` first.
import { spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, readdirSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";

/** Binaries the app starts through src/main/rust-bridge (flags CODEBOT_RUST_CORE, _CLAUDE, _PROVIDERS, _REMOTE, _SERVICES). */
export const RUST_SIDECARS = [
  { crate: "codebot-core", bin: "codebot-core" },
  { crate: "codebot-claude", bin: "claude-host" },
  { crate: "codebot-providers", bin: "provider-host" },
  { crate: "codebot-remote", bin: "codebot-remote-host" },
  { crate: "codebot-services", bin: "services-probe" },
] as const;

export function binaryFileName(bin: string, platform: NodeJS.Platform = process.platform): string {
  return platform === "win32" ? `${bin}.exe` : bin;
}

function argument(name: string): string | undefined {
  const index = process.argv.indexOf(name);
  return index >= 0 ? process.argv[index + 1] : undefined;
}

function main(): void {
  const root = resolve(import.meta.dirname, "..");
  const profile = argument("--profile") ?? "release";
  const targetDir = resolve(argument("--target-dir") ?? process.env.CARGO_TARGET_DIR ?? join(root, "target"));
  const outDir = join(root, "build", "rust-bin");
  if (process.argv.includes("--build")) {
    const args = ["build", ...(profile === "release" ? ["--release"] : [])];
    for (const sidecar of RUST_SIDECARS) args.push("-p", sidecar.crate, "--bin", sidecar.bin);
    const result = spawnSync("cargo", args, { cwd: root, stdio: "inherit", env: { ...process.env, CARGO_TARGET_DIR: targetDir } });
    if (result.status !== 0) process.exit(result.status ?? 1);
  }
  rmSync(outDir, { recursive: true, force: true });
  mkdirSync(outDir, { recursive: true });
  const missing: string[] = [];
  for (const sidecar of RUST_SIDECARS) {
    const file = binaryFileName(sidecar.bin);
    const from = join(targetDir, profile, file);
    if (!existsSync(from)) {
      missing.push(from);
      continue;
    }
    const to = join(outDir, file);
    copyFileSync(from, to);
    chmodSync(to, 0o755);
  }
  console.log(`rust-bin: ${readdirSync(outDir).join(", ") || "(empty)"}`);
  if (missing.length > 0) {
    console.warn(`rust-bin: not found (build them or pass --build): ${missing.join(", ")}`);
    // An empty folder is fine while the Rust flags are off; a partial release is not.
    if (process.argv.includes("--require")) process.exit(1);
  }
}

if (import.meta.main) main();
