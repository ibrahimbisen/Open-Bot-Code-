import { describe, expect, it, vi } from "vitest";
import { type FileLinkRoute, type FileLinkTarget, routeFileLink } from "./html-file-links";

function route(target: FileLinkTarget, options: Partial<FileLinkRoute> = {}) {
  const openInBrowser = vi.fn(async (_target: FileLinkTarget) => undefined);
  const openInApp = vi.fn();
  const result = routeFileLink({
    target,
    serverId: "local",
    hostedRuntime: false,
    openInBrowser,
    openInApp,
    ...options,
  });
  return { result, openInBrowser: options.openInBrowser ?? openInBrowser, openInApp: options.openInApp ?? openInApp };
}

describe("routeFileLink", () => {
  it("opens a local shared HTML file in the browser and not in the app", () => {
    const target = { kind: "shared", path: "~/CodeBot/Shared/token-saving-guide.html" } as const;
    const { result, openInBrowser, openInApp } = route(target);
    expect(result).toBe("browser");
    expect(openInBrowser).toHaveBeenCalledWith(target);
    expect(openInApp).not.toHaveBeenCalled();
  });

  it("opens a local workspace .htm file with an upper-case name in the browser", () => {
    const target = { kind: "workspace", agentId: "agent-1", path: "docs/INDEX.HTM" } as const;
    const { result, openInBrowser } = route(target);
    expect(result).toBe("browser");
    expect(openInBrowser).toHaveBeenCalledWith(target);
  });

  it.each(["notes.md", "report.pdf", "page.html.txt", "html", "folder/"])("keeps the in-app view for %s", (path) => {
    const { result, openInBrowser, openInApp } = route({ kind: "shared", path });
    expect(result).toBe("app");
    expect(openInBrowser).not.toHaveBeenCalled();
    expect(openInApp).toHaveBeenCalledOnce();
  });

  it("keeps the in-app view for an HTML file on a joined server", () => {
    const { result, openInBrowser, openInApp } = route(
      { kind: "workspace", agentId: "agent-1", path: "site/index.html" },
      { serverId: "remote-server" },
    );
    expect(result).toBe("app");
    expect(openInBrowser).not.toHaveBeenCalled();
    expect(openInApp).toHaveBeenCalledOnce();
  });

  it("keeps the in-app view for an HTML file in the web client", () => {
    const { result, openInBrowser, openInApp } = route(
      { kind: "shared", path: "~/CodeBot/Shared/page.html" },
      { hostedRuntime: true },
    );
    expect(result).toBe("app");
    expect(openInBrowser).not.toHaveBeenCalled();
    expect(openInApp).toHaveBeenCalledOnce();
  });

  it("falls back to the in-app view when the browser open fails", async () => {
    const openInApp = vi.fn();
    const openInBrowser = vi.fn(async () => {
      throw new Error("File not found");
    });
    const { result } = route({ kind: "shared", path: "~/CodeBot/Shared/missing.html" }, { openInBrowser, openInApp });
    expect(result).toBe("browser");
    await vi.waitFor(() => expect(openInApp).toHaveBeenCalledOnce());
  });
});
