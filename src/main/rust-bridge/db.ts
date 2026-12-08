import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import type {
  AgentDatabaseHostMessage,
  AgentDatabaseHostProcess,
} from "../../backend/agent-data/agent-database-protocol";

/** Off by default. Set CODEBOT_RUST_DB=1 to run the shared-data host as the Rust binary `codebot-db-host`. */
export function rustDatabaseHostEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  const value = env.CODEBOT_RUST_DB?.trim().toLowerCase();
  return value === "1" || value === "true" || value === "on";
}

const OUTPUT_TAIL_CHARS = 1_900;

export function resolveRustDatabaseHostBinary(env: NodeJS.ProcessEnv = process.env): string {
  if (env.CODEBOT_DB_HOST_BIN) return env.CODEBOT_DB_HOST_BIN;
  const name = process.platform === "win32" ? "codebot-db-host.exe" : "codebot-db-host";
  const resources = (process as { resourcesPath?: string }).resourcesPath;
  const candidates = [
    ...(resources ? [join(resources, "bin", name)] : []),
    ...(env.CARGO_TARGET_DIR ? [join(env.CARGO_TARGET_DIR, "release", name), join(env.CARGO_TARGET_DIR, "debug", name)] : []),
    join(process.cwd(), "target", "release", name),
    join(process.cwd(), "target", "debug", name),
  ];
  return candidates.find((candidate) => existsSync(candidate)) ?? candidates[0] ?? name;
}

/** Same contract as the utilityProcess host: lines in, lines out, a first `ready` line, kill on a blocked statement. */
export function spawnRustAgentDatabaseHost(binary = resolveRustDatabaseHostBinary()): AgentDatabaseHostProcess {
  const child = spawn(binary, [], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
  let output = "";
  const messageListeners: ((message: AgentDatabaseHostMessage) => void)[] = [];
  child.stderr.on("data", (chunk: Buffer) => {
    output = (output + chunk.toString()).slice(-OUTPUT_TAIL_CHARS);
  });
  child.stdin.on("error", () => {});
  createInterface({ input: child.stdout }).on("line", (line) => {
    let message: AgentDatabaseHostMessage;
    try {
      message = JSON.parse(line);
    } catch {
      return;
    }
    for (const listener of messageListeners) listener(message);
  });
  return {
    send: (request) => {
      child.stdin.write(`${JSON.stringify(request)}\n`);
    },
    onMessage: (listener) => {
      messageListeners.push(listener);
    },
    onExit: (listener) => {
      let reported = false;
      const report = (code: number | null) => {
        if (reported) return;
        reported = true;
        listener(code);
      };
      child.once("exit", report);
      child.once("error", () => report(null));
    },
    recentOutput: () => output.trim(),
    kill: () => {
      child.kill("SIGKILL");
    },
  };
}

/**
 * Off by default. CODEBOT_RUST_MAIN_DB=1 will make Rust the ONLY writer of `codebot.db` (see
 * docs/rust-migration/main-db-plan.md). Nothing in the app reads this yet: the Rust layer (`codebot_db::store`,
 * `schema`, `memory`) is finished and tested, but the bridge endpoints (`db:*` in codebot-core) and the TS
 * `CodeBotDatabase` switch come in the next slice. Never turn it on together with the TS migrator on the same file.
 */
export function rustMainDatabaseEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  const value = env.CODEBOT_RUST_MAIN_DB?.trim().toLowerCase();
  return value === "1" || value === "true" || value === "on";
}
