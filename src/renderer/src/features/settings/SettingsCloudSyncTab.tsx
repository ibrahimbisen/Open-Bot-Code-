import type { CloudSyncStatus } from "@codebot/contracts/ipc";
import { CloudSyncCard } from "@codebot/ui/features/settings/CloudSyncCard";
import { createSignal, onSettled } from "solid-js";
import { cloudSyncPort } from "./cloud-sync-port";

export function SettingsCloudSyncTab() {
  const [status, setStatus] = createSignal<CloudSyncStatus | null>(null);
  const [loadFailed, setLoadFailed] = createSignal(false);

  onSettled(() => {
    const stop = cloudSyncPort().onChanged((next) => setStatus(next));
    void cloudSyncPort()
      .status()
      .then((next) => setStatus(next))
      .catch(() => setLoadFailed(true));
    return stop;
  });

  return (
    <CloudSyncCard
      status={status()}
      loadFailed={loadFailed()}
      onConnect={async (serverUrl) => {
        setStatus(await cloudSyncPort().connect({ serverUrl }));
      }}
      onCancel={async () => {
        setStatus(await cloudSyncPort().cancel());
      }}
      onDisconnect={async () => {
        setStatus(await cloudSyncPort().disconnect());
      }}
    />
  );
}
