// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON from the Rust helper; the typed wrappers name the shape the fixtures pin.
// biome-ignore-all lint/plugin: the request method is generic JSON in and out, like RustBridgeClient.request.
import { type ChildProcessWithoutNullStreams, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";

/** Off by default. Set CODEBOT_RUST_SERVICES=1 to use the Rust skill state, custom agent, Bitwarden CLI, local model server and connector code (crate codebot-services). */
export function rustServicesEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  const value = env.CODEBOT_RUST_SERVICES?.trim().toLowerCase();
  return value === "1" || value === "true" || value === "on";
}

export function resolveServicesProbeBinary(env: NodeJS.ProcessEnv = process.env): string {
  if (env.CODEBOT_SERVICES_PROBE_BIN) return env.CODEBOT_SERVICES_PROBE_BIN;
  const name = process.platform === "win32" ? "services-probe.exe" : "services-probe";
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

export class RustServicesError extends Error {
  constructor(
    readonly code: number,
    message: string,
  ) {
    super(message);
  }
}

interface Pending {
  resolve: (value: unknown) => void;
  reject: (error: Error) => void;
}

/**
 * Long-lived `services-probe` child. Same request and reply shapes as the `svc-*` conformance fixtures.
 * Once the methods are registered in `codebot-core`, `RustBridgeClient.request` replaces this class.
 */
export class RustServicesClient {
  readonly #child: ChildProcessWithoutNullStreams;
  readonly #pending = new Map<number, Pending>();
  #nextId = 1;
  #closed = false;

  constructor(binary = resolveServicesProbeBinary()) {
    this.#child = spawn(binary, [], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
    this.#child.stdin.on("error", () => {});
    this.#child.stderr.resume();
    createInterface({ input: this.#child.stdout }).on("line", (line) => this.#onLine(line));
    const fail = () => {
      this.#closed = true;
      for (const [, pending] of this.#pending) pending.reject(new Error("The services helper stopped."));
      this.#pending.clear();
    };
    this.#child.once("exit", fail);
    this.#child.once("error", fail);
  }

  request(method: `services:${string}`, params: unknown): Promise<unknown> {
    if (this.#closed) return Promise.reject(new Error("The services helper is not running."));
    const id = this.#nextId++;
    return new Promise((resolve, reject) => {
      this.#pending.set(id, { resolve, reject });
      this.#child.stdin.write(`${JSON.stringify({ id, method, params })}\n`);
    });
  }

  stop(): void {
    this.#closed = true;
    this.#child.kill();
  }

  #onLine(line: string): void {
    let message: { id?: number; result?: unknown; error?: { code: number; message: string } };
    try {
      message = JSON.parse(line);
    } catch {
      return;
    }
    const pending = message.id === undefined ? undefined : this.#pending.get(message.id);
    if (!pending || message.id === undefined) return;
    this.#pending.delete(message.id);
    if (message.error) pending.reject(new RustServicesError(message.error.code, message.error.message));
    else pending.resolve(message.result);
  }
}

export type ServicesScenario = { results: unknown[]; tree: Record<string, string> };

/** Typed wrappers for the methods the app is most likely to switch first (all pure, no files). */
export function servicesApi(client: Pick<RustServicesClient, "request">) {
  return {
    hostScanTargets: (input: string) =>
      client.request("services:models.hostScan", { input }) as Promise<string[] | null>,
    parseGpuStatus: (body: string) =>
      client.request("services:models.gpu", { body }) as Promise<{
        format: "json" | "nvidia-smi" | "dcgm";
        gpus: {
          index: number;
          name: string | null;
          utilizationPercent: number | null;
          memoryUsedBytes: number | null;
          memoryTotalBytes: number | null;
        }[];
      } | null>,
    bitwardenServerAddress: (value: string) =>
      client.request("services:bw.serverAddress", { value }) as Promise<string | null>,
    githubAppConfig: (env: Record<string, string>) =>
      client.request("services:connectors.githubConfig", { env }) as Promise<{ clientId: string; slug: string } | null>,
    /** Scratch-folder scenario: lock file install tracking (`listInstalled`, `lockedSkillIds`, ...). */
    skillInstallState: (params: { files: Record<string, unknown>; ops: unknown[]; [key: string]: unknown }) =>
      client.request("services:skills.installState", params) as Promise<ServicesScenario>,
    /** Scratch-folder scenario: local skill library, including create and revise from a workspace folder. */
    localSkillLibrary: (params: { files: Record<string, unknown>; ops: unknown[]; [key: string]: unknown }) =>
      client.request("services:skills.localLibrary", params) as Promise<ServicesScenario>,
    agentCommandForm: (command: string, platform: string = process.platform) =>
      client.request("services:agents.commandForm", { command, platform }) as Promise<"path" | "home" | "name" | null>,
  };
}
