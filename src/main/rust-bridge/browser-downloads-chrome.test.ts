// Download limits of hosted tabs against the real host and the test Chrome (never the user's browser): at most 4 active
// downloads, a size limit, and a real cancel in the host, with a local server only. Skipped without the host binary or Chrome.
import { existsSync, mkdtempSync, readdirSync, rmSync } from "node:fs";
import { createServer, type ServerResponse } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { type BrowserHostEvent, RustBrowserHost, resolveBrowserHostBinary } from "./browser";
import { type DownloadReporter, type HostDownloadEvent, HostedDownloads } from "./browser-downloads";

const target = process.env.CARGO_TARGET_DIR ?? "";
const binary = resolveBrowserHostBinary({ CARGO_TARGET_DIR: target });
const chromeRoot = join(
  process.env.CB_BROWSER_ROOT ??
    join(process.env.HOME ?? process.env.USERPROFILE ?? "", "Developer", "browser-test-root"),
  "chrome",
);
const built = target !== "" && existsSync(join(target, "debug", "codebot-browser-host"));
const hasChrome = existsSync(join(chromeRoot, "158.0.8127.107"));

let cleanup: (() => Promise<void>) | undefined;
afterEach(async () => {
  const run = cleanup;
  cleanup = undefined;
  await run?.();
});

interface Setup {
  host: RustBrowserHost;
  tabId: string;
  base: string;
  dir: string;
  log: string[];
  canceled: string[];
  events: BrowserHostEvent[];
  open: Set<ServerResponse>;
  downloads: HostedDownloads;
  active: () => number;
}

async function setup(limits: { maxActive: number; maxBytes: number }): Promise<Setup> {
  const dir = mkdtempSync(join(tmpdir(), "cb-browser-test-downloads-"));
  const open = new Set<ServerResponse>();
  const server = createServer((request, response) => {
    // An endless stream (no length) that sends 16 KiB every 20 ms until the client goes away.
    response.writeHead(200, {
      "content-type": "application/octet-stream",
      "content-disposition": `attachment; filename="${(request.url ?? "/x").slice(1)}.bin"`,
    });
    open.add(response);
    const timer = setInterval(() => response.write(Buffer.alloc(16 * 1024, 1)), 20);
    response.on("close", () => {
      clearInterval(timer);
      open.delete(response);
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  const base = `http://127.0.0.1:${address && typeof address === "object" ? address.port : 0}`;
  process.env.CODEBOT_BROWSER_TESTS = "1";
  const host = new RustBrowserHost(binary);
  const events: BrowserHostEvent[] = [];
  host.onEvent((event) => events.push(event));
  await host.launch({ profile: join(dir, "profile"), chromeRoot, headless: true, downloadDir: join(dir, "downloads") });
  const { tabId } = await host.openTab("about:blank");
  const log: string[] = [];
  const canceled: string[] = [];
  let active = 0;
  const reporter: DownloadReporter = {
    note: () => {},
    stopped: (message) => log.push(message),
    completed: (path) => log.push(`completed ${path}`),
    active: (delta) => {
      active += delta;
    },
    activeCount: () => active,
  };
  const downloads = new HostedDownloads({
    reporter: () => reporter,
    directory: join(dir, "downloads"),
    limits: { ...limits, tooLarge: "TOO LARGE" },
    cancel: (guid) => {
      canceled.push(guid);
      return host.cancelDownload(guid);
    },
  });
  host.onEvent((event) => {
    if (event.kind === "download") downloads.handle(event satisfies HostDownloadEvent);
  });
  cleanup = async () => {
    for (const response of open) response.destroy();
    await host.closeBrowser().catch(() => undefined);
    host.close();
    server.close();
    rmSync(dir, { recursive: true, force: true });
  };
  return { host, tabId, base, dir, log, canceled, events, open, downloads, active: () => active };
}

const downloadEvents = (events: BrowserHostEvent[], guid: string) =>
  events.filter((event) => event.kind === "download" && event.guid === guid);

describe.skipIf(!built || !hasChrome)("download limits of hosted tabs against the real host", () => {
  it("cancels a download that grows past the size limit and leaves no file", async () => {
    const s = await setup({ maxActive: 4, maxBytes: 256 * 1024 });
    await s.host.navigate(s.tabId, `${s.base}/big`, "load", 10_000).catch(() => undefined);
    await vi.waitFor(() => expect(s.log).toContain("TOO LARGE"), { timeout: 20_000 });
    expect(s.canceled).toHaveLength(1);
    const guid = s.canceled[0] ?? "";
    await vi.waitFor(() =>
      expect(downloadEvents(s.events, guid).some((e) => e.kind === "download" && e.state === "canceled")).toBe(true),
    );
    // The server's stream was closed by the browser and the active count is back to zero.
    await vi.waitFor(() => expect(s.open.size).toBe(0), { timeout: 10_000 });
    expect(s.active()).toBe(0);
    expect(s.log.filter((line) => line === "TOO LARGE")).toHaveLength(1);
    const files = readdirSync(join(s.dir, "downloads")).filter((name) => !name.endsWith(".crdownload"));
    expect(files).toEqual([]);
  }, 60_000);

  it("refuses the fifth active download and cancels it; the other four keep going", async () => {
    const s = await setup({ maxActive: 4, maxBytes: 1024 * 1024 * 1024 });
    for (const name of ["a", "b", "c", "d"])
      await s.host.navigate(s.tabId, `${s.base}/${name}`, "load", 10_000).catch(() => undefined);
    await vi.waitFor(() => expect(s.active()).toBe(4), { timeout: 20_000 });
    await s.host.navigate(s.tabId, `${s.base}/e`, "load", 10_000).catch(() => undefined);
    await vi.waitFor(
      () =>
        expect(s.log).toContain(
          "Download refused: 4 downloads are already in progress. No file was saved. Try again when one is done.",
        ),
      { timeout: 20_000 },
    );
    expect(s.canceled).toHaveLength(1);
    const guid = s.canceled[0] ?? "";
    await vi.waitFor(() =>
      expect(downloadEvents(s.events, guid).some((e) => e.kind === "download" && e.state === "canceled")).toBe(true),
    );
    // Four streams are still open, the refused one is closed.
    await vi.waitFor(() => expect(s.open.size).toBe(4), { timeout: 10_000 });
    expect(s.active()).toBe(4);
  }, 90_000);
});
