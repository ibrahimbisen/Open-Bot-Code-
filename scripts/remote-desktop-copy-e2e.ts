import assert from "node:assert/strict";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer, type Server } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createCodeBotLogger } from "@codebot/logging";
import { Effect } from "effect";
import { chromium, type Frame, type Page } from "playwright-core";
import { z } from "zod";
import { runCauseEffect } from "../src/backend/effect-boundary";
import type { RemoteDesktopRuntimePaths } from "../src/main/remote-desktop-runtime-artifact";
import { RemoteScreenGateway } from "../src/main/remote-screen-gateway";

declare global {
  interface Window {
    codebotCopyE2eReport?: (data: unknown) => void;
    codebotCopyE2eEnable?: (enabled: boolean) => void;
  }
}

const logger = createCodeBotLogger("remote-desktop-copy-e2e");
const ROOT = resolve(import.meta.dirname, "..");
const OUT = resolve(ROOT, ".codebot-build/remote-desktop-copy-e2e");
const option = (name: string) => process.argv.find((arg) => arg.startsWith(`--${name}=`))?.slice(name.length + 3);
const browserExecutable = option("browser-executable");
const UNUSED_PATHS: RemoteDesktopRuntimePaths = {
  sunshine: "/nonexistent/sunshine",
  moonlightWebServer: "/nonexistent/web-server",
  moonlightStreamer: "/nonexistent/streamer",
};
const DISPLAY = { id: "1", label: "Primary display", width: 1920, height: 1080, primary: true };
const MAX_COPY_BYTES = 1_048_576;
const BEFORE_SESSION = "text copied on the host before the session";
const STREAM_PAGE = `<!doctype html><html><head><meta charset="utf-8"></head><body><textarea id="remote"></textarea></body></html>`;

const copyMessageSchema = z.object({
  source: z.literal("codebot-moonlight"),
  type: z.literal("clipboard"),
  sessionId: z.string(),
  text: z.string(),
  written: z.boolean(),
});
type CopyMessage = z.infer<typeof copyMessageSchema>;

function listen(server: Server): Promise<number> {
  return new Promise((resolveListen) =>
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      resolveListen(typeof address === "object" && address !== null ? address.port : 0);
    }),
  );
}

let hostClipboard = BEFORE_SESSION;
const moonlight = createServer((request, response) => {
  if ((request.url ?? "").startsWith("/stream.html")) {
    response.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
    response.end(STREAM_PAGE);
    return;
  }
  response.writeHead(404);
  response.end();
});
const moonlightPort = await listen(moonlight);
const app = createServer((_request, response) => {
  response.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
  response.end(appPage);
});
const appOrigin = `http://127.0.0.1:${await listen(app)}`;
const foreignApp = createServer((_request, response) => {
  response.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
  response.end(foreignPage);
});
const foreignOrigin = `http://127.0.0.1:${await listen(foreignApp)}`;
const stateDirectory = await mkdtemp(join(tmpdir(), "codebot-remote-copy-e2e-"));
const gateway = new RemoteScreenGateway({
  platform: "linux",
  sessionEnvironment: { DISPLAY: ":0" },
  unattended: false,
  runtimePaths: UNUSED_PATHS,
  runtimeStateDirectory: stateDirectory,
  getRuntimeCredentials: () => Effect.succeed({ username: "codebot-e2e", password: "codebot-local-e2e-only" }),
  getDisplays: () => [DISPLAY],
  getIceServers: () => Effect.succeed([]),
  viewerParents: { origins: [appOrigin], loopback: false },
  readClipboard: async () => hostClipboard,
  writeClipboard: async (text) => {
    hostClipboard = text;
  },
  createRuntime: () => ({
    start: () =>
      Effect.succeed({
        authHeader: "x-codebot-e2e",
        baseUrl: `http://127.0.0.1:${moonlightPort}`,
        hostId: 1,
        hostIds: [1, 2, 3, 4],
        desktopAppId: 1,
        displays: [DISPLAY],
        selectedDisplayId: DISPLAY.id,
      }),
    selectDisplay: () => Effect.void,
    stop: () => Effect.void,
  }),
});
const host = createServer((request, response) => {
  const url = new URL(request.url ?? "/", "http://127.0.0.1");
  if (!gateway.handlesHttp(url)) {
    response.writeHead(404);
    response.end();
    return;
  }
  void runCauseEffect(gateway.handleHttp(request, response, url));
});
const hostOrigin = `http://127.0.0.1:${await listen(host)}`;
const session = await runCauseEffect(
  gateway.createSession({
    serverId: "remote-copy-e2e",
    memberId: "remote-copy-e2e-member",
    teamSessionId: "remote-copy-e2e-team-session",
    teamSessionExpiresAt: new Date(Date.now() + 86_400_000).toISOString(),
    publicHttpBaseUrl: hostOrigin,
  }),
);
const viewerOrigin = new URL(session.viewerUrl).origin;
const foreignSession = await runCauseEffect(
  gateway.createSession({
    serverId: "remote-copy-e2e",
    memberId: "remote-copy-e2e-member",
    teamSessionId: "remote-copy-e2e-foreign-session",
    teamSessionExpiresAt: new Date(Date.now() + 86_400_000).toISOString(),
    publicHttpBaseUrl: hostOrigin,
  }),
);
const foreignPage = `<!doctype html><html><head><meta charset="utf-8"></head><body>
<iframe id="viewer" sandbox="allow-scripts allow-forms allow-same-origin" src="${foreignSession.viewerUrl}#${foreignSession.viewerGrant}"></iframe>
</body></html>`;
const appPage = `<!doctype html><html><head><meta charset="utf-8"></head><body>
<input id="app-field">
<iframe id="viewer" sandbox="allow-scripts allow-forms allow-same-origin" src="${session.viewerUrl}#${session.viewerGrant}"></iframe>
<script>
let enabled = true;
const viewer = document.getElementById("viewer");
const send = () => viewer.contentWindow.postMessage({ source: "codebot", type: "clipboard-sync", enabled }, ${JSON.stringify(viewerOrigin)});
viewer.addEventListener("load", send);
window.codebotCopyE2eEnable = (value) => { enabled = value; send(); };
addEventListener("message", (event) => {
  if (event.source !== viewer.contentWindow || event.origin !== ${JSON.stringify(viewerOrigin)}) return;
  navigator.clipboard.writeText(event.data.text).then(
    () => window.codebotCopyE2eReport?.({ ...event.data, written: true }),
    () => window.codebotCopyE2eReport?.({ ...event.data, written: false }),
  );
});
</script></body></html>`;

