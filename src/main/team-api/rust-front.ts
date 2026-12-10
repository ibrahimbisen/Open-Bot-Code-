// The Rust front of the Team API host (flag CODEBOT_RUST_TEAM). It sends one request to `team:host.handle` and, when the
// route needs them, the team data and the body. TypeScript stays the owner of the store file: it passes the file text in
// and saves the changed text that comes back. Only one change at a time is saved: if another save happened while Rust
// worked, the request runs again on the new data. A route that Rust does not serve answers "unmatched" and the caller
// goes on with the TypeScript routes.
import type { IncomingMessage } from "node:http";
import type { TeamMemberSummary } from "@codebot/contracts/ipc";
import { sourceText } from "@codebot/i18n/source";
import type { Effect } from "effect";
import { runCauseEffect } from "../../backend/effect-boundary";
import { readBodyWithin } from "../http-body";
import type {
  RustHostConfig,
  RustHostEffect,
  RustHostHandled,
  RustHostOutcome,
  RustHostRequest,
  RustHostSession,
  RustRemoteSessionSeed,
} from "../rust-bridge/team";
import { HttpError } from "./http-error";
import { JSON_LIMIT } from "./request-helpers";

const MAX_ROUNDS = 8;

/** What the front needs from the Rust side (`teamHostApi(client)` has it). */
export interface RustFrontHost {
  handle(
    request: RustHostRequest & { state?: string; session?: RustHostSession; remoteSessions?: RustRemoteSessionSeed[] },
  ): Promise<RustHostHandled>;
  config(config: RustHostConfig): Promise<null>;
}

/** What the front needs from `TeamStore`. */
export interface RustFrontStore {
  readonly revision: number;
  exportFileText(): string;
  adoptFileText(text: string, revision: number): Effect.Effect<boolean, { readonly cause: unknown }>;
  authenticateSession(token: string): { member: TeamMemberSummary; sessionId: string; sessionExpiresAt: string } | null;
  isRemoteSessionToken(token: string): boolean;
  /** The live WebRTC sessions (in memory only): sent with the file text so Rust lists and revokes them as TS does. */
  remoteSessionSnapshot(): RustRemoteSessionSeed[];
}

export interface RustFront {
  readonly host: RustFrontHost;
  readonly store: RustFrontStore;
}

/** The Rust host could not be reached before anything was read from the request: the caller may use the TypeScript code. */
export class RustFrontUnavailable extends Error {
  constructor(readonly reason: unknown) {
    super("The Rust Team host is unavailable.");
  }
}

export type RustFrontOutcome = Exclude<RustHostOutcome, { kind: "needBody" } | { kind: "needState" }>;

function headerList(request: IncomingMessage): Array<[string, string]> {
  const pairs: Array<[string, string]> = [];
  for (const [name, value] of Object.entries(request.headers)) {
    if (value === undefined) continue;
    pairs.push([name, Array.isArray(value) ? value.join(", ") : value]);
  }
  return pairs;
}

/**
 * Run one request through Rust. `session` is the member TS authenticated; without it only the protocol check and the
 * public routes run. `presence` is read only when the route asks for it (the caller passes a function).
 * `rateLimitSource` is the sign-in limit source of the TS host (`#rateLimitSource`).
 */
