// Drives the real host binary and the test Chrome (Chrome for Testing, never the user's browser): a local page is
// streamed into the hosted pane, the person's click, typing, wheel and a resize reach the page, and a download from a
// local server arrives as a download event. Skipped when the host binary or the test Chrome is missing.
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer, type Server } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { BrowserLiveViewEvent } from "@codebot/contracts/ipc";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RustBrowserHost, resolveBrowserHostBinary } from "./browser";
import { HostedDownloads } from "./browser-downloads";
import { RustHostedView } from "./browser-pane";

const target = process.env.CARGO_TARGET_DIR ?? "";
const binary = resolveBrowserHostBinary({ CARGO_TARGET_DIR: target });
const chromeRoot = join(
  process.env.CB_BROWSER_ROOT ??
    join(process.env.HOME ?? process.env.USERPROFILE ?? "", "Developer", "browser-test-root"),
  "chrome",
);
const built = target !== "" && existsSync(join(target, "debug", "codebot-browser-host"));
const hasChrome = existsSync(join(chromeRoot, "158.0.8127.107"));

const PAGE = `<!doctype html><meta charset=utf-8><title>pane</title>
<body style="margin:0">
<button id=b style="position:absolute;left:100px;top:50px;width:120px;height:40px" onclick="window.clicks=(window.clicks||0)+1;document.title='clicked '+window.clicks">Click me</button>
<input id=t style="position:absolute;left:100px;top:120px;width:300px;height:30px" aria-label=Name>
<a id=d href="/file.txt" style="position:absolute;left:100px;top:180px">Download</a>
<div style="position:absolute;top:400px;height:3000px;width:10px"></div>
<script>window.clicks=0;</script>`;

interface Fixture {
  server: Server;
  url: string;
  host: RustBrowserHost;
  dir: string;
}

let fixture: Fixture | undefined;

afterEach(async () => {
  const current = fixture;
  fixture = undefined;
  if (!current) return;
  await current.host.closeBrowser().catch(() => undefined);
  current.host.close();
  current.server.close();
  rmSync(current.dir, { recursive: true, force: true });
});

