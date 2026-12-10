import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { CARGO_TARGET, REPO } from "./paths";
import type { Json } from "./scenario";

const SHELL_NAME = process.platform === "win32" ? "codebot-tauri-shell.exe" : "codebot-tauri-shell";
export const BUILT_SHELL = join(CARGO_TARGET, "debug", SHELL_NAME);
export const KEPT_SHELL = join(REPO, ".codebot-build", "e2e", "shell-bin", SHELL_NAME);
export const SHELL_BINARY =
  process.env.CODEBOT_E2E_SHELL_BIN ?? (existsSync(BUILT_SHELL) || !existsSync(KEPT_SHELL) ? BUILT_SHELL : KEPT_SHELL);
export const SHELL_PAGE_DIST = join(REPO, "crates", "tauri-shell", "web", "dist", "index.html");
export const SHELL_OWNER = "CORE3 (Tauri shell)";

export interface ShellCheck {
  id: string;
  title: string;
  ok: boolean;
  detail: string;
}

export interface ShellSamples {
  count: number;
  types: string[];
  shellAsnAfterMs: number | null;
  shellWasFront: number;
  frontChanged: boolean;
  windowsSeen: number;
  windowsOnScreen: number;
}

export interface ShellQuit {
  exitedOnTerm: boolean;
  ms: number | null;
  exit: string | null;
  leftovers: string[];
  webkitStarted: number;
  webkitLeft: number;
}

export interface ShellResult {
  status: "pass" | "fail" | "blocked" | "missing";
  owner: string;
  startedAt: string;
  ms: number;
  binary: {
    path: string;
    builtAt: string | null;
    bytes: number | null;
    sha256: string | null;
    pageBuiltAt: string | null;
  };
  mode: string;
  checks: ShellCheck[];
  page: Json;
  hello: Json;
  samples: ShellSamples | null;
  quit: ShellQuit | null;
  egressBlocked: string[];
  error: string | null;
}

export function shellFolder(runDir: string): string {
  return join(runDir, "shell");
}

export function readShellResult(runDir: string): ShellResult | null {
  const path = join(shellFolder(runDir), "result.json");
  return existsSync(path) ? JSON.parse(readFileSync(path, "utf8")) : null;
}

export function shellMarkdown(result: ShellResult): string[] {
  const lines = ["## Tauri shell (test mode)", ""];
  lines.push(
    `\`codebot-tauri-shell\` (debug, built ${result.binary.builtAt ?? "unknown"}; page bundle ${result.binary.pageBuiltAt ?? "unknown"}), \`CODEBOT_SHELL_TEST=1\`, \`SPIKE_MODE=${result.mode}\`, temp HOME and \`CODEBOT_USER_DATA\`, egress contained. Status: **${result.status}** (owner ${result.owner}).`,
    "",
  );
  if (result.error) lines.push(`Error: ${result.error}`, "");
  if (result.status === "pass" || result.status === "fail")
    lines.push(`Hosts the egress proxy refused: ${result.egressBlocked.join(", ") || "none"}.`, "");
  if (result.checks.length > 0) {
    lines.push("| check | result | detail |", "|---|---|---|");
    for (const check of result.checks)
      lines.push(`| ${check.title} | ${check.ok ? "ok" : "FAIL"} | ${check.detail.replaceAll("|", "/")} |`);
    lines.push("");
  }
  return lines;
}

/**
 * macOS: the shell runs under `sandbox-exec` with a profile that refuses every outbound IP connection except loopback.
 * Some Rust HTTP clients ignore the proxy variables on purpose (`.no_proxy()`, as Node's fetch without
 * `NODE_USE_ENV_PROXY`), so the egress proxy alone does not keep them in (run tp5: the shell downloaded bun from
 * registry.npmjs.org). Unix sockets and the loopback stay open; children (velmd, the test Chrome) inherit it.
 * `CODEBOT_E2E_NO_SANDBOX=1` turns it off.
 */
export const LOOPBACK_ONLY_PROFILE =
  '(version 1)(allow default)(deny network-outbound (remote ip))(allow network-outbound (remote ip "localhost:*"))';

export function shellCommand(
  binary: string,
  options: { sandbox: boolean } = { sandbox: true },
): { file: string; args: string[]; sandboxed: boolean } {
  if (options.sandbox && process.platform === "darwin" && process.env.CODEBOT_E2E_NO_SANDBOX !== "1")
    return { file: "/usr/bin/sandbox-exec", args: ["-p", LOOPBACK_ONLY_PROFILE, binary], sandboxed: true };
  return { file: binary, args: [], sandboxed: false };
}
