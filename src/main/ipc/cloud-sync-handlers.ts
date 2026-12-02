import type { CloudSyncConnectInput } from "@codebot/contracts/ipc";
import { runCauseEffect } from "../../backend/effect-boundary";
import type { CloudSyncService } from "../cloud-sync-service";
import { handler, type IpcGroupHandlers, payloadHandler } from "./define-ipc-group";
import { isObject, requireString } from "./validation";

const MAX_ADDRESS_LENGTH = 2048;

export interface CloudSyncIpcDependencies {
  cloudSync: Pick<CloudSyncService, "status" | "connect" | "cancel" | "disconnect">;
}

function decodeConnectInput(value: unknown): CloudSyncConnectInput {
  if (!isObject(value)) throw new Error("Invalid Cloud Sync connect input.");
  return { serverUrl: requireString(value.serverUrl, "serverUrl", MAX_ADDRESS_LENGTH) };
}

export function cloudSyncIpcHandlers({ cloudSync }: CloudSyncIpcDependencies): Pick<IpcGroupHandlers, "cloudSync"> {
  return {
    cloudSync: {
      status: handler(() => cloudSync.status()),
      connect: payloadHandler(decodeConnectInput, (input) => runCauseEffect(cloudSync.connect(input))),
      cancel: handler(() => cloudSync.cancel()),
      disconnect: handler(() => runCauseEffect(cloudSync.disconnect())),
    },
  };
}