const browser = await chromium.launch(browserExecutable ? { executablePath: browserExecutable } : {});
const received: CopyMessage[] = [];
const waiters: Array<{ text: string; done: (message: CopyMessage) => void }> = [];

function copyArrives(text: string): Promise<CopyMessage> {
  const found = received.find((message) => message.text === text);
  if (found) return Promise.resolve(found);
  return new Promise((done) => waiters.push({ text, done }));
}

function copyPoll(page: Page, status: number, after: boolean) {
  return page.waitForResponse(
    (response) =>
      new URL(response.url()).pathname.endsWith("/moonlight/codebot-clipboard") &&
      response.request().method() === "GET" &&
      new URL(response.url()).searchParams.has("after") === after &&
      response.status() === status,
    { timeout: 30_000 },
  );
}

async function setHostClipboard(page: Page, text: string): Promise<void> {
  const answered = copyPoll(page, 200, true);
  hostClipboard = text;
  await answered;
}

async function streamFrame(page: Page): Promise<Frame> {
  const existing = page.frames().find((frame) => frame.url().includes("/moonlight/stream.html"));
  if (existing) return existing;
  return page.waitForEvent("framenavigated", {
    predicate: (frame) => frame.url().includes("/moonlight/stream.html"),
    timeout: 30_000,
  });
}

