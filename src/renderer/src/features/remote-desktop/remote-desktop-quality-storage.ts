import { isDynamicRecord } from "@codebot/contracts/runtime-values";
import type { RemoteDesktopStreamQuality } from "@codebot/ui/features/remote-desktop/RemoteDesktopWorkspace";

const QUALITY_STORAGE_KEY = "codebot:remote-desktop-quality:v1";
const QUALITIES = ["auto", "high", "balanced", "low"] as const satisfies readonly RemoteDesktopStreamQuality[];

type QualityStorage = Pick<Storage, "getItem" | "setItem">;

function isQuality(value: unknown): value is RemoteDesktopStreamQuality {
  return QUALITIES.some((quality) => quality === value);
}

function readAll(storage: QualityStorage): Record<string, RemoteDesktopStreamQuality> {
  try {
    const value = JSON.parse(storage.getItem(QUALITY_STORAGE_KEY) ?? "null");
    if (!isDynamicRecord(value)) return {};
    const saved: Record<string, RemoteDesktopStreamQuality> = {};
    for (const [serverId, quality] of Object.entries(value)) if (isQuality(quality)) saved[serverId] = quality;
    return saved;
  } catch {
    return {};
  }
}

export function readRemoteDesktopQuality(
  serverId: string,
  storage: QualityStorage = window.localStorage,
): RemoteDesktopStreamQuality {
  return readAll(storage)[serverId] ?? "auto";
}

export function writeRemoteDesktopQuality(
  serverId: string,
  quality: RemoteDesktopStreamQuality,
  storage: QualityStorage = window.localStorage,
): void {
  const saved = readAll(storage);
  if (quality === "auto") delete saved[serverId];
  else saved[serverId] = quality;
  try {
    storage.setItem(QUALITY_STORAGE_KEY, JSON.stringify(saved));
  } catch {}
}