export async function runRustFront(
  front: RustFront,
  request: IncomingMessage,
  options: { session?: RustHostSession; presence?: () => unknown; rateLimitSource?: string } = {},
): Promise<RustFrontOutcome> {
  const base: RustHostRequest = {
    method: request.method ?? "GET",
    target: request.url ?? "/",
    headers: headerList(request),
    remoteAddress: request.socket.remoteAddress ?? "",
    ...(options.rateLimitSource === undefined ? {} : { rateLimitSource: options.rateLimitSource }),
    ...(options.presence && (request.url ?? "").split("?")[0] === "/v1/team/presence"
      ? { presence: options.presence() }
      : {}),
  };
  let state: string | undefined;
  let remoteSessions: RustRemoteSessionSeed[] = [];
  let revision = front.store.revision;
  let bodyBase64: string | undefined;
  for (let round = 0; round < MAX_ROUNDS; round += 1) {
    const answer = await front.host
      .handle({
        ...base,
        ...(state === undefined ? {} : { state, remoteSessions }),
        ...(bodyBase64 === undefined ? {} : { bodyBase64 }),
        ...(options.session ? { session: options.session } : {}),
      })
      .catch((error: unknown) => {
        // Before the body is read the request can still go to the TypeScript code; after that the stream is gone.
        throw bodyBase64 === undefined ? new RustFrontUnavailable(error) : error;
      });
    const outcome = answer.outcome;
    if (outcome.kind === "needState") {
      revision = front.store.revision;
      state = front.store.exportFileText();
      remoteSessions = front.store.remoteSessionSnapshot();
      continue;
    }
    if (outcome.kind === "needBody") {
      const body = await readBodyWithin(request, JSON_LIMIT);
      if (body === null) throw new HttpError(413, sourceText("error.team.requestTooLarge"));
      bodyBase64 = body.toString("base64");
      continue;
    }
    if (answer.state !== null) {
      const saved = await runCauseEffect(front.store.adoptFileText(answer.state, revision));
      if (!saved) {
        // Another change was saved while Rust worked: run the request again on the new data.
        revision = front.store.revision;
        state = front.store.exportFileText();
        remoteSessions = front.store.remoteSessionSnapshot();
        continue;
      }
    }
    return outcome;
  }
  throw new HttpError(503, sourceText("error.team.requestFailed"));
}

/** What a route of `route-team.ts` does after a store change (the `effects` of the Rust answer, in order). */
export interface RustEffectTargets {
  remoteScreen?: {
    revokeMember(memberId: string): Effect.Effect<unknown, { readonly cause: unknown }>;
    revokeTeamSession(sessionId: string): Effect.Effect<unknown, { readonly cause: unknown }>;
  };
  browser?: {
    releaseUserControlHeldBy(
      holder: { kind: "member"; memberId: string } | { kind: "session"; sessionId: string },
    ): unknown;
  };
  browserView?: { revokeTeamSession(sessionId: string): Effect.Effect<unknown, { readonly cause: unknown }> };
  onSessionRevoked?: (sessionId: string) => Effect.Effect<unknown, { readonly cause: unknown }>;
  /** `TeamStore.closeRemoteSession`: a revoked WebRTC session must stop working in the TS store. */
  closeRemoteSession?: (sessionId: string) => void;
  refreshPresence(): void;
}

export async function applyRustEffects(effects: readonly RustHostEffect[], targets: RustEffectTargets): Promise<void> {
  for (const effect of effects) {
    switch (effect.kind) {
      case "refreshPresence":
        targets.refreshPresence();
        break;
      case "revokeRemoteScreenMember":
        await (targets.remoteScreen ? runCauseEffect(targets.remoteScreen.revokeMember(effect.memberId)) : undefined);
        break;
      case "revokeRemoteScreenSession":
        await (targets.remoteScreen
          ? runCauseEffect(targets.remoteScreen.revokeTeamSession(effect.sessionId))
          : undefined);
        break;
      case "releaseBrowserControlMember":
        targets.browser?.releaseUserControlHeldBy({ kind: "member", memberId: effect.memberId });
        break;
      case "releaseBrowserControlSession":
        targets.browser?.releaseUserControlHeldBy({ kind: "session", sessionId: effect.sessionId });
        break;
      case "revokeBrowserViewSession":
        await (targets.browserView
          ? runCauseEffect(targets.browserView.revokeTeamSession(effect.sessionId))
          : undefined);
        break;
      case "sessionRevoked":
        await (targets.onSessionRevoked ? runCauseEffect(targets.onSessionRevoked(effect.sessionId)) : undefined);
        break;
      case "closeRemoteSession":
        targets.closeRemoteSession?.(effect.sessionId);
        break;
    }
  }
}
