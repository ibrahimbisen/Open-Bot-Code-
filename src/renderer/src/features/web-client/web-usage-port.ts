import type { ServerSummary } from "@codebot/contracts/ipc";
import { readHostAnalytics, runTeamEffect } from "@codebot/team-client";
import type { TeamApiRequest } from "@codebot/team-client/team-api-requests";
import { Effect } from "effect";
import { type Accessor, createEffect, untrack } from "solid-js";
import type { UsagePort } from "../usage/usage-port";
import type { WebWorkspace } from "./web-client-context";

export function createWebUsagePort(
  workspace: Pick<WebWorkspace, "state" | "runtime" | "onHostEvent">,
  hostRequest: (serverId?: string) => TeamApiRequest,
  servers: Accessor<ServerSummary[]>,
): UsagePort {
  const usageServerListeners = new Set<(servers: ServerSummary[]) => void>();
  createEffect(
    () => workspace.state.status,
    (state) => {
      if (state === "online") for (const listener of usageServerListeners) listener(untrack(servers));
    },
  );
  return {
    agent: {
      getHostAnalytics: (input, serverId) =>
        runTeamEffect(
          readHostAnalytics(hostRequest(serverId), workspace.state.capabilities, input).pipe(
            Effect.mapError((error) => error.cause),
          ),
        ),
      listAgents: () => workspace.runtime.listAgents(),
      listModels: () => workspace.runtime.models(),
      onScopedEvent: (listener) =>
        workspace.onHostEvent((event) => {
          if (event.type === "turn-completed") listener({ serverId: workspace.state.host?.hostId ?? "", event });
        }),
    },
    servers: {
      onEvent: (listener) => {
        usageServerListeners.add(listener);
        return () => usageServerListeners.delete(listener);
      },
    },
  };
}
