// Signs (macOS) and checks the Rust helper binaries that `stage-rust-binaries.ts` copied to build/rust-bin.
//
//   bun scripts/sign-rust-binaries.ts [--dir build/rust-bin] [--identity "<name or sha1>" | --adhoc]
//                                     [--entitlements build/entitlements.mac.inherit.plist]
//   bun scripts/sign-rust-binaries.ts --verify [--dir build/rust-bin] [--require-identity]
//
// When is this needed? electron-builder already signs every Mach-O file inside the app (the helpers in
// <resources>/bin too) with the hardened runtime and `entitlementsInherit`, and the notarization of the app covers
// them. Use this script for two other jobs:
//   1. A check of the finished app (`--verify --dir "dist/mac-arm64/OpenBot Code.app/Contents/Resources/bin"`): every
//      helper is signed with the hardened runtime and, with --require-identity, with a real Developer ID. A helper
//      that Apple would reject shows up in minutes, not after the notarization queue. (Do not run --verify on the
//      staging folder before signing: the Rust linker only adds an ad hoc signature without the hardened runtime.)
//   2. Signing helpers that ship outside electron-builder: the Tauri shell sidecars (see crates/tauri-shell/tauri.release.conf.json).
//
// No secret is read from disk. The identity comes from --identity, CODEBOT_RUST_SIGN_IDENTITY or CSC_NAME (the
// name of a certificate that is in the keychain; the release workflow imports it). Without an identity the script
// prints a notice and ends with code 0, unless --require-identity is set. --adhoc signs with "-" (local test only;
// ad hoc binaries cannot be notarized).
//
// Not macOS: the script ends at once with code 0. Windows signing is done by electron-builder / Tauri (signtool) with
// the certificate of the workflow; Linux packages are not signed per file.
import { spawnSync } from "node:child_process";
import { readdirSync, statSync } from "node:fs";
import { join, resolve } from "node:path";

export interface SignOptions {
  /** Certificate name, or "-" for an ad hoc signature. */
  readonly identity: string;
  readonly entitlements?: string | undefined;
}

/** Arguments of `codesign` for one file. A real identity gets a secure timestamp; an ad hoc one cannot. */
export function codesignArgs(file: string, options: SignOptions): string[] {
  const args = ["--force", "--options", "runtime", "--sign", options.identity];
  if (options.identity !== "-") args.push("--timestamp");
  if (options.entitlements) args.push("--entitlements", options.entitlements);
  args.push(file);
  return args;
}

/** What `codesign -dv --verbose=4` prints: the hardened runtime shows as `flags=0x10000(runtime)`. */
export function hardenedRuntimeEnabled(describeOutput: string): boolean {
  return /flags=0x[0-9a-f]+\([^)]*\bruntime\b[^)]*\)/i.test(describeOutput);
}

/** `Signature=adhoc` in the output of `codesign -dv`. */
export function isAdHoc(describeOutput: string): boolean {
  return /Signature=adhoc/i.test(describeOutput);
}

function argument(name: string): string | undefined {
  const index = process.argv.indexOf(name);
  return index >= 0 ? process.argv[index + 1] : undefined;
}

function files(directory: string): string[] {
  return readdirSync(directory)
    .map((name) => join(directory, name))
    .filter((path) => statSync(path).isFile());
}

function run(command: string, args: string[]): { status: number; text: string } {
  const result = spawnSync(command, args, { encoding: "utf8" });
  return { status: result.status ?? 1, text: `${result.stdout}${result.stderr}` };
}

function say(text: string): void {
  process.stdout.write(`${text}\n`);
}

function main(): void {
  if (process.platform !== "darwin") {
    say("sign-rust-binaries: not macOS, nothing to do.");
    return;
  }
  const directory = resolve(argument("--dir") ?? join(import.meta.dirname, "..", "build", "rust-bin"));
  const staged = files(directory);
  if (staged.length === 0) {
    say(`sign-rust-binaries: no files in ${directory}.`);
    return;
  }
  const verify = process.argv.includes("--verify");
  const requireIdentity = process.argv.includes("--require-identity");
  if (!verify) {
    const identity = process.argv.includes("--adhoc")
      ? "-"
      : (argument("--identity") ?? process.env.CODEBOT_RUST_SIGN_IDENTITY ?? process.env.CSC_NAME ?? "");
    if (identity === "") {
      say("sign-rust-binaries: no signing identity (--identity, CODEBOT_RUST_SIGN_IDENTITY or CSC_NAME). Not signed.");
      if (requireIdentity) process.exit(1);
      return;
    }
    const entitlements = resolve(
      argument("--entitlements") ?? join(import.meta.dirname, "..", "build", "entitlements.mac.inherit.plist"),
    );
    for (const file of staged) {
      const result = run("codesign", codesignArgs(file, { identity, entitlements }));
      if (result.status !== 0) {
        process.stderr.write(`sign-rust-binaries: codesign failed for ${file}\n${result.text}`);
        process.exit(1);
      }
      say(`signed ${file}`);
    }
  }
  const problems: string[] = [];
  for (const file of staged) {
    const strict = run("codesign", ["--verify", "--strict", file]);
    if (strict.status !== 0) {
      problems.push(`${file}: not signed or the signature is broken (${strict.text.trim()})`);
      continue;
    }
    const described = run("codesign", ["-dv", "--verbose=4", file]).text;
    if (!hardenedRuntimeEnabled(described)) problems.push(`${file}: hardened runtime is off (notarization needs it)`);
    if (requireIdentity && isAdHoc(described))
      problems.push(`${file}: ad hoc signature (notarization needs a Developer ID)`);
  }
  if (problems.length > 0) {
    process.stderr.write(`sign-rust-binaries: ${problems.length} problem(s)\n${problems.join("\n")}\n`);
    process.exit(1);
  }
  say(`sign-rust-binaries: ${staged.length} file(s) checked.`);
}

if (import.meta.main) main();
