// Extras of remote viewers of a hosted page against the real host and the test Chrome (never the user's browser): the
// cursor shape under the viewer's pointer, the page's copy, and the page size coming back after the viewer leaves.
// Local page only. Skipped when the host binary or the test Chrome is missing.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { createServer, type Server } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { BrowserCdpEngine } from "../../backend/browser-cdp";
import { type HostedViewerState, type RustPageRoute, routeEngine } from "../../backend/browser-rust-pages";
import { type BrowserHostEvent, RustBrowserHost, resolveBrowserHostBinary } from "./browser";

const target = process.env.CARGO_TARGET_DIR ?? "";
const binary = resolveBrowserHostBinary({ CARGO_TARGET_DIR: target });
const chromeRoot = join(
  process.env.CB_BROWSER_ROOT ??
    join(process.env.HOME ?? process.env.USERPROFILE ?? "", "Developer", "browser-test-root"),
  "chrome",
);
const built = target !== "" && existsSync(join(target, "debug", "codebot-browser-host"));
const hasChrome = existsSync(join(chromeRoot, "158.0.8127.107"));

const PAGE = `<!doctype html><meta charset=utf-8><title>viewer</title>
<body style="margin:0">
<a id=link href="/x" style="position:absolute;left:10px;top:10px;width:120px;height:30px;display:block">a link</a>
<input id=field style="position:absolute;left:10px;top:60px;width:200px;height:30px">
<div id=plain style="position:absolute;left:10px;top:120px;width:100px;height:30px"></div>
<div id=grab style="position:absolute;left:10px;top:170px;width:100px;height:30px;cursor:grab"></div>
<button id=copy style="position:absolute;left:10px;top:220px;width:120px;height:30px" onclick="navigator.clipboard.writeText('copied by the page').catch(()=>{})">copy</button>`;

interface Fixture {
  host: RustBrowserHost;
  base: string;
  dir: string;
  server: Server;
  events: BrowserHostEvent[];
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
  const dir = mkdtempSync(join(tmpdir(), "cb-browser-test-viewer-"));
  const server = createServer((_request, response) => {
    response.writeHead(200, { "content-type": "text/html" });
    response.end(PAGE);
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  process.env.CODEBOT_BROWSER_TESTS = "1";
  const host = new RustBrowserHost(binary);
  const events: BrowserHostEvent[] = [];
  host.onEvent((event) => events.push(event));
  await host.launch({ profile: join(dir, "profile"), chromeRoot, headless: true });
  fixture = {
    host,
    base: `http://127.0.0.1:${address && typeof address === "object" ? address.port : 0}`,
    dir,
    server,
    events,
  };
  return fixture;
}

const move = (x: number, y: number) =>
  ({
    type: "pointer",
    action: "move",
    x,
    y,
    button: "left",
    clickCount: 0,
    deltaX: 0,
    deltaY: 0,
    modifiers: 0,
  }) as const;

describe.skipIf(!built || !hasChrome)("remote viewer extras of a hosted page against the real host", () => {
  it("reports the cursor shape under the pointer while someone watches, only changes", async () => {
    const current = await start();
    const { tabId } = await current.host.openTab(`${current.base}/`);
    await current.host.navigate(tabId, `${current.base}/`, "load", 20_000);
    const cursors = () => current.events.flatMap((event) => (event.kind === "cursor" ? [event.cursor] : []));
    // Nobody watches: no event.
    await current.host.paneInput(tabId, move(20, 20));
    expect(cursors()).toEqual([]);
    await current.host.cursorWatch(tabId, true);
    await current.host.paneInput(tabId, move(20, 25));
    await current.host.paneInput(tabId, move(30, 25));
    await current.host.paneInput(tabId, move(20, 75));
    await current.host.paneInput(tabId, move(20, 135));
    await current.host.paneInput(tabId, move(20, 185));
    await vi.waitFor(() => expect(cursors()).toEqual(["pointer", "text", "default", "grab"]));
    await current.host.cursorWatch(tabId, false);
    await current.host.paneInput(tabId, move(20, 25));
    expect(cursors()).toHaveLength(4);
  }, 60_000);

  it("reports a copy the person makes in the page, and gives the page its size back when the viewer leaves", async () => {
    const current = await start();
    const { tabId } = await current.host.openTab(`${current.base}/`);
    await current.host.navigate(tabId, `${current.base}/`, "load", 20_000);
    await current.host.setViewport(tabId, 900, 700, 1);
    const copies: string[] = [];
    let subscribed = 0;
    const stub = { forContents: () => stub };
    const hub = {
      subscribe: () => {
        subscribed += 1;
        return Promise.resolve(() => Promise.resolve());
      },
    };
    const route: RustPageRoute = {
      host: current.host,
      hostTabId: () => tabId,
      state: () => ({ document: 1, secret: false, httpSignIn: false }),
      documentChanged: () => {},
      screencast: hub,
      // biome-ignore lint/nursery/noUnsafeTypeAssertion: the image is never used here.
      createImage: (png) => ({ png }) as never,
    };
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub with the engine methods the route reads.
    const engine = routeEngine(stub as unknown as BrowserCdpEngine, route);
    const stop = await Effect.runPromise(
      engine.startScreencast(
        {
          quality: 50,
          maxWidth: 800,
          maxHeight: 600,
          viewport: { width: 500, height: 400 },
          onPageCopy: (text) => copies.push(text),
        },
        () => {},
      ),
    );
    expect(subscribed).toBe(1);
    expect((await current.host.evaluate(tabId, "innerWidth + 'x' + innerHeight")).value).toBe("500x400");
    // The person clicks the page's copy button (a click gives the page the user activation its clipboard write needs).
    await current.host.paneInput(tabId, { ...move(30, 235), action: "down", clickCount: 1 });
    await current.host.paneInput(tabId, { ...move(30, 235), action: "up", clickCount: 1 });
    await vi.waitFor(() => expect(copies).toEqual(["copied by the page"]), { timeout: 15_000 });
    await Effect.runPromise(stop());
    expect((await current.host.evaluate(tabId, "innerWidth + 'x' + innerHeight")).value).toBe("900x700");
    // A page that never had a size of its own gets the window's again.
    const { tabId: other } = await current.host.openTab(`${current.base}/`);
    await current.host.navigate(other, `${current.base}/`, "load", 20_000);
    const before = (await current.host.evaluate(other, "innerWidth + 'x' + innerHeight")).value;
    const otherRoute: RustPageRoute = { ...route, hostTabId: () => other };
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub with the engine methods the route reads.
    const otherEngine = routeEngine(stub as unknown as BrowserCdpEngine, otherRoute);
    const stopOther = await Effect.runPromise(
      otherEngine.startScreencast(
        { quality: 50, maxWidth: 800, maxHeight: 600, viewport: { width: 321, height: 222 } },
        () => {},
      ),
    );
    expect((await current.host.evaluate(other, "innerWidth + 'x' + innerHeight")).value).toBe("321x222");
    await Effect.runPromise(stopOther());
    expect((await current.host.viewportGet(other)).width).toBeNull();
    await vi.waitFor(async () =>
      expect((await current.host.evaluate(other, "innerWidth + 'x' + innerHeight")).value).toBe(before),
    );
  }, 90_000);
});

export type { HostedViewerState };
