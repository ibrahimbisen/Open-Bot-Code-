// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON from the Rust helper; the typed wrappers name the shape the fixtures pin.
// biome-ignore-all lint/plugin: the request method is generic JSON in and out, like RustBridgeClient.request.
import type { RustBridgeClient } from "./client";

/** Off by default. Set CODEBOT_RUST_TEAM=1 to use the Rust Team protocol codec and auth helpers (crate codebot-team). */
export function rustTeamEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  const value = env.CODEBOT_RUST_TEAM?.trim().toLowerCase();
  return value === "1" || value === "true" || value === "on";
}

/**
 * The `team:*` methods run in the shared Rust core connection (`codebot-core` registers them from
 * `codebot_team::dispatch::METHODS`). Pass `getRustBridge()` or any object with the same `request`.
 * A failed call rejects with `RustBridgeRpcError` (message = the TypeScript decoder's message).
 */
export type TeamRpc = Pick<RustBridgeClient, "request">;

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
export function teamApi(client: TeamRpc) {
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
      client.request("team:chunk.decode", { frameBase64: Buffer.from(frame).toString("base64") }).then((value) => {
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
      client.request("team:auth.accessLevel", { state, member, agentId }) as Promise<
        "none" | "view" | "chat" | "manage"
      >,
  };
}
