import { describe, expect, it } from "vitest";
import { canCheckRendererPermission, canRequestRendererPermission } from "./renderer-permissions";

const developmentUrl = "http://localhost:5173";

describe("renderer permissions", () => {
  it("allows sanitized clipboard writes only from the trusted renderer", () => {
    expect(canCheckRendererPermission("clipboard-sanitized-write", developmentUrl, {}, developmentUrl)).toBe(true);
    expect(
      canRequestRendererPermission(
        "clipboard-sanitized-write",
        { requestingUrl: `${developmentUrl}/settings`, isMainFrame: true },
        developmentUrl,
      ),
    ).toBe(true);
    expect(canCheckRendererPermission("clipboard-sanitized-write", "https://example.com", {}, developmentUrl)).toBe(
      false,
    );
    expect(canCheckRendererPermission("clipboard-read", developmentUrl, {}, developmentUrl)).toBe(false);
  });

  it("keeps media access limited to audio from the trusted renderer", () => {
    expect(canCheckRendererPermission("media", developmentUrl, { mediaType: "audio" }, developmentUrl)).toBe(true);
    expect(canCheckRendererPermission("media", developmentUrl, { mediaType: "video" }, developmentUrl)).toBe(false);
    expect(
      canRequestRendererPermission(
        "media",
        { requestingUrl: developmentUrl, isMainFrame: true, mediaTypes: ["audio"] },
        developmentUrl,
      ),
    ).toBe(true);
    expect(
      canRequestRendererPermission(
        "media",
        { requestingUrl: developmentUrl, isMainFrame: true, mediaTypes: ["audio", "video"] },
        developmentUrl,
      ),
    ).toBe(false);
  });

  it("allows the device location only for the trusted renderer", () => {
    expect(canCheckRendererPermission("geolocation", developmentUrl, {}, developmentUrl)).toBe(true);
    expect(
      canRequestRendererPermission("geolocation", { requestingUrl: developmentUrl, isMainFrame: true }, developmentUrl),
    ).toBe(true);
    expect(canCheckRendererPermission("geolocation", "https://example.com", {}, developmentUrl)).toBe(false);
    expect(
      canRequestRendererPermission(
        "geolocation",
        { requestingUrl: "https://example.com", isMainFrame: true },
        developmentUrl,
      ),
    ).toBe(false);
    expect(
      canRequestRendererPermission(
        "geolocation",
        { requestingUrl: "codebot-visual://file/attachment-1", isMainFrame: false },
        developmentUrl,
      ),
    ).toBe(false);
  });

  it("lets only the trusted window itself go full screen, as a Velm presentation does", () => {
    expect(
      canRequestRendererPermission("fullscreen", { requestingUrl: developmentUrl, isMainFrame: true }, developmentUrl),
    ).toBe(true);
    expect(
      canRequestRendererPermission(
        "fullscreen",
        { requestingUrl: "codebot-app://app/index.html", isMainFrame: true },
        developmentUrl,
      ),
    ).toBe(true);
    expect(
      canRequestRendererPermission(
        "fullscreen",
        { requestingUrl: `${developmentUrl}/velm/boards.html`, isMainFrame: false },
        developmentUrl,
      ),
    ).toBe(false);
    expect(
      canRequestRendererPermission(
        "fullscreen",
        { requestingUrl: "codebot-visual://file/attachment-1", isMainFrame: false },
        developmentUrl,
      ),
    ).toBe(false);
    expect(
      canRequestRendererPermission(
        "fullscreen",
        { requestingUrl: "https://example.com", isMainFrame: true },
        developmentUrl,
      ),
    ).toBe(false);
  });

  it("refuses a frame inside the trusted window, such as a visual reply", () => {
    const visualFrame = { requestingUrl: "codebot-visual://file/attachment-1", isMainFrame: false };
    expect(canRequestRendererPermission("clipboard-sanitized-write", visualFrame, developmentUrl)).toBe(false);
    expect(
      canRequestRendererPermission(
        "media",
        { requestingUrl: developmentUrl, isMainFrame: false, mediaTypes: ["audio"] },
        developmentUrl,
      ),
    ).toBe(false);
  });

  it("gives loopback access only to the trusted Velm page, never the local network", () => {
    const velm = `${developmentUrl}/velm/boards.html`;
    for (const permission of ["local-network-access", "loopback-network"]) {
      expect(
        canRequestRendererPermission(permission, { requestingUrl: velm, isMainFrame: false }, developmentUrl),
      ).toBe(true);
      expect(canCheckRendererPermission(permission, developmentUrl, { requestingUrl: velm }, developmentUrl)).toBe(
        true,
      );
      expect(
        canRequestRendererPermission(
          permission,
          { requestingUrl: `${developmentUrl}/settings`, isMainFrame: false },
          developmentUrl,
        ),
      ).toBe(false);
      expect(
        canRequestRendererPermission(
          permission,
          { requestingUrl: "https://example.com/velm/boards.html", isMainFrame: false },
          developmentUrl,
        ),
      ).toBe(false);
      expect(canCheckRendererPermission(permission, developmentUrl, {}, developmentUrl)).toBe(false);
      expect(
        canCheckRendererPermission(
          permission,
          "https://example.com",
          { requestingUrl: "https://example.com/velm/" },
          developmentUrl,
        ),
      ).toBe(false);
    }
    expect(
      canRequestRendererPermission("local-network", { requestingUrl: velm, isMainFrame: false }, developmentUrl),
    ).toBe(false);
    expect(
      canRequestRendererPermission("geolocation", { requestingUrl: velm, isMainFrame: false }, developmentUrl),
    ).toBe(false);
  });
});