async function start(): Promise<Fixture> {
  const dir = mkdtempSync(join(tmpdir(), "cb-browser-test-pane-"));
  const server = createServer((request, response) => {
    if (request.url === "/file.txt") {
      response.writeHead(200, {
        "content-type": "application/octet-stream",
        "content-disposition": 'attachment; filename="file.txt"',
      });
      response.end("hello download");
      return;
    }
    response.writeHead(200, { "content-type": "text/html" });
    response.end(PAGE);
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  const url = `http://127.0.0.1:${address && typeof address === "object" ? address.port : 0}/`;
  const host = new RustBrowserHost(binary);
  await host.launch({ profile: join(dir, "profile"), chromeRoot, headless: true, downloadDir: join(dir, "downloads") });
  fixture = { server, url, host, dir };
  return fixture;
}

const evaluate = async (host: RustBrowserHost, tabId: string, expression: string) =>
  (await host.evaluate(tabId, expression)).value;

describe.skipIf(!built || !hasChrome)("hosted pane against the real host", () => {
  it("streams frames, takes click, typing, wheel and resize, and reports a download", async () => {
    const { host, url, dir } = await start();
    const { tabId } = await host.openTab(url);
    await host.navigate(tabId, url, "load", 20_000);

    const events: BrowserLiveViewEvent[] = [];
    const view = new RustHostedView({
      host,
      hostTabId: (id) => (id === "ts" ? tabId : undefined),
      emit: (event) => {
        events.push(event);
        // The renderer draws a frame and acknowledges it.
        if (event.type === "frame") setTimeout(() => view.sendInput({ type: "ack", sequence: event.sequence }), 5);
      },
      resizeDelayMs: 0,
    });
    const completed: string[] = [];
    const downloads = new HostedDownloads({
      directory: join(dir, "downloads"),
      reporter: () => ({
        note: () => {},
        stopped: (message) => completed.push(`stopped ${message}`),
        completed: (path) => completed.push(path),
        active: () => {},
        activeCount: () => 0,
      }),
    });
    host.onEvent((event) => {
      view.handleHostEvent(event);
      if (event.kind === "download") downloads.handle(event);
    });

    // Start: needs the tab shown (panel size), then frames arrive.
    await view.start("ts", 1);
    view.show("ts", { width: 800, height: 600, scale: 1 });
    const frames = () => events.flatMap((event) => (event.type === "frame" ? [event] : []));
    await vi.waitFor(() => expect(frames().length).toBeGreaterThan(0), { timeout: 15_000 });
    const first = frames()[0];
    expect(first?.image.length).toBeGreaterThan(100);
    // JPEG magic bytes: the data is a real image.
    expect([first?.image[0], first?.image[1]]).toEqual([0xff, 0xd8]);
    expect(await evaluate(host, tabId, "innerWidth + 'x' + innerHeight")).toBe("800x600");

    // Click on the button: fractions of the frame, as the canvas sends them.
    const frameWidth = first?.width ?? 800;
    const frameHeight = first?.height ?? 600;
    const at = (x: number, y: number) => ({ x: x / frameWidth, y: y / frameHeight, sequence: first?.sequence ?? 1 });
    const pointer = (action: "move" | "down" | "up" | "wheel", x: number, y: number, over: { deltaY?: number } = {}) =>
      view.sendInput({
        type: "pointer",
        action,
        ...at(x, y),
        button: "left",
        clickCount: 1,
        deltaX: 0,
        deltaY: 0,
        modifiers: 0,
        ...over,
      });
    pointer("move", 160, 70);
    pointer("down", 160, 70);
    pointer("up", 160, 70);
    await vi.waitFor(async () => expect(await evaluate(host, tabId, "window.clicks")).toBe(1), { timeout: 10_000 });

    // Typing into the input: click it, then key events with text.
    pointer("move", 200, 135);
    pointer("down", 200, 135);
    pointer("up", 200, 135);
    for (const letter of "hi") {
      const key = { key: letter, code: `Key${letter.toUpperCase()}`, modifiers: 0 };
      view.sendInput({ type: "key", action: "down", ...key, text: "" });
      view.sendInput({ type: "key", action: "char", ...key, text: letter });
      view.sendInput({ type: "key", action: "up", ...key, text: "" });
    }
    await vi.waitFor(async () => expect(await evaluate(host, tabId, "document.getElementById('t').value")).toBe("hi"), {
      timeout: 10_000,
    });

    // Wheel scrolls the page.
    pointer("wheel", 300, 300, { deltaY: 200 });
    await vi.waitFor(async () => expect(Number(await evaluate(host, tabId, "scrollY"))).toBeGreaterThan(0), {
      timeout: 10_000,
    });

    // Resize: the viewport follows with the display scale factor.
    view.show("ts", { width: 1000, height: 700, scale: 2 });
    await vi.waitFor(() => expect(frames().at(-1)).toMatchObject({ width: 1000, height: 700 }), { timeout: 10_000 });
    await vi.waitFor(
      async () =>
        expect(await evaluate(host, tabId, "innerWidth + 'x' + innerHeight + '@' + devicePixelRatio")).toBe(
          "1000x700@2",
        ),
      { timeout: 10_000 },
    );

    // Hidden: the screencast stops (no more frames).
    view.show(null);
    await view.settled();
    const stoppedAt = frames().length;
    // A page change after the stop would make a running screencast send a frame; the host answers after it would have.
    await evaluate(host, tabId, "document.body.style.background = 'red'");
    await host.location(tabId);
    expect(frames().length).toBe(stoppedAt);

    // Download: a link click starts a download from the local server; the event reaches the tracker and the file exists.
    view.show("ts", { width: 800, height: 600, scale: 1 });
    await vi.waitFor(() => expect(frames().length).toBeGreaterThan(stoppedAt), { timeout: 10_000 });
    await evaluate(host, tabId, "scrollTo(0, 0)");
    await vi.waitFor(async () => expect(await evaluate(host, tabId, "scrollY")).toBe(0), { timeout: 10_000 });
    const linkX = Number(await evaluate(host, tabId, "document.getElementById('d').getBoundingClientRect().x + 5"));
    const linkY = Number(await evaluate(host, tabId, "document.getElementById('d').getBoundingClientRect().y + 5"));
    const latest = frames().at(-1);
    const [lx, ly] = [linkX, linkY];
    view.sendInput({
      type: "pointer",
      action: "down",
      x: lx / (latest?.width ?? 800),
      y: ly / (latest?.height ?? 600),
      sequence: latest?.sequence ?? 1,
      button: "left",
      clickCount: 1,
      deltaX: 0,
      deltaY: 0,
      modifiers: 0,
    });
    view.sendInput({
      type: "pointer",
      action: "up",
      x: lx / (latest?.width ?? 800),
      y: ly / (latest?.height ?? 600),
      sequence: latest?.sequence ?? 1,
      button: "left",
      clickCount: 1,
      deltaX: 0,
      deltaY: 0,
      modifiers: 0,
    });
    await vi.waitFor(() => expect(completed.length).toBeGreaterThan(0), { timeout: 15_000 });
    expect(completed[0]).toBe(join(dir, "downloads", "file.txt"));
    expect(readFileSync(completed[0] ?? "", "utf8")).toBe("hello download");

    await view.stop();
  }, 90_000);
});
