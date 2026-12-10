// The page actions of a hosted tab against the real host and the test Chrome (never the user's browser): css/role/text
// targets, time limits, typing mode and submit, host waits, upload assignment ids and form fill. Only a local page and
// obvious fake text. Skipped when the host binary or the test Chrome is missing.
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { BrowserCdpEngine } from "../../backend/browser-cdp";
import type { BrowserFillFieldsProgress } from "../../backend/browser-fill-fields";
import { type RustPageRoute, routeEngine } from "../../backend/browser-rust-pages";
import { RustBrowserHost, resolveBrowserHostBinary } from "./browser";

const target = process.env.CARGO_TARGET_DIR ?? "";
const binary = resolveBrowserHostBinary({ CARGO_TARGET_DIR: target });
const chromeRoot = join(
  process.env.CB_BROWSER_ROOT ??
    join(process.env.HOME ?? process.env.USERPROFILE ?? "", "Developer", "browser-test-root"),
  "chrome",
);
const built = target !== "" && existsSync(join(target, "debug", "codebot-browser-host"));
const hasChrome = existsSync(join(chromeRoot, "158.0.8127.107"));

const PAGE = `<!doctype html><meta charset=utf-8><title>actions</title>
<form id=f method=get action="/done"><input id=q name=q aria-label="Query" value="old"><button type=button id=b>Go</button></form>
<input type=file id=up aria-label="Upload"><p id=late hidden>Later text</p>
<script>setTimeout(() => { document.getElementById('late').hidden = false; }, 400);
document.getElementById('b').addEventListener('click', () => { document.title = 'clicked'; });</script>`;

