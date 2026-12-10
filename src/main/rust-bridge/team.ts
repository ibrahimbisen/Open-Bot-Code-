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

/** One request of the Team API host, as `team:host.request` takes it (`host.rs` has the contract). */
export interface RustHostRequest {
  method: string;
  /** `request.url`: path and query. */
  target: string;
  /** Node's `request.headers` (a list value is joined with ", ") or a list of name/value pairs. */
  headers?: Record<string, string | string[] | undefined> | Array<[string, string]>;
  /** The JSON text of the body, once the caller has read it. Leave it out for the first call. */
  body?: string;
  bodyBase64?: string;
  remoteAddress?: string;
  /** The `TeamPresenceSnapshot`, needed by `GET /v1/team/presence` only. */
  presence?: unknown;
  /** `#rateLimitSource(request)` of the TS host (it knows the WebRTC sessions). Without it Rust works it out itself. */
  rateLimitSource?: string;
}

/** A WebRTC session of the TS store, without its token (`TeamStore.remoteSessionSnapshot()`). */
export interface RustRemoteSessionSeed {
  sessionId: string;
  /** A `TeamMemberSummary`. */
  member: object;
  createdAt: string;
  sessionExpiresAt: string;
}

/** Work for the TypeScript host after the answer is ready. */
export type RustHostEffect =
  | { kind: "refreshPresence" }
  | { kind: "revokeRemoteScreenMember"; memberId: string }
  | { kind: "revokeRemoteScreenSession"; sessionId: string }
  | { kind: "releaseBrowserControlMember"; memberId: string }
  | { kind: "releaseBrowserControlSession"; sessionId: string }
  | { kind: "revokeBrowserViewSession"; sessionId: string }
  | { kind: "sessionRevoked"; sessionId: string }
  /** Close the WebRTC session with this id in the TS store (its token lives there only). */
  | { kind: "closeRemoteSession"; sessionId: string };

export type RustHostOutcome =
  | { kind: "json"; status: number; value: object | null; effects: RustHostEffect[] }
  | { kind: "empty"; status: number; effects: RustHostEffect[] }
  /** The route needs the body: read it (limit 1 MiB), set `body`, call again. */
  | { kind: "needBody" }
  /** The route reads or writes the team data: pass `state` (the store file text) and call again. */
  | { kind: "needState" }
  /** Not served by Rust: go on with the TypeScript routes. */
  | { kind: "unmatched" };

/** The member TS already authenticated (a stored session): the request then goes to the member routes only. */
export interface RustHostSession {
  /** A `TeamMemberSummary`. */
  member: object;
  sessionId: string;
  sessionExpiresAt: string;
}

/** `team:host.handle`: the answer of one request against the team data TS passed in. */
export interface RustHostHandled {
  outcome: RustHostOutcome;
  /** The new store file text when the request changed it (TS saves it), else null. */
  state: string | null;
}

export interface RustHostConfig {
  appVersion?: string | undefined;
  /** The capabilities the host serves after its own option checks. Leave out to serve all. */
  servedCapabilities?: readonly string[] | undefined;
  externalCreateInvite?: boolean;
  localCreateInvite?: boolean;
  externalUpdateMember?: boolean;
  externalRemoveMember?: boolean;
}

export type RustTeamRole = "owner" | "admin" | "member";

export interface RustTeamMember {
  id: string;
  username: string;
  email: string | null;
  name: string | null;
  avatarUrl: string | null;
  chatColor?: string;
  role: RustTeamRole;
  createdAt: string;
  disabled: boolean;
}

export interface RustTeamIdentity {
  serverId: string;
  serverName: string;
  fingerprint: string;
  publicKey: string;
  enabledOnLaunch: boolean;
  logoVersion: string | null;
  appearance: { shape: string; color: string | null } | null;
}

export interface RustAuthenticatedMember {
  member: RustTeamMember;
  sessionToken: string;
  sessionExpiresAt: string;
}

/**
 * The stateful Team host and `TeamStore` in the Rust core (`team:host.*`, `team:store.*`; `crates/team/src/service.rs`).
 * The store reads and writes the same `codebot-team-server-v2.json` file as `team-store.ts`, so only one of the two may
 * own the file at a time: open it here only when `CODEBOT_RUST_TEAM` is on and the TypeScript store is not initialized.
 * Errors reject with `RustBridgeRpcError`; the message is the English text of the TypeScript `TeamStoreError`.
 */
