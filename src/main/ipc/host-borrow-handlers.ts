import {
  decodeHostBorrowOverview,
  decodeHostBorrowSettings,
  decodeHostBorrowStatus,
  decodeHostBorrowStopResult,
  type HostBorrowAccountInput,
  type HostBorrowSettings,
  type PersonPoolInput,
  parseHostBorrowAccountInput,
  parsePersonPoolInput,
} from "@codebot/contracts/ipc";
import { HOST_BORROW_CAPABILITY, HOST_BORROW_ROUTES } from "@codebot/contracts/team-protocol/host-borrow-v1";
import { sourceText } from "@codebot/i18n/source";
import { runCauseEffect } from "../../backend/effect-boundary";
import type { ResponseDecoder } from "../../backend/protocol";
import type { HostBorrowService } from "../host-borrow-service";
import type { RemoteServerManager } from "../remote-server-manager";
import { parseProviderId } from "./app-inputs";
import type { IpcGroupHandlers } from "./define-ipc-group";
import { scopedHandler, scopedQueryHandler } from "./scoped-handler";

type HostBorrowBody = Record<string, never> | PersonPoolInput | HostBorrowAccountInput | HostBorrowSettings;

interface HostBorrowIpcDependencies {
  hostBorrow: Pick<HostBorrowService, "status" | "setPool" | "removeAccount" | "overview" | "setSettings" | "stopAll">;
  ownerId: () => string;
  remoteServers: Pick<RemoteServerManager, "supportsCapability" | "request">;
}

function decodeHostBorrowStatusFromHost(value: unknown) {
  return decodeHostBorrowStatus(value);
}

function decodeHostBorrowOverviewFromHost(value: unknown) {
  return decodeHostBorrowOverview(value);
}

function decodeHostBorrowStopResultFromHost(value: unknown) {
  return decodeHostBorrowStopResult(value);
}

export function hostBorrowIpcHandlers({
  hostBorrow,
  ownerId,
  remoteServers,
}: HostBorrowIpcDependencies): Pick<IpcGroupHandlers, "hostBorrow"> {
  function remote<T>(serverId: string, path: string, decoder: ResponseDecoder<T>, body: HostBorrowBody): Promise<T> {
    if (!remoteServers.supportsCapability(serverId, HOST_BORROW_CAPABILITY))
      throw new Error(sourceText("error.host.borrowUnsupported"));
    return runCauseEffect(remoteServers.request(serverId, path, decoder, { method: "POST", body }));
  }
  const owner = () => ({ id: ownerId(), role: "owner" as const });
  return {
    hostBorrow: {
      getStatus: scopedQueryHandler({
        local: () => hostBorrow.status(owner()),
        remote: (serverId) => remote(serverId, HOST_BORROW_ROUTES.status, decodeHostBorrowStatusFromHost, {}),
      }),
      setPool: scopedHandler(parsePersonPoolInput, {
        local: (input) => runCauseEffect(hostBorrow.setPool(owner(), input)),
        remote: (input, serverId) => remote(serverId, HOST_BORROW_ROUTES.pool, decodeHostBorrowStatusFromHost, input),
      }),
      removeAccount: scopedHandler(parseHostBorrowAccountInput, {
        local: (input) =>
          runCauseEffect(hostBorrow.removeAccount(owner(), parseProviderId(input.provider), input.accountId)),
        remote: (input, serverId) => remote(serverId, HOST_BORROW_ROUTES.remove, decodeHostBorrowStatusFromHost, input),
      }),
      getOverview: scopedQueryHandler({
        local: () => hostBorrow.overview(),
        remote: (serverId) => remote(serverId, HOST_BORROW_ROUTES.overview, decodeHostBorrowOverviewFromHost, {}),
      }),
      setSettings: scopedHandler(decodeHostBorrowSettings, {
        local: (settings) => runCauseEffect(hostBorrow.setSettings(settings)),
        remote: (settings, serverId) =>
          remote(serverId, HOST_BORROW_ROUTES.update, decodeHostBorrowOverviewFromHost, settings),
      }),
      stopAll: scopedQueryHandler({
        local: () => runCauseEffect(hostBorrow.stopAll()),
        remote: (serverId) => remote(serverId, HOST_BORROW_ROUTES.stopAll, decodeHostBorrowStopResultFromHost, {}),
      }),
    },
  };
}
