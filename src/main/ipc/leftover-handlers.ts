import {
  type AddLeftoverJobInput,
  decodeLeftoverOverview,
  type LeftoverJobInput,
  type LeftoverSettings,
  parseAddLeftoverJob,
  parseLeftoverJobInput,
  parseLeftoverSettings,
} from "@codebot/contracts/ipc";
import {
  LEFTOVER_LIMITS_CAPABILITY,
  LEFTOVER_LIMITS_ROUTES,
} from "@codebot/contracts/team-protocol/leftover-limits-v1";
import { sourceText } from "@codebot/i18n/source";
import { runCauseEffect } from "../../backend/effect-boundary";
import type { LeftoverService, LeftoverViewer } from "../leftover-limits/leftover-service";
import type { RemoteServerManager } from "../remote-server-manager";
import type { IpcGroupHandlers } from "./define-ipc-group";
import { scopedHandler, scopedQueryHandler } from "./scoped-handler";

export interface LeftoverIpcDependencies {
  leftover: () => {
    service: Pick<LeftoverService, "overview" | "saveSettings" | "addJob" | "removeJob" | "startJob">;
    localViewer(): LeftoverViewer;
  } | null;
  remoteServers: Pick<RemoteServerManager, "request" | "supportsCapability">;
}

export function leftoverIpcHandlers({
  leftover,
  remoteServers,
}: LeftoverIpcDependencies): Pick<IpcGroupHandlers, "leftover"> {
  function local() {
    const host = leftover();
    if (!host) throw new Error(sourceText("error.team.leftoverUnsupported"));
    return { service: host.service, viewer: host.localViewer() };
  }
  function remote(
    serverId: string,
    path: string,
    body: LeftoverSettings | AddLeftoverJobInput | LeftoverJobInput | Record<string, never>,
  ) {
    if (!remoteServers.supportsCapability(serverId, LEFTOVER_LIMITS_CAPABILITY))
      throw new Error(sourceText("error.team.leftoverUnsupported"));
    return runCauseEffect(remoteServers.request(serverId, path, decodeLeftoverOverview, { method: "POST", body }));
  }
  return {
    leftover: {
      overview: scopedQueryHandler({
        local: () => {
          const { service, viewer } = local();
          return runCauseEffect(service.overview(viewer));
        },
        remote: (serverId) => remote(serverId, LEFTOVER_LIMITS_ROUTES.overview, {}),
      }),
      saveSettings: scopedHandler(parseLeftoverSettings, {
        local: (settings) => {
          const { service, viewer } = local();
          return runCauseEffect(service.saveSettings(viewer, settings));
        },
        remote: (settings, serverId) => remote(serverId, LEFTOVER_LIMITS_ROUTES.settings, settings),
      }),
      addJob: scopedHandler(parseAddLeftoverJob, {
        local: (input) => {
          const { service, viewer } = local();
          return runCauseEffect(service.addJob(viewer, input));
        },
        remote: (input, serverId) => remote(serverId, LEFTOVER_LIMITS_ROUTES.addJob, input),
      }),
      removeJob: scopedHandler(parseLeftoverJobInput, {
        local: ({ jobId }) => {
          const { service, viewer } = local();
          return runCauseEffect(service.removeJob(viewer, jobId));
        },
        remote: (input, serverId) => remote(serverId, LEFTOVER_LIMITS_ROUTES.removeJob, input),
      }),
      startJob: scopedHandler(parseLeftoverJobInput, {
        local: ({ jobId }) => {
          const { service, viewer } = local();
          return runCauseEffect(service.startJob(viewer, jobId));
        },
        remote: (input, serverId) => remote(serverId, LEFTOVER_LIMITS_ROUTES.startJob, input),
      }),
    },
  };
}
