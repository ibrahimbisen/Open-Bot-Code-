import { type CloudSyncStatus, type CodeBotDesktopApi, SIGNED_OUT_CLOUD_SYNC } from "@codebot/contracts/ipc";

export function createMockCloudSync(): CodeBotDesktopApi["cloudSync"] {
  let status = SIGNED_OUT_CLOUD_SYNC;
  const listeners = new Set<(status: CloudSyncStatus) => void>();
  const set = (next: CloudSyncStatus): CloudSyncStatus => {
    status = next;
    for (const listener of listeners) listener({ ...status });
    return { ...status };
  };
  return {
    status: async () => ({ ...status }),
    connect: async ({ serverUrl }) => set({ state: "signed-in", serverUrl, account: "alex", error: null }),
    cancel: async () => set(SIGNED_OUT_CLOUD_SYNC),
    disconnect: async () => set(SIGNED_OUT_CLOUD_SYNC),
    onChanged: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}