interface Fixture {
  host: RustBrowserHost;
  url: string;
  dir: string;
  server: Server;
  urls: string[];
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
  const dir = mkdtempSync(join(tmpdir(), "cb-browser-test-actions-"));
  const urls: string[] = [];
  const server = createServer((request, response) => {
    urls.push(request.url ?? "");
    response.writeHead(200, { "content-type": "text/html" });
    response.end(PAGE);
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  const port = address && typeof address === "object" ? address.port : 0;
  process.env.CODEBOT_BROWSER_TESTS = "1";
  const host = new RustBrowserHost(binary);
  await host.launch({
    profile: join(dir, "profile"),
    chromeRoot,
    headless: true,
    downloadDir: join(dir, "downloads"),
  });
  fixture = { host, url: `http://127.0.0.1:${port}/`, dir, server, urls };
  return fixture;
}

function engineFor(current: Fixture, hostTabId: string) {
  const state = { document: 1, secret: false, httpSignIn: false };
  const stub = { forContents: () => stub, revealsCardValue: () => false };
  const route: RustPageRoute = {
    host: current.host,
    hostTabId: () => hostTabId,
    state: () => state,
    documentChanged: () => {},
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: the image is never used here.
    createImage: (png) => ({ png }) as never,
  };
  // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub with the methods the actions read.
  return routeEngine(stub as unknown as BrowserCdpEngine, route);
}

function freshProgress(): BrowserFillFieldsProgress {
  return { confirmed: [], failedIndex: null, uncertainIndex: null, stopped: false };
}

async function failureText<A, E>(effect: Effect.Effect<A, E>): Promise<string> {
  const result = await Effect.runPromise(Effect.result(effect));
  if (result._tag === "Success") return "";
  const { failure } = result;
  const cause = typeof failure === "object" && failure !== null && "cause" in failure ? failure.cause : failure;
  if (cause instanceof Error && cause.message === "" && "reason" in cause) return String(cause.reason);
  return cause instanceof Error ? cause.message : String(cause);
}

const pageValue = async (host: RustBrowserHost, tabId: string, expression: string) =>
  (await host.evaluate(tabId, expression)).value;

describe.skipIf(!built || !hasChrome)("page actions of a hosted tab against the real host", () => {
  it("acts on css, role and text targets, types with mode and submit, waits on the host and hands out upload ids", async () => {
    const current = await start();
    const { tabId } = await current.host.openTab(current.url);
    await current.host.navigate(tabId, current.url, "load", 20_000);
    const engine = engineFor(current, tabId);
    const deadline = () => Date.now() + 10_000;

    await Effect.runPromise(engine.click({ kind: "role", role: "button", name: "Go" }, {}, deadline()));
    expect(await pageValue(current.host, tabId, "document.title")).toBe("clicked");

    // Append keeps the old value, replace drops it; submit sends Enter through the host in the same call.
    await Effect.runPromise(engine.type({ kind: "css", selector: "#q" }, "+new", { mode: "append" }, deadline()));
    expect(await pageValue(current.host, tabId, "document.getElementById('q').value")).toBe("old+new");
    await Effect.runPromise(
      engine.type({ kind: "css", selector: "#q" }, "fresh", { mode: "replace", submit: true }, deadline()),
    );
    // The page is navigating while this runs: Chrome may answer "Not attached to an active page" once, so ask again.
    await vi.waitFor(() => Effect.runPromise(engine.waitFor({ url: "/done?q=fresh", state: "load" }, 5_000)), {
      timeout: 20_000,
      interval: 200,
    });
    expect(current.urls.some((url) => url.startsWith("/done?q=fresh"))).toBe(true);

    // The host's own text for a target that is not there.
    expect(await failureText(engine.click({ kind: "css", selector: "#nope" }, {}, Date.now() + 1500))).not.toBe("");

    await current.host.navigate(tabId, current.url, "load", 20_000);
    await vi.waitFor(
      () => Effect.runPromise(engine.waitFor({ text: "Later text", target: { kind: "text", text: "Go" } }, 5_000)),
      { timeout: 20_000, interval: 200 },
    );

    const file = join(current.dir, "upload.txt");
    writeFileSync(file, "fake");
    const resolved: string[] = [];
    const assignment = await Effect.runPromise(
      engine.uploadFiles({ kind: "css", selector: "#up" }, [file], (a) => resolved.push(a.inputId), deadline()),
    );
    expect(assignment.inputId).toMatch(/^[0-9a-f]{32}:\d+$/);
    expect(assignment.inputId.startsWith(`${assignment.documentId}:`)).toBe(true);
    expect(resolved).toEqual([assignment.inputId]);
    expect(engine.hasUploadDocuments()).toBe(true);
    expect([...(await Effect.runPromise(engine.documentIds()))]).toEqual([assignment.documentId]);
    expect(await pageValue(current.host, tabId, "document.getElementById('up').files[0]?.name")).toBe("upload.txt");
  }, 90_000);

  it("fills plain text fields and refuses a field that is not plain text input", async () => {
    const current = await start();
    const { tabId } = await current.host.openTab(current.url);
    await current.host.navigate(tabId, current.url, "load", 20_000);
    const engine = engineFor(current, tabId);
    const snapshot = await current.host.snapshot(tabId, true, {});
    const query = snapshot.elements.find((element) => element.name === "Query");
    const upload = snapshot.elements.find((element) => element.name === "Upload");
    expect(query).toBeDefined();
    const revision = Number(query?.ref.split(":")[0]);
    const progress = freshProgress();
    await Effect.runPromise(
      engine.fillFields(
        revision,
        [{ ref: query?.ref ?? "", text: "typed here" }],
        Date.now() + 15_000,
        progress,
        () => {},
      ),
    );
    expect(progress.confirmed).toEqual([0]);
    expect(await pageValue(current.host, tabId, "document.getElementById('q').value")).toBe("typed here");

    const refused = freshProgress();
    if (upload) {
      const text = await failureText(
        engine.fillFields(revision, [{ ref: upload.ref, text: "x" }], Date.now() + 15_000, refused, () => {}),
      );
      expect(text).toBe("invalid_target");
      expect(refused.confirmed).toEqual([]);
    }
  }, 90_000);
});
