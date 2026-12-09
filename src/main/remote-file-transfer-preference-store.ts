import { DEFAULT_REMOTE_FILE_TRANSFER_PREFERENCE, type RemoteFileTransferPreference } from "@codebot/contracts/ipc";
import { isBoolean, isDynamicRecord } from "@codebot/contracts/runtime-values";
import { PreferenceStore } from "./preference-file";

export type RemoteFileTransferPreferenceStore = PreferenceStore<RemoteFileTransferPreference>;

export function createRemoteFileTransferPreferenceStore(path: string): RemoteFileTransferPreferenceStore {
  return new PreferenceStore({
    path,
    defaultValue: DEFAULT_REMOTE_FILE_TRANSFER_PREFERENCE,
    decode: (parsed) =>
      isDynamicRecord(parsed) && parsed.version === 1 && isBoolean(parsed.enabled) ? { enabled: parsed.enabled } : null,
  });
}
