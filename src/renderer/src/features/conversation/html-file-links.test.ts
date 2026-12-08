import { describe, expect, it, vi } from "vitest";
import { type FileOpenRoute, routeFileOpen } from "./html-file-links";

function route(name: string, options: Partial<FileOpenRoute> = {}) {
  const openInBrowser = vi.fn(async () => undefined);
  const openInApp = vi.fn();
  const result = routeFileOpen({
    name,
    serverId: "local",
    hostedRuntime: false,
    openInBrowser,
    openInApp,
    ...options,
  });
  return { result, openInBrowser: options.openInBrowser ?? openInBrowser, openInApp: options.openInApp ?? openInApp };
}

describe("routeFileOpen", () => {
  it.each([
    ["a shared file link", "~/CodeBot/Shared/token-saving-guide.html"],
    ["a workspace file link with an upper-case .htm name", "docs/INDEX.HTM"],
    ["the open button of an attachment card", "token-saving-guide.html"],
  ])("opens %s to a local HTML file in the browser and not in the app", (_label, name) => {
    const { result, openInBrowser, openInApp } = route(name);
    expect(result).toBe("browser");
    expect(openInBrowser).toHaveBeenCalledOnce();
    expect(openInApp).not.toHaveBeenCalled();
  });

  it.each(["notes.md", "report.pdf", "page.html.txt", "html", "folder/"])(
    "keeps the in-app behavior for %s",
    (name) => {
      const { result, openInBrowser, openInApp } = route(name);
      expect(result).toBe("app");
      expect(openInBrowser).not.toHaveBeenCalled();
      expect(openInApp).toHaveBeenCalledOnce();
    },
  );

  it("keeps the in-app behavior for an HTML file on a joined server", () => {
    const { result, openInBrowser, openInApp } = route("site/index.html", { serverId: "remote-server" });
    expect(result).toBe("app");
    expect(openInBrowser).not.toHaveBeenCalled();
    expect(openInApp).toHaveBeenCalledOnce();
  });

  it("keeps the in-app behavior for an HTML file in the web client", () => {
    const { result, openInBrowser, openInApp } = route("page.html", { hostedRuntime: true });
    expect(result).toBe("app");
    expect(openInBrowser).not.toHaveBeenCalled();
    expect(openInApp).toHaveBeenCalledOnce();
  });

  it("falls back to the in-app view when the browser open fails", async () => {
    const openInApp = vi.fn();
    const openInBrowser = vi.fn(async () => {
      throw new Error("File not found");
    });
    const { result } = route("missing.html", { openInBrowser, openInApp });
    expect(result).toBe("browser");
    await vi.waitFor(() => expect(openInApp).toHaveBeenCalledOnce());
  });
});
