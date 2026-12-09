// Copies the Rust helper binaries next to each other in build/rust-bin so electron-builder can ship them as
// <resources>/bin (see extraResources in electron-builder.yml). The folder is always created: when the Rust flags are
// off (the default) the packaged app simply has an empty bin folder.
//
//   bun scripts/stage-rust-binaries.ts [--profile release|debug] [--target-dir <cargo target dir>]
//                                      [--target <rust triple>] [--build] [--require]
//
// --build runs `cargo build` for every helper first (one `-p <crate> --bin <name>` pair each).
// --target names a Rust target triple (cross build, CI). The binaries are then read from
//   <target dir>/<triple>/<profile>/ and get the file extension of that target (.exe for *-windows-*).
// --require ends with exit code 1 when any helper is missing (the default is a warning, because an empty folder is
// fine while the flags are off; a half-filled folder in a release is not).
//
// The app finds each helper in <resources>/bin by its file name. The names below are the names that the adapters in
// src/main/rust-bridge/*.ts look up (`resolve*Binary`), so a rename needs both sides.
//
// velmd (Velm's board server, flag CODEBOT_VELM, macOS and Windows only) is built in the Velm repository, not in this
// workspace. It is staged only when a source is named:
//   --velmd <file>             a velmd that is already built (env VELMD_BIN)
//   --velm-dir <clone>         the Velm clone (env VELM_DIR); velmd is read from its cargo target dir, and --build
//                              builds it there first (`cargo build -p velmd`, same profile and target)
//   --velm-target-dir <dir>    that clone's cargo target dir (env VELM_CARGO_TARGET_DIR, default <clone>/target)
//   --tauri                    also copy it to build/tauri-bin/velmd-<target triple>[.exe] for the Tauri bundle
//                              (`cargo tauri build --config tauri.release.conf.json --config tauri.velm.conf.json`)
// With a source named, --require also insists on velmd. The host looks for <resources>/bin/velmd first (crate
// codebot-velm-host, `locate.rs`). The Velm web bundle is staged by scripts/stage-velm-web.ts before the renderer
// build: the app serves it under its own origin at /velm/.
import { spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, readdirSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";

export interface RustSidecar {
  /** Cargo package name (`-p`). */
  readonly crate: string;
  /** Binary name (`--bin`), also the file name without extension. */
  readonly bin: string;
  /** Flag or adapter that starts it (documentation). */
  readonly flag: string;
}

/** Helpers the app starts through src/main/rust-bridge (see each adapter's `resolve*Binary`). */
export const RUST_SIDECARS: readonly RustSidecar[] = [
  {
    crate: "codebot-core",
    bin: "codebot-core",
    flag: "CODEBOT_RUST_CORE (also serves services:*, team:*, runtime:*, os:*, catalog:*, workflows:*)",
  },
  { crate: "codebot-claude", bin: "claude-host", flag: "CODEBOT_RUST_CLAUDE" },
  { crate: "codebot-providers", bin: "provider-host", flag: "CODEBOT_RUST_PROVIDERS" },
  { crate: "codebot-remote", bin: "codebot-remote-host", flag: "CODEBOT_RUST_REMOTE" },
  { crate: "codebot-db", bin: "codebot-db-host", flag: "CODEBOT_RUST_DB" },
  { crate: "codebot-db", bin: "codebot-main-db", flag: "CODEBOT_RUST_MAIN_DB" },
  { crate: "codebot-os", bin: "codebot-os-host", flag: "CODEBOT_RUST_OS" },
  { crate: "codebot-browser", bin: "codebot-browser-host", flag: "CODEBOT_RUST_BROWSER" },
  // The catalog asks the core first when it runs; this helper serves it otherwise and is the sync helper of the
  // sync callers (`catalog-sync.ts`).
  { crate: "codebot-catalog", bin: "catalog-probe", flag: "CODEBOT_RUST_CATALOG" },
  // The workflows adapter still spawns its own probe. Drop this line when it uses the shared core connection
  // (the way team.ts and services.ts already do; core registers every workflows:* name).
  { crate: "codebot-workflows", bin: "workflows-probe", flag: "CODEBOT_RUST_WORKFLOWS" },
];

/** True for targets whose executables end in .exe. `platform` is a Node platform name or a Rust target triple. */
export function isWindowsTarget(platform: string): boolean {
  return platform === "win32" || platform.includes("-windows-");
}

export function binaryFileName(bin: string, platform: string = process.platform): string {
  return isWindowsTarget(platform) ? `${bin}.exe` : bin;
}

/** Where cargo puts the binary: `<target dir>/<profile>` or `<target dir>/<triple>/<profile>` for a cross build. */
export function builtBinaryPath(
  targetDir: string,
  profile: string,
  bin: string,
  triple: string | undefined,
  platform: string = process.platform,
): string {
  return join(targetDir, ...(triple ? [triple] : []), profile, binaryFileName(bin, triple ?? platform));
}

export function cargoBuildArgs(
  sidecars: readonly RustSidecar[],
  options: { readonly profile: string; readonly triple?: string | undefined },
): string[] {
  const args = ["build"];
  if (options.profile === "release") args.push("--release");
  else if (options.profile !== "debug") args.push("--profile", options.profile);
  if (options.triple) args.push("--target", options.triple);
  for (const sidecar of sidecars) args.push("-p", sidecar.crate, "--bin", sidecar.bin);
  return args;
}

/** velmd, Velm's board server. Built in the Velm repository (package `velmd` there), started by the core's velm-host. */
export const VELMD: RustSidecar = { crate: "velmd", bin: "velmd", flag: "CODEBOT_VELM (built in the Velm repository)" };

/** Velm runs on macOS and Windows only (codebot-velm-host `os_supported`). `platform`: Node platform or Rust triple. */
export function velmTarget(platform: string): boolean {
  return platform === "darwin" || platform.includes("-apple-darwin") || isWindowsTarget(platform);
}

/** Where velmd comes from: a ready file, or the Velm clone (and its cargo target dir). */
export interface VelmdSource {
  readonly binary?: string | undefined;
  readonly velmDir?: string | undefined;
  readonly targetDir?: string | undefined;
}

/** The velmd file to stage, or null when no source is named (then velmd is not part of this package). */
export function velmdSourcePath(
  source: VelmdSource,
  profile: string,
  triple: string | undefined,
  platform: string = process.platform,
): string | null {
  if (source.binary) return source.binary;
  if (!source.velmDir) return null;
  const targetDir = source.targetDir ?? join(source.velmDir, "target");
  return builtBinaryPath(targetDir, profile, VELMD.bin, triple, platform);
}

/** The name Tauri's `bundle.externalBin` wants in the source tree: `<name>-<target triple>[.exe]`. */
export function tauriSidecarFileName(bin: string, triple: string): string {
  return `${bin}-${triple}${isWindowsTarget(triple) ? ".exe" : ""}`;
}

/** The Rust host triple (`rustc -vV`), for the Tauri file name when no --target is given. */
function hostTriple(): string | null {
  const result = spawnSync("rustc", ["-vV"], { encoding: "utf8" });
  if (result.status !== 0) return null;
  return /^host: (\S+)$/mu.exec(result.stdout)?.[1] ?? null;
}

function argument(name: string): string | undefined {
  const index = process.argv.indexOf(name);
  return index >= 0 ? process.argv[index + 1] : undefined;
}

function copyExecutable(from: string, to: string): void {
  copyFileSync(from, to);
  chmodSync(to, 0o755);
}

/** Stages velmd when a source is named. Returns the missing file, or null. */
function stageVelmd(options: {
  readonly profile: string;
  readonly triple: string | undefined;
  readonly outDir: string;
  readonly tauriDir: string;
}): string | null {
  const velmDir = argument("--velm-dir") ?? process.env.VELM_DIR;
  const source: VelmdSource = {
    binary: argument("--velmd") ?? process.env.VELMD_BIN,
    velmDir: velmDir ? resolve(velmDir) : undefined,
    targetDir: argument("--velm-target-dir") ?? process.env.VELM_CARGO_TARGET_DIR,
  };
  const target = options.triple ?? process.platform;
  const from = velmdSourcePath(source, options.profile, options.triple);
  if (from === null) return null;
  if (!velmTarget(target)) {
    process.stdout.write(`rust-bin: velmd skipped (Velm runs on macOS and Windows only, not ${target})\n`);
    return null;
  }
  if (process.argv.includes("--build") && source.velmDir && !source.binary) {
    const result = spawnSync("cargo", cargoBuildArgs([VELMD], options), {
      cwd: source.velmDir,
      stdio: "inherit",
      env: { ...process.env, CARGO_TARGET_DIR: source.targetDir ?? join(source.velmDir, "target") },
    });
    if (result.status !== 0) process.exit(result.status ?? 1);
  }
  if (!existsSync(from)) return from;
  copyExecutable(from, join(options.outDir, binaryFileName(VELMD.bin, target)));
  if (process.argv.includes("--tauri")) {
    const triple = options.triple ?? hostTriple();
    if (!triple) {
      process.stderr.write("rust-bin: no target triple for the Tauri copy of velmd (pass --target)\n");
      process.exit(1);
    }
    mkdirSync(options.tauriDir, { recursive: true });
    copyExecutable(from, join(options.tauriDir, tauriSidecarFileName(VELMD.bin, triple)));
    process.stdout.write(`tauri-bin: ${readdirSync(options.tauriDir).join(", ")}\n`);
  }
  return null;
}

function main(): void {
  const root = resolve(import.meta.dirname, "..");
  const profile = argument("--profile") ?? "release";
  const triple = argument("--target");
  const targetDir = resolve(argument("--target-dir") ?? process.env.CARGO_TARGET_DIR ?? join(root, "target"));
  const outDir = join(root, "build", "rust-bin");
  const tauriDir = join(root, "build", "tauri-bin");
  if (process.argv.includes("--build")) {
    const result = spawnSync("cargo", cargoBuildArgs(RUST_SIDECARS, { profile, triple }), {
      cwd: root,
      stdio: "inherit",
      env: { ...process.env, CARGO_TARGET_DIR: targetDir },
    });
    if (result.status !== 0) process.exit(result.status ?? 1);
  }
  rmSync(outDir, { recursive: true, force: true });
  rmSync(tauriDir, { recursive: true, force: true });
  mkdirSync(outDir, { recursive: true });
  const missing: string[] = [];
  for (const sidecar of RUST_SIDECARS) {
    const from = builtBinaryPath(targetDir, profile, sidecar.bin, triple);
    if (!existsSync(from)) {
      missing.push(from);
      continue;
    }
    copyExecutable(from, join(outDir, binaryFileName(sidecar.bin, triple ?? process.platform)));
  }
  const missingVelmd = stageVelmd({ profile, triple, outDir, tauriDir });
  if (missingVelmd) missing.push(missingVelmd);
  process.stdout.write(`rust-bin: ${readdirSync(outDir).join(", ") || "(empty)"}\n`);
  if (missing.length > 0) {
    process.stderr.write(`rust-bin: not found (build them or pass --build): ${missing.join(", ")}\n`);
    // An empty folder is fine while the Rust flags are off; a partial release is not.
    if (process.argv.includes("--require")) process.exit(1);
  }
}

if (import.meta.main) main();