export function teamHostApi(client: TeamRpc) {
  return {
    open: (path: string, config: RustHostConfig = {}, readOnly = false) =>
      client.request("team:host.open", { path, readOnly, ...config }) as Promise<{
        configured: boolean;
        identity: RustTeamIdentity | null;
      }>,
    close: () => client.request("team:host.close", {}) as Promise<null>,
    config: (config: RustHostConfig) => client.request("team:host.config", { ...config }) as Promise<null>,
    /**
     * One request against team data that TS owns. Without `session` it runs the protocol check and the public routes
     * only (`unmatched` for everything else); with `session` it runs the member routes. Call first without `state` and
     * `body`; on `needState` or `needBody` pass them and call again. A non-null `state` in the answer is the changed file.
     */
    handle: (
      request: RustHostRequest & {
        state?: string;
        session?: RustHostSession;
        /** The WebRTC sessions of the TS store, sent with `state`: the member and session routes list them. */
        remoteSessions?: RustRemoteSessionSeed[];
      },
    ) => client.request("team:host.handle", { ...request }) as Promise<RustHostHandled>,
    /** Call without `body`; on `needBody` read the body and call again with it. */
    request: (request: RustHostRequest) =>
      client.request("team:host.request", { ...request }) as Promise<RustHostOutcome>,
    store: {
      state: () =>
        client.request("team:store.state", {}) as Promise<{ configured: boolean; identity: RustTeamIdentity | null }>,
      identity: () => client.request("team:store.identity", {}) as Promise<RustTeamIdentity | null>,
      identityProof: (challenge: string) =>
        client.request("team:store.identityProof", { challenge }) as Promise<
          (RustTeamIdentity & { challenge: string; signature: string }) | null
        >,
      signRemoteAuthentication: (transcript: string) =>
        client.request("team:store.signRemoteAuthentication", { transcript }) as Promise<string>,
      configure: (serverName: string, username: string, password: string) =>
        client.request("team:store.configure", { serverName, username, password }) as Promise<RustTeamIdentity>,
      setEnabledOnLaunch: (serverId: string, enabled: boolean) =>
        client.request("team:store.setEnabledOnLaunch", { serverId, enabled }) as Promise<null>,
      updateIdentity: (input: { serverName?: string; appearance?: { shape: string; color: string | null } | null }) =>
        client.request("team:store.updateIdentity", { ...input }) as Promise<RustTeamIdentity>,
      listMembers: () => client.request("team:store.listMembers", {}) as Promise<RustTeamMember[]>,
      listStoredMembers: () => client.request("team:store.listStoredMembers", {}) as Promise<RustTeamMember[]>,
      getMember: (memberId: string) =>
        client.request("team:store.getMember", { memberId }) as Promise<RustTeamMember | null>,
      listInvites: () => client.request("team:store.listInvites", {}) as Promise<unknown[]>,
      listSessions: () => client.request("team:store.listSessions", {}) as Promise<unknown[]>,
      createInvite: (role: "admin" | "member", email?: string, permanent?: boolean) =>
        client.request("team:store.createInvite", {
          role,
          ...(email === undefined ? {} : { email }),
          ...(permanent === undefined ? {} : { permanent }),
        }) as Promise<{
          id: string;
          role: string;
          token: string;
          expiresAt: string;
          email: string | null;
          permanent: boolean;
          useCount: number;
        }>,
      previewInvite: (token: string) =>
        client.request("team:store.previewInvite", { token }) as Promise<{
          role: string;
          expiresAt: string;
          emailBound: boolean;
          permanent: boolean;
        }>,
      acceptInvite: (token: string, username: string, password: string) =>
        client.request("team:store.acceptInvite", { token, username, password }) as Promise<RustAuthenticatedMember>,
      login: (username: string, password: string) =>
        client.request("team:store.login", { username, password }) as Promise<RustAuthenticatedMember>,
      authenticate: (token: string) =>
        client.request("team:store.authenticate", { token }) as Promise<RustTeamMember | null>,
      authenticateSession: (token: string) =>
        client.request("team:store.authenticateSession", { token }) as Promise<{
          member: RustTeamMember;
          sessionId: string;
          sessionExpiresAt: string;
        } | null>,
      logout: (token: string) => client.request("team:store.logout", { token }) as Promise<null>,
      changePassword: (memberId: string, currentPassword: string, nextPassword: string) =>
        client.request("team:store.changePassword", { memberId, currentPassword, nextPassword }) as Promise<null>,
      updateMember: (memberId: string, patch: { role?: "admin" | "member"; disabled?: boolean }) =>
        client.request("team:store.updateMember", { memberId, ...patch }) as Promise<RustTeamMember>,
      removeMember: (memberId: string) => client.request("team:store.removeMember", { memberId }) as Promise<null>,
      revokeSession: (sessionId: string) => client.request("team:store.revokeSession", { sessionId }) as Promise<null>,
      revokeInvite: (inviteId: string) => client.request("team:store.revokeInvite", { inviteId }) as Promise<null>,
      openRemoteSession: (input: {
        sessionId: string;
        membershipId: string;
        userId: string;
        role: RustTeamRole;
        expiresAt?: number;
      }) => client.request("team:store.openRemoteSession", { ...input }) as Promise<RustAuthenticatedMember>,
      closeRemoteSession: (sessionId: string) =>
        client.request("team:store.closeRemoteSession", { sessionId }) as Promise<null>,
      isStoredOwnerSession: (sessionId: string) =>
        client.request("team:store.isStoredOwnerSession", { sessionId }) as Promise<boolean>,
    },
  };
}
