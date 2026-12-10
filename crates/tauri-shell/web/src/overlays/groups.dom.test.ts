import type { CodeBotDesktopApi } from "@codebot/contracts/ipc";
import { describe, expect, it } from "vitest";
import { type OverlayGroups, useOverlayGroups } from "./groups";
import { isOverlaySurface } from "./surface";

describe("overlay groups of the Tauri shell", () => {
  it("puts the real island, dock and Picture in Picture calls into the mock and keeps the other browser calls", () => {
    const mockBrowser = { openPictureInPicture: () => "mock", listTabs: () => "mock tabs" };
    const api = { dynamicIsland: "mock", agentDock: "mock", browser: mockBrowser } as unknown as CodeBotDesktopApi;
    const real = () => "real";
    const groups = {
      dynamicIsland: { getPreference: real },
      agentDock: { getPresentation: real },
      browser: {
        openPictureInPicture: real,
        closePictureInPicture: real,
        dockPictureInPicture: real,
        hidePictureInPicture: real,
        onPictureInPictureEvent: real,
      },
    } as unknown as OverlayGroups;
    useOverlayGroups(api, groups);
    expect(api.dynamicIsland).toBe(groups.dynamicIsland);
    expect(api.agentDock).toBe(groups.agentDock);
    expect(api.browser.openPictureInPicture).toBe(real);
    expect(api.browser.onPictureInPictureEvent).toBe(real);
    expect((api.browser as unknown as typeof mockBrowser).listTabs()).toBe("mock tabs");
  });

  it("knows the overlay surfaces", () => {
    expect(isOverlaySurface("dynamic-island")).toBe(true);
    expect(isOverlaySurface("agent-dock")).toBe(true);
    expect(isOverlaySurface("browser-pip")).toBe(true);
    expect(isOverlaySurface("browser-dock")).toBe(false);
    expect(isOverlaySurface(null)).toBe(false);
  });
});
