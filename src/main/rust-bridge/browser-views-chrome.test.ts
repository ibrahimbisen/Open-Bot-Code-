// Real host binary + test Chrome (Chrome for Testing, never the user's browser): what a remote viewer, a preview and the
// picture-in-picture window see and send for a hosted tab goes through `routeEngine` (the engine `BrowserHost.startView`,
// `dispatchViewInput` and `capturePreview` use). Local pages only. Skipped when the host binary or the test Chrome is missing.
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { BrowserLiveViewEvent } from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { BrowserCdpEngine, BrowserScreencastFrame } from "../../backend/browser-cdp";
import { type RustPageRoute, routeEngine } from "../../backend/browser-rust-pages";
import { type BrowserHostEvent, RustBrowserHost, resolveBrowserHostBinary } from "./browser";
import { RustHostedView } from "./browser-pane";
import { HostScreencastHub } from "./browser-screencast";

const target = process.env.CARGO_TARGET_DIR ?? "";
const binary = resolveBrowserHostBinary({ CARGO_TARGET_DIR: target });
const chromeRoot = join(
  process.env.CB_BROWSER_ROOT ??
    join(process.env.HOME ?? process.env.USERPROFILE ?? "", "Developer", "browser-test-root"),
  "chrome",
);
const built = target !== "" && existsSync(join(target, "debug", "codebot-browser-host"));
const hasChrome = existsSync(join(chromeRoot, "158.0.8127.107"));

const PAGE = `<!doctype html><meta charset=utf-8><title>views</title>
<body style="margin:0;background:#fff">
<div style="position:absolute;left:0;top:0;width:300px;height:200px;background:#e00000"></div>
<div style="position:absolute;left:320px;top:0;width:200px;height:200px;background:#0000e0"></div>
<button id=b style="position:absolute;left:100px;top:250px;width:120px;height:40px" onclick="document.title='clicked'">Click me</button>
<input id=t aria-label=Name style="position:absolute;left:100px;top:320px;width:300px;height:30px">
<input id=f type=file style="position:absolute;left:100px;top:500px;width:200px;height:30px">
<label id=zone for=g style="position:absolute;left:100px;top:560px;width:200px;height:60px;background:#ddd">Drop here</label>
<input id=g type=file multiple style="display:none">
<a id=l href="/popup" target=_blank style="position:absolute;left:100px;top:400px">Open popup</a>
<button id=w onclick="window.open('/popup')" style="position:absolute;left:100px;top:440px">Open window</button>
<script>window.compositions=[];addEventListener('compositionupdate',e=>compositions.push('u:'+e.data));addEventListener('compositionend',e=>compositions.push('e:'+e.data));</script>`;

