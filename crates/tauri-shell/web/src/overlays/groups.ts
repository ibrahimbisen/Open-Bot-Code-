// The overlay windows of the Tauri shell (Dynamic Island, agent dock, browser Picture in Picture). When the shell has
// them on (CODEBOT_TAURI_OVERLAYS=1, see crates/tauri-shell/src/overlays), the app keeps the preview mock for the rest of
// window.codebot but takes the real preload groups for these three features, so the renderer publishes to Rust and
// Rust opens the windows.
import type { CodeBotDesktopApi } from "@codebot/contracts/ipc";

type Browser = CodeBotDesktopApi["browser"];

export interface OverlayGroups {
  dynamicIsland: CodeBotDesktopApi["dynamicIsland"];
  agentDock: CodeBotDesktopApi["agentDock"];
  browser: Pick<
    Browser,
    | "openPictureInPicture"
    | "closePictureInPicture"
    | "dockPictureInPicture"
    | "hidePictureInPicture"
    | "onPictureInPictureEvent"
  >;
}

let loading: Promise<OverlayGroups | null> | undefined;

/** The real preload groups, once; `null` while the shell has the overlay windows off. */
export function overlayGroups(): Promise<OverlayGroups | null> {
  loading ??= load();
  return loading;
}

async function load(): Promise<OverlayGroups | null> {
  const tauri = window.__TAURI__;
  if (!tauri) return null;
  const state = await tauri.core
    .invoke("ipc_invoke", { channel: "shell:overlays-state", args: [] })
    .catch(() => null);
  if (!state) return null;
  await import("../../../../../src/preload/index");
  const real = window.codebot;
  return {
    dynamicIsland: real.dynamicIsland,
    agentDock: real.agentDock,
    browser: {
      openPictureInPicture: real.browser.openPictureInPicture,
      closePictureInPicture: real.browser.closePictureInPicture,
      dockPictureInPicture: real.browser.dockPictureInPicture,
      hidePictureInPicture: real.browser.hidePictureInPicture,
      onPictureInPictureEvent: real.browser.onPictureInPictureEvent,
    },
  };
}

/** Puts the real groups into a mock window.codebot. */
export function useOverlayGroups(api: CodeBotDesktopApi, groups: OverlayGroups): void {
  api.dynamicIsland = groups.dynamicIsland;
  api.agentDock = groups.agentDock;
  Object.assign(api.browser, groups.browser);
}
