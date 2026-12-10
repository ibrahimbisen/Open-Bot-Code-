import type { CodeBotDesktopApi } from "@codebot/contracts/ipc";
import { isVelmStatus } from "../../../../packages/contracts/src/ipc-velm";
import { type TauriGlobal, webviewLabel } from "./tauri-global";

export type VelmParts = Pick<CodeBotDesktopApi, "velm" | "onOpenSettings">;

const MAIN_WINDOW = "main";

async function preloadVelm(): Promise<VelmParts> {
  await import("../../../../src/preload/index");
  const api = window.codebot;
  return { velm: api.velm, onOpenSettings: api.onOpenSettings };
}

export async function velmGroup(
  tauri: TauriGlobal | undefined = window.__TAURI__,
  label: string | undefined = webviewLabel(),
  load: () => Promise<VelmParts> = preloadVelm,
): Promise<VelmParts | null> {
  if (!tauri || label !== MAIN_WINDOW) return null;
  const status = await tauri.core.invoke("ipc_invoke", { channel: "velm:status", args: [] }).catch(() => null);
  if (!isVelmStatus(status) || status.state === "disabled") return null;
  return load();
}

export function useVelmGroup(api: VelmParts, parts: VelmParts): void {
  api.velm = parts.velm;
  api.onOpenSettings = parts.onOpenSettings;
}