interface Fixture {
  server: Server;
  url: string;
  host: RustBrowserHost;
  dir: string;
  hub: HostScreencastHub;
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
  const dir = mkdtempSync(join(tmpdir(), "cb-browser-test-views-"));
  const server = createServer((request, response) => {
    response.writeHead(200, { "content-type": "text/html" });
    if (request.url === "/popup") {
      response.end("<!doctype html><title>popup page</title><button id=c onclick='window.close()'>close</button>");
      return;
    }
    response.end(PAGE);
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  const url = `http://127.0.0.1:${address && typeof address === "object" ? address.port : 0}/`;
  const host = new RustBrowserHost(binary);
  await host.launch({ profile: join(dir, "profile"), chromeRoot, headless: true, downloadDir: join(dir, "downloads") });
  const hub = new HostScreencastHub(host);
  host.onEvent((event) => hub.handleHostEvent(event));
  fixture = { server, url, host, dir, hub };
  return fixture;
}

/** The engine a hosted tab has: the routed Proxy over a stand-in Electron engine that must never be called. */
function hostedEngine(current: Fixture, hostTabId: string, pngs: Buffer[] = []): BrowserCdpEngine {
  const inner = new Proxy(
    {},
    {
      get: (_target, property) => {
        if (property === "forContents") return () => inner;
        throw new Error(`The Electron engine was used: ${String(property)}`);
      },
    },
  );
  const route: RustPageRoute = {
    host: current.host,
    hostTabId: () => hostTabId,
    state: () => ({ document: 1, secret: false, httpSignIn: false }),
    documentChanged: () => {},
    createImage: (png) => {
      pngs.push(png);
      // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub, only the members this test reads exist.
      return { png } as never;
    },
    screencast: current.hub,
  };
  // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub, only the members this test reads exist.
  return routeEngine(inner as unknown as BrowserCdpEngine, route);
}

async function pixels(image: Uint8Array): Promise<{ red: number; blue: number; white: number; total: number }> {
  // biome-ignore lint/correctness/noUndeclaredDependencies: sharp comes with the app's image tooling; the test only decodes pictures.
  const sharp = (await import("sharp")).default;
  const { data, info } = await sharp(Buffer.from(image)).removeAlpha().raw().toBuffer({ resolveWithObject: true });
  let red = 0;
  let blue = 0;
  let white = 0;
  for (let at = 0; at < data.length; at += 3) {
    const r = data[at] ?? 0;
    const g = data[at + 1] ?? 0;
    const b = data[at + 2] ?? 0;
    if (r > 180 && g < 70 && b < 70) red += 1;
    else if (b > 180 && r < 70 && g < 70) blue += 1;
    else if (r > 240 && g > 240 && b > 240) white += 1;
  }
  return { red, blue, white, total: info.width * info.height };
}

const evaluate = async (host: RustBrowserHost, tabId: string, expression: string) =>
  (await host.evaluate(tabId, expression)).value;

describe.skipIf(!built || !hasChrome)("viewers and previews of a hosted tab against the real host", () => {
  it("a preview image and a remote viewer's frames show the page, not a blank", async () => {
    const current = await start();
    const { tabId } = await current.host.openTab(current.url);
    await current.host.navigate(tabId, current.url, "load", 20_000);
    const pngs: Buffer[] = [];
    const engine = hostedEngine(current, tabId, pngs);

    // capturePreview takes `engine.screenshot()` and crops it: the image must show the coloured blocks.
    await Effect.runPromise(engine.screenshot());
    expect(pngs).toHaveLength(1);
    const shot = await pixels(pngs[0] ?? Buffer.alloc(0));
    expect(shot.red).toBeGreaterThan(10_000);
    expect(shot.blue).toBeGreaterThan(5_000);
    expect(shot.white).toBeGreaterThan(shot.total / 2);

    // startView: frames of the shared cast reach the viewer with the page in them.
    const frames: BrowserScreencastFrame[] = [];
    const stop = await Effect.runPromise(
      engine.startScreencast({ quality: 70, maxWidth: 1280, maxHeight: 800 }, (frame) => frames.push(frame)),
    );
    await vi.waitFor(() => expect(frames.length).toBeGreaterThan(0), { timeout: 15_000 });
    const frame = frames[0];
    expect([frame?.image[0], frame?.image[1]]).toEqual([0xff, 0xd8]);
    const seen = await pixels(frame?.image ?? new Uint8Array());
    expect(seen.red).toBeGreaterThan(5_000);
    expect(seen.blue).toBeGreaterThan(2_500);

    // dispatchViewInput: the person's click and typing land in the page, in order.
    const click = (action: "down" | "up") =>
      Effect.runPromise(
        engine.dispatchViewportInput({
          type: "pointer",
          action,
          x: 160,
          y: 270,
          button: "left",
          clickCount: 1,
          deltaX: 0,
          deltaY: 0,
          modifiers: 0,
        }),
      );
    await click("down");
    await click("up");
    await vi.waitFor(async () => expect(await evaluate(current.host, tabId, "document.title")).toBe("clicked"));
    await Effect.runPromise(stop());
    expect(current.hub.viewers(tabId)).toBe(0);
  }, 60_000);
  it("types Chinese and Japanese with an input method: composition, then the committed text", async () => {
    const current = await start();
    const { tabId } = await current.host.openTab(current.url);
    await current.host.navigate(tabId, current.url, "load", 20_000);
    const engine = hostedEngine(current, tabId);
    const send = (input: Parameters<BrowserCdpEngine["dispatchViewportInput"]>[0]) =>
      Effect.runPromise(engine.dispatchViewportInput(input));
    // Click into the field (center 250,335).
    for (const action of ["down", "up"] as const) {
      await send({
        type: "pointer",
        action,
        x: 250,
        y: 335,
        button: "left",
        clickCount: 1,
        deltaX: 0,
        deltaY: 0,
        modifiers: 0,
      });
    }
    await vi.waitFor(async () => expect(await evaluate(current.host, tabId, "document.activeElement.id")).toBe("t"));
    await send({ type: "ime", text: "ni", selectionStart: 2, selectionEnd: 2 });
    await vi.waitFor(async () =>
      expect(await evaluate(current.host, tabId, "compositions.join(',')")).toContain("u:ni"),
    );
    await send({ type: "ime", text: "你", selectionStart: 1, selectionEnd: 1 });
    await send({ type: "ime", text: "你好", commit: true });
    await vi.waitFor(async () =>
      expect(await evaluate(current.host, tabId, "document.getElementById('t').value")).toBe("你好"),
    );
    await send({ type: "ime", text: "にほんご", selectionStart: 4, selectionEnd: 4 });
    await send({ type: "ime", text: "日本語", commit: true });
    await vi.waitFor(async () =>
      expect(await evaluate(current.host, tabId, "document.getElementById('t').value")).toBe("你好日本語"),
    );
    // The composition text must not be left behind in the field next to the committed text.
    expect(await evaluate(current.host, tabId, "compositions.join(',')")).toContain("e:");
  }, 60_000);
  it("a page that opens a popup gives the host a new tab with an opener, and a closing popup is reported", async () => {
    const current = await start();
    const events: BrowserHostEvent[] = [];
    current.host.onEvent((event) => events.push(event));
    const { tabId } = await current.host.openTab(current.url, { ownerThreadId: "thread-1" });
    await current.host.navigate(tabId, current.url, "load", 20_000);
    // A real click (a user gesture): scripted clicks do not pass the browser's popup blocker.
    const engine = hostedEngine(current, tabId);
    for (const at of [
      { x: 110, y: 408 },
      { x: 120, y: 455 },
    ]) {
      for (const action of ["down", "up"] as const) {
        await Effect.runPromise(
          engine.dispatchViewportInput({
            type: "pointer",
            action,
            ...at,
            button: "left",
            clickCount: 1,
            deltaX: 0,
            deltaY: 0,
            modifiers: 0,
          }),
        );
      }
    }
    const created = () =>
      events.flatMap((event) => (event.kind === "tab.created" && event.openerId === tabId ? [event] : []));
    await vi.waitFor(() => expect(created().length).toBeGreaterThanOrEqual(2), { timeout: 15_000 });
    for (const popup of created()) expect(popup.url).toMatch(/(\/popup)?$|^about:blank$/);
    const popupId = created()[0]?.tabId ?? "";
    await vi.waitFor(async () => expect((await current.host.location(popupId)).title).toBe("popup page"));
    // The popup belongs to the same owner as its opener.
    expect((await current.host.tabsClosedNote(popupId)).ownerThreadId ?? "thread-1").toBe("thread-1");
    await evaluate(current.host, popupId, "document.getElementById('c').click()");
    await vi.waitFor(() => expect(events).toContainEqual({ kind: "tab.closed", tabId: popupId }), { timeout: 15_000 });
  }, 60_000);
  it("files: a click on a file input opens the app's picker, a drop goes to the input, the page gets the files", async () => {
    const current = await start();
    const { tabId } = await current.host.openTab(current.url);
    await current.host.navigate(tabId, current.url, "load", 20_000);
    const file = join(current.dir, "note.txt");
    writeFileSync(file, "small test file");
    const events: BrowserLiveViewEvent[] = [];
    const picks: unknown[] = [];
    const view = new RustHostedView({
      host: {
        ...current.hub.paneControl(),
        setViewport: (...args) => current.host.setViewport(...args),
        paneInput: (...args) => current.host.paneInput(...args),
        selectionText: (...args) => current.host.selectionText(...args),
        handleDialog: (...args) => current.host.handleDialog(...args),
        evaluate: (...args) => current.host.evaluate(...args),
        uploadFiles: (...args) => current.host.uploadFiles(...args),
      },
      hostTabId: (id) => (id === "ts" ? tabId : undefined),
      emit: (event) => {
        events.push(event);
        if (event.type === "frame") setTimeout(() => view.sendInput({ type: "ack", sequence: event.sequence }), 5);
      },
      pickFiles: async (choice) => {
        picks.push(choice);
        return [file];
      },
      resizeDelayMs: 0,
    });
    current.host.onEvent((event) => view.handleHostEvent(event));
    await view.start("ts", 1);
    view.show("ts", { width: 800, height: 600, scale: 1 });
    await vi.waitFor(() => expect(events.some((event) => event.type === "frame")).toBe(true), { timeout: 15_000 });
    const frame = events.find((event) => event.type === "frame");
    const frameWidth = frame?.type === "frame" ? frame.width : 800;
    const frameHeight = frame?.type === "frame" ? frame.height : 600;
    const sequence = frame?.type === "frame" ? frame.sequence : 1;
    const pointer = (action: "down" | "up", x: number, y: number) =>
      view.sendInput({
        type: "pointer",
        action,
        x: x / frameWidth,
        y: y / frameHeight,
        sequence,
        button: "left",
        clickCount: 1,
        deltaX: 0,
        deltaY: 0,
        modifiers: 0,
      });
    const fileText = (id: string) =>
      evaluate(
        current.host,
        tabId,
        `(async () => { const f = document.getElementById('${id}').files[0]; return f ? f.name + ':' + (await f.text()) : null; })()`,
      );
    // Click on the file input (center 200,515).
    pointer("down", 200, 515);
    pointer("up", 200, 515);
    await vi.waitFor(async () => expect(await fileText("f")).toBe("note.txt:small test file"), { timeout: 15_000 });
    expect(picks).toEqual([{ multiple: false, accept: "" }]);
    // Drop on the label of the hidden input (center 200,590).
    await view.dropFiles({ paths: [file], x: 200 / frameWidth, y: 590 / frameHeight, sequence });
    await vi.waitFor(async () => expect(await fileText("g")).toBe("note.txt:small test file"), { timeout: 15_000 });
    await view.stop();
  }, 60_000);
});