await mkdir(OUT, { recursive: true });
try {
  const context = await browser.newContext();
  await context.grantPermissions(["clipboard-read", "clipboard-write"], { origin: appOrigin });
  const page = await context.newPage();
  await page.exposeBinding("codebotCopyE2eReport", (_source, data: unknown) => {
    const message = copyMessageSchema.safeParse(data);
    if (!message.success) return;
    received.push(message.data);
    for (const waiter of waiters.splice(0)) {
      if (waiter.text === message.data.text) waiter.done(message.data);
      else waiters.push(waiter);
    }
  });
  const baseline = copyPoll(page, 200, false);
  await page.goto(appOrigin);
  const frame = await streamFrame(page);
  const baselineBody = await (await baseline).json();
  assert.deepEqual(Object.keys(baselineBody), ["version"], "The first answer has no text.");
  await frame.locator("#remote").click();

  const first = "first text copied on the host";
  await setHostClipboard(page, first);
  const firstMessage = await copyArrives(first);
  assert.equal(firstMessage.sessionId, session.id);

  const pasted = "text pasted from the viewer";
  const pasteSaved = page.waitForResponse(
    (response) => response.url().endsWith("/moonlight/codebot-clipboard") && response.request().method() === "POST",
  );
  await frame.evaluate((text) => {
    const data = new DataTransfer();
    data.setData("text/plain", text);
    dispatchEvent(new ClipboardEvent("paste", { clipboardData: data }));
  }, pasted);
  assert.equal((await pasteSaved).status(), 204);
  assert.equal(hostClipboard, pasted);
  const second = "second text copied on the host";
  await setHostClipboard(page, second);
  await copyArrives(second);

  const tooLarge = "x".repeat(MAX_COPY_BYTES + 1);
  const tooLargeAnswer = await (async () => {
    const answered = copyPoll(page, 200, true);
    hostClipboard = tooLarge;
    return (await answered).json();
  })();
  assert.equal("text" in tooLargeAnswer, false, "Text of more than 1 MiB is not sent.");

  await page.locator("#app-field").click();
  const unfocused = "text copied while the viewer has no focus";
  await setHostClipboard(page, unfocused);
  const heldWhileUnfocused = received.some((message) => message.text === unfocused);
  await frame.locator("#remote").click();
  await copyArrives(unfocused);

  await page.evaluate(() => window.codebotCopyE2eEnable?.(false));
  const disabled = "text copied after the viewer turned copy off";
  await setHostClipboard(page, disabled);
  const reenabledBaseline = copyPoll(page, 200, false);
  await page.evaluate(() => window.codebotCopyE2eEnable?.(true));
  await reenabledBaseline;
  const afterEnable = "text copied after the viewer turned copy on again";
  await setHostClipboard(page, afterEnable);
  await copyArrives(afterEnable);

  const sessionGone = page.waitForResponse(
    (response) => response.url().includes("/moonlight/codebot-clipboard") && response.status() === 404,
    { timeout: 30_000 },
  );
  await runCauseEffect(gateway.closeSession(session.id));
  await sessionGone;

  const foreign = await context.newPage();
  await foreign.goto(foreignOrigin);
  const foreignFrame = await streamFrame(foreign);
  await foreignFrame.evaluate(() => {
    const calls: string[] = [];
    const nativeFetch = window.fetch.bind(window);
    window.fetch = (input, init) => {
      calls.push(String(input));
      return nativeFetch(input, init);
    };
    addEventListener("message", (event) => {
      if (event.data?.marker === true) document.documentElement.dataset.codebotForeignCalls = JSON.stringify(calls);
    });
  });
  await foreign.evaluate((origin) => {
    const viewer = document.querySelector("iframe")?.contentWindow;
    viewer?.postMessage({ source: "codebot", type: "clipboard-sync", enabled: true }, origin);
    viewer?.postMessage({ marker: true }, origin);
  }, new URL(foreignSession.viewerUrl).origin);
  await foreignFrame.waitForFunction(() => document.documentElement.dataset.codebotForeignCalls !== undefined);
  const foreignCalls = z
    .array(z.string())
    .parse(JSON.parse(await foreignFrame.evaluate(() => document.documentElement.dataset.codebotForeignCalls ?? "[]")));
  assert.equal(
    foreignCalls.some((call) => call.includes("codebot-clipboard")),
    false,
    "A page outside the app origins cannot turn on copy.",
  );
  await runCauseEffect(gateway.closeSession(foreignSession.id));

  const texts = received.map((message) => message.text);
  assert.equal(texts.includes(BEFORE_SESSION), false, "Text from before the session is not sent.");
  assert.equal(texts.includes(pasted), false, "Text that the viewer pasted does not come back.");
  assert.equal(texts.includes(tooLarge), false);
  assert.equal(heldWhileUnfocused, false, "The viewer posts a copy only while it has focus.");
  assert.equal(texts.includes(disabled), false, "No copy arrives while copy is off.");
  assert.deepEqual(texts, [first, second, unfocused, afterEnable]);
  assert.ok(
    received.every((message) => message.written),
    "The app page writes each copy to its clipboard.",
  );
  const viewerClipboard = await page.evaluate(() => navigator.clipboard.readText());
  assert.equal(viewerClipboard, afterEnable);

  const report = {
    sessionId: session.id,
    received: texts,
    baselineAnswer: baselineBody,
    tooLargeAnswerKeys: Object.keys(tooLargeAnswer),
    heldWhileUnfocused,
    viewerClipboard,
    pollingStoppedAfterSession: true,
    foreignOriginRefused: true,
  };
  await writeFile(join(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  logger.info("Remote desktop copy E2E passed.", { report: join(OUT, "report.json") });
} finally {
  await browser.close();
  await runCauseEffect(gateway.stop());
  host.close();
  app.close();
  foreignApp.close();
  moonlight.close();
  await rm(stateDirectory, { force: true, recursive: true });
}
