import {
  MESSAGING_DIRECT_LIMITS,
  MESSAGING_LIMITS,
  type MessagingDirectConnectResult,
  type MessagingDirectFailure,
  type MessagingDirectInput,
  type MessagingDirectPlace,
  type MessagingDirectProbe,
  type MessagingDirectProbeResult,
} from "@codebot/contracts/ipc";
import { runCauseEffect } from "../../backend/effect-boundary";
import {
  MessagingDirectPlaceRequired,
  type MessagingDirectTokens,
  MessagingDirectUnavailable,
  type MessagingService,
  type MessagingDirectProbe as ServiceProbe,
} from "../../backend/messaging/messaging-service";
import { RustBridgeUnavailableError } from "../rust-bridge/client";
import { DirectModeError } from "../rust-bridge/messaging-direct";

/**
 * The direct-mode calls of the renderer (`messaging:probe-direct`, `messaging:connect-direct`): the user's own bot,
 * run by the Rust core. A refused token is a result, not an error, so that the dialog can say why by its code.
 */
export type DirectMessaging = Pick<MessagingService, "probeDirect" | "connectDirect" | "directModeAvailable">;

function clip(text: string, limit: number): string {
  return text.length > limit ? text.slice(0, limit) : text;
}

/** The failure of a direct-mode call as the renderer reads it. */
export function directFailure(error: unknown): MessagingDirectFailure {
  const message = clip(error instanceof Error ? error.message : String(error), MESSAGING_DIRECT_LIMITS.message);
  if (error instanceof DirectModeError) return { ok: false, code: error.code, message };
  if (error instanceof MessagingDirectPlaceRequired) return { ok: false, code: "place_required", message };
  if (error instanceof MessagingDirectUnavailable || error instanceof RustBridgeUnavailableError)
    return { ok: false, code: "unavailable", message };
  return { ok: false, code: "failed", message };
}

function place(value: { id: string; name: string; kind: string }): MessagingDirectPlace {
  return {
    id: value.id,
    name: clip(value.name, MESSAGING_LIMITS.name),
    kind: clip(value.kind, MESSAGING_LIMITS.scope),
  };
}

/** What the renderer gets of a probe: no app id, every text within the IPC limits. */
export function directProbeView(probe: ServiceProbe): MessagingDirectProbe {
  return {
    botUserId: clip(probe.botUserId, MESSAGING_LIMITS.name),
    botName: clip(probe.botName, MESSAGING_LIMITS.name),
    places: probe.places
      .filter((entry) => entry.id.length > 0 && entry.id.length <= MESSAGING_DIRECT_LIMITS.placeId)
      .slice(0, MESSAGING_DIRECT_LIMITS.places)
      .map(place),
    place:
      probe.place && probe.place.id.length > 0 && probe.place.id.length <= MESSAGING_DIRECT_LIMITS.placeId
        ? place(probe.place)
        : null,
    missingScopes: probe.missingScopes
      .slice(0, MESSAGING_LIMITS.scopes)
      .map((scope) => clip(scope, MESSAGING_LIMITS.scope)),
  };
}

function tokens(input: MessagingDirectInput): MessagingDirectTokens {
  return { botToken: input.botToken, ...(input.appToken ? { appToken: input.appToken } : {}) };
}

export async function probeDirect(
  messaging: DirectMessaging,
  input: MessagingDirectInput,
): Promise<MessagingDirectProbeResult> {
  try {
    const probe = await runCauseEffect(messaging.probeDirect(input.platform, tokens(input), input.place));
    return { ok: true, probe: directProbeView(probe) };
  } catch (error) {
    return directFailure(error);
  }
}

export async function connectDirect(
  messaging: DirectMessaging,
  input: MessagingDirectInput,
): Promise<MessagingDirectConnectResult> {
  try {
    const connected = await runCauseEffect(messaging.connectDirect(input.platform, tokens(input), input.place));
    return {
      ok: true,
      workspaceId: connected.workspaceId,
      workspaceName: clip(connected.workspaceName, MESSAGING_LIMITS.name),
      missingScopes: connected.missingScopes
        .slice(0, MESSAGING_LIMITS.scopes)
        .map((scope) => clip(scope, MESSAGING_LIMITS.scope)),
    };
  } catch (error) {
    return directFailure(error);
  }
}
