// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: JSON from the Rust host and the platform has no static type; the endpoint decoders check the shape.
// biome-ignore-all lint/plugin: generic JSON carrier of the Rust bridge; callers decode the payload.
import { type ChildProcessWithoutNullStreams, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { onJsonLines } from "./json-lines";

/** Off by default. Set CODEBOT_RUST_OS=1 to route OS services (secrets, notifications, idle, launcher, resource) to `codebot-os-host`. */
/** @public Not called yet: the Rust bridge keeps it for the probe and wiring work. */
export function rustOsEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  const value = env.CODEBOT_RUST_OS?.trim().toLowerCase();
  return value === "1" || value === "true" || value === "on";
}

export function resolveOsHostBinary(env: NodeJS.ProcessEnv = process.env): string {
  if (env.CODEBOT_OS_HOST_BIN) return env.CODEBOT_OS_HOST_BIN;
  const name = process.platform === "win32" ? "codebot-os-host.exe" : "codebot-os-host";
  const resources = (process as { resourcesPath?: string }).resourcesPath;
  const candidates = [
    ...(resources ? [join(resources, "bin", name)] : []),
    ...(env.CARGO_TARGET_DIR
      ? [join(env.CARGO_TARGET_DIR, "release", name), join(env.CARGO_TARGET_DIR, "debug", name)]
      : []),
    join(process.cwd(), "target", "release", name),
    join(process.cwd(), "target", "debug", name),
  ];
  return candidates.find((candidate) => existsSync(candidate)) ?? candidates[0] ?? name;
}

/** Same shapes as src/main/process-launcher-protocol.ts, with `data` as base64 text (line JSON carrier). */
export type OsLauncherRequest =
  | {
      kind: "spawn";
      id: number;
      command: string;
      args: readonly string[];
      cwd: string | undefined;
      env: Readonly<Record<string, string>>;
      group?: boolean;
    }
  | { kind: "stdin"; id: number; data: string }
  | { kind: "stdin-end"; id: number }
  | { kind: "kill"; id: number; signal?: string }
  | { kind: "kill-tree"; id: number };

export type OsLauncherEvent =
  | { kind: "ready" }
  | { kind: "stdout" | "stderr"; id: number; data: string }
  | { kind: "error"; id: number; message: string; code: string | null; spawnFailed: boolean }
  | { kind: "exit"; id: number; code: number | null; signal: string | null };

export interface OsProcessInfo {
  pid: number;
  ppid: number;
  rssKb: number;
  cpuSeconds: number;
  command: string;
}

class OsHostError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

interface Reply {
  id: number;
  ok: boolean;
  result?: unknown;
  error?: { code: string; message: string };
}

/** One long-lived `codebot-os-host` child speaking line JSON. Methods are listed in crates/os/src/host.rs. */
export class RustOsHost {
  readonly #child: ChildProcessWithoutNullStreams;
  readonly #pending = new Map<number, { resolve: (value: unknown) => void; reject: (error: Error) => void }>();
  readonly #launcherListeners: ((event: OsLauncherEvent) => void)[] = [];
  #next = 1;

  constructor(binary = resolveOsHostBinary()) {
    this.#child = spawn(binary, [], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
    this.#child.stdin.on("error", () => {});
    this.#child.stderr.on("data", () => {});
    // Not node:readline: it also ends a line at U+2028/U+2029, which serde_json writes raw (a process command line).
    onJsonLines(this.#child.stdout, (line) => {
      let message: Reply & { event?: string; payload?: OsLauncherEvent };
      try {
        message = JSON.parse(line);
      } catch {
        return;
      }
      if (message.event === "launcher" && message.payload) {
        for (const listener of this.#launcherListeners) listener(message.payload);
        return;
      }
      const waiter = this.#pending.get(message.id);
      if (!waiter) return;
      this.#pending.delete(message.id);
      if (message.ok) waiter.resolve(message.result);
      else waiter.reject(new OsHostError(message.error?.code ?? "INTERNAL", message.error?.message ?? "failed"));
    });
    this.#child.once("exit", () => {
      for (const waiter of this.#pending.values()) waiter.reject(new OsHostError("EXITED", "codebot-os-host exited"));
      this.#pending.clear();
    });
  }

  call<T = unknown>(method: string, params: Record<string, unknown> = {}): Promise<T> {
    const id = this.#next++;
    return new Promise<T>((resolve, reject) => {
      this.#pending.set(id, { resolve: resolve as (value: unknown) => void, reject });
      this.#child.stdin.write(`${JSON.stringify({ id, method, params })}\n`);
    });
  }

  onLauncherEvent(listener: (event: OsLauncherEvent) => void): void {
    this.#launcherListeners.push(listener);
  }

  launcher(request: OsLauncherRequest): Promise<void> {
    return this.call("launcher.request", request as unknown as Record<string, unknown>).then(() => undefined);
  }

  /** secret-storage-cipher.ts "obk1" blobs (base64). */
  keyFileEncrypt(userData: string, value: string): Promise<{ blob: string }> {
    return this.call("secrets.keyFile.encrypt", { userData, value });
  }
  keyFileDecrypt(userData: string, blob: string): Promise<{ value: string }> {
    return this.call("secrets.keyFile.decrypt", { userData, blob });
  }
  /** New Rust-owned secrets in the system keyring; pick your own `service`. */
  keyringSet(service: string, account: string, value: string): Promise<null> {
    return this.call("secrets.keyring.set", { service, account, value });
  }
  keyringGet(service: string, account: string): Promise<{ value: string | null }> {
    return this.call("secrets.keyring.get", { service, account });
  }
  keyringDelete(service: string, account: string): Promise<{ deleted: boolean }> {
    return this.call("secrets.keyring.delete", { service, account });
  }
  notify(title: string, body: string, silent = false): Promise<null> {
    return this.call("notify.show", { title, body, silent });
  }
  idleSeconds(): Promise<{ seconds: number }> {
    return this.call("idle.seconds");
  }
  listProcesses(): Promise<{ processes: OsProcessInfo[] }> {
    return this.call("resource.processes");
  }

  close(): void {
    this.#child.stdin.end();
    setTimeout(() => this.#child.kill(), 10_000).unref();
  }
}
