// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON from the Rust helper; the typed wrappers name the shape the fixtures pin.
// biome-ignore-all lint/plugin: the request method is generic JSON in and out, like RustBridgeClient.request.
import { type ChildProcessWithoutNullStreams, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";

/** Off by default. Set CODEBOT_RUST_TEAM=1 to use the Rust Team protocol codec and auth helpers (crate codebot-team). */
export function rustTeamEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  const value = env.CODEBOT_RUST_TEAM?.trim().toLowerCase();
  return value === "1" || value === "true" || value === "on";
}

export function resolveTeamProbeBinary(env: NodeJS.ProcessEnv = process.env): string {
  if (env.CODEBOT_TEAM_PROBE_BIN) return env.CODEBOT_TEAM_PROBE_BIN;
  const name = process.platform === "win32" ? "team-probe.exe" : "team-probe";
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

export class RustTeamError extends Error {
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
 * Long-lived `team-probe` child. Same request and reply shapes as `crates/team/src/dispatch.rs`.
 * Once the methods are registered in `codebot-core`, `RustBridgeClient.request` replaces this class.
 */
export class RustTeamClient {
  readonly #child: ChildProcessWithoutNullStreams;
  readonly #pending = new Map<number, Pending>();
  #nextId = 1;
  #closed = false;

  constructor(binary = resolveTeamProbeBinary()) {
    this.#child = spawn(binary, [], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
    this.#child.stdin.on("error", () => {});
    this.#child.stderr.resume();
    createInterface({ input: this.#child.stdout }).on("line", (line) => this.#onLine(line));
    const fail = () => {
      this.#closed = true;
      for (const [, pending] of this.#pending) pending.reject(new Error("The team helper stopped."));
      this.#pending.clear();
    };
    this.#child.once("exit", fail);
    this.#child.once("error", fail);
  }

  request(method: `team:${string}`, params: unknown): Promise<unknown> {
    if (this.#closed) return Promise.reject(new Error("The team helper is not running."));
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
    if (message.error) pending.reject(new RustTeamError(message.error.code, message.error.message));
    else pending.resolve(message.result);
  }
}

export interface RustProtocolRange {
  minimum: number;
  maximum: number;
}

export interface RustProtocolSupport {
  appVersion: string;
  protocol: RustProtocolRange;
  capabilities: string[];
}

export type RustFrameFamily = "rpc" | "auth" | "event" | "file";

/** Typed wrappers. A rejected promise carries the same message as the TypeScript decoder's thrown Error. */
export function teamApi(client: Pick<RustTeamClient, "request">) {
  return {
    decodeSupport: (value: unknown, version: "v1" | "providerAware" | "v9" | "v10" | "expanded" = "expanded") =>
      client.request("team:support.decode", { value, version }) as Promise<RustProtocolSupport>,
    negotiate: (local: RustProtocolRange, remote: RustProtocolRange) =>
      client.request("team:protocol.negotiate", { local, remote }) as Promise<{
        protocol: number | null;
        update: "client_update_required" | "host_update_required" | null;
      }>,
    capabilitiesForProtocol: (protocol: number | null) =>
      client.request("team:capabilities.forProtocol", { protocol }) as Promise<string[]>,
    capabilityHeaders: (protocol: number | null, capabilities: readonly string[]) =>
      client.request("team:capabilities.headers", { protocol, capabilities }) as Promise<Record<string, string>>,
    capabilitiesFromHeaders: (headers: Record<string, string | string[]>) =>
      client.request("team:capabilities.fromHeaders", { headers }) as Promise<{
        protocol: number;
        capabilities: string[];
      }>,
    decodeFrame: (family: RustFrameFamily, text: string) =>
      client.request("team:frame.decode", { family, text }) as Promise<Record<string, unknown>>,
    encodeFrame: (frame: unknown) => client.request("team:frame.encode", { frame }) as Promise<string>,
    encodeFileChunk: (chunk: { transferId: string; offset: number; bytes: Uint8Array }, maximumMessageSize?: number) =>
      client
        .request("team:chunk.encode", {
          transferId: chunk.transferId,
          offset: chunk.offset,
          bytesBase64: Buffer.from(chunk.bytes).toString("base64"),
          ...(maximumMessageSize === undefined ? {} : { maximumMessageSize }),
        })
        .then((encoded) => new Uint8Array(Buffer.from(encoded as string, "base64"))),
    decodeFileChunk: (frame: Uint8Array) =>
      client
        .request("team:chunk.decode", { frameBase64: Buffer.from(frame).toString("base64") })
        .then((value) => {
          const chunk = value as { transferId: string; offset: number; bytesBase64: string };
          return {
            transferId: chunk.transferId,
            offset: chunk.offset,
            bytes: new Uint8Array(Buffer.from(chunk.bytesBase64, "base64")),
          };
        }),
    bearerToken: (header: string | undefined) =>
      client.request("team:auth.bearerToken", { header }) as Promise<string | null>,
    hashToken: (token: string) => client.request("team:auth.hashToken", { token }) as Promise<string>,
    accessLevel: (state: unknown, member: { id: string; role: string }, agentId: string) =>
      client.request("team:auth.accessLevel", { state, member, agentId }) as Promise<"none" | "view" | "chat" | "manage">,
  };
}
