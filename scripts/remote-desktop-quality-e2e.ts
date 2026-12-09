import assert from "node:assert/strict";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer, type Server } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createCodeBotLogger } from "@codebot/logging";
import { Effect } from "effect";
import { chromium, type Page } from "playwright-core";
import { z } from "zod";
import { runCauseEffect } from "../src/backend/effect-boundary";
import type { RemoteDesktopRuntimePaths } from "../src/main/remote-desktop-runtime-artifact";
import { RemoteScreenGateway } from "../src/main/remote-screen-gateway";

declare global {
  interface Window {
    codebotQualityE2eReport?: (data: unknown) => void;
    codebotQualityE2eMode?: "healthy" | "stalled";
  }
}

const logger = createCodeBotLogger("remote-desktop-quality-e2e");
const ROOT = resolve(import.meta.dirname, "..");
const OUT = resolve(ROOT, ".codebot-build/remote-desktop-quality-e2e");
const option = (name: string) => process.argv.find((arg) => arg.startsWith(`--${name}=`))?.slice(name.length + 3);
const browserExecutable = option("browser-executable");
const UNUSED_PATHS: RemoteDesktopRuntimePaths = {
  sunshine: "/nonexistent/sunshine",
  moonlightWebServer: "/nonexistent/web-server",
  moonlightStreamer: "/nonexistent/streamer",
};
const DISPLAY = { id: "1", label: "Built-in Retina Display", width: 1512, height: 982, primary: true };
const DISPLAY_PIXELS = { width: 3024, height: 1964 };
const VIEWPORT = { width: 1600, height: 1000 };
const DETECTION_LIMIT_MS = 6_000;
const RAISE_LIMIT_MS = 70_000;
const FAKE_STREAM = `<!doctype html><html><head><meta charset="utf-8"><script>
let frames = 0;
let packets = 0;
setInterval(() => {
  const stalled = window.codebotQualityE2eMode === "stalled";
  frames += stalled ? 0 : 6;
  packets += stalled ? 30 : 50;
}, 100);
window.RTCPeerConnection = class {
  connectionState = "connected";
  async getStats() {
    return new Map([
      ["transport", { id: "transport", type: "transport", selectedCandidatePairId: "pair" }],
      ["pair", { id: "pair", type: "candidate-pair", currentRoundTripTime: 0.02 }],
      ["video", { id: "video", type: "inbound-rtp", kind: "video", framesDecoded: frames, packetsReceived: packets, packetsLost: 0, totalFreezesDuration: 0, pliCount: 0 }],
    ]);
  }
};
</script></head><body><script>addEventListener("load", () => { window.codebotE2ePeer = new RTCPeerConnection(); });</script></body></html>`;

const qualityReportSchema = z.object({
  source: z.literal("codebot-moonlight"),
  type: z.literal("stream-quality"),
  mode: z.string(),
  width: z.number(),
  height: z.number(),
  fps: z.number(),
  bitrate: z.number(),
  change: z.string().optional(),
});
type QualityReport = z.infer<typeof qualityReportSchema>;
const moonlightSettingsSchema = z.object({
  bitrate: z.number(),
  fps: z.number(),
  videoSize: z.literal("custom"),
  videoSizeCustom: z.object({ width: z.number(), height: z.number() }),
});

function listen(server: Server): Promise<number> {
  return new Promise((resolveListen) =>
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      resolveListen(typeof address === "object" && address !== null ? address.port : 0);
    }),
  );
}

async function startHost() {
  const moonlight = createServer((request, response) => {
    if ((request.url ?? "").startsWith("/stream.html")) {
      response.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
      response.end(FAKE_STREAM);
      return;
    }
    response.writeHead(404);
    response.end();
  });
  const moonlightPort = await listen(moonlight);
  const stateDirectory = await mkdtemp(join(tmpdir(), "codebot-quality-e2e-"));
  const gateway = new RemoteScreenGateway({
    platform: "linux",
    sessionEnvironment: { DISPLAY: ":0", XDG_SESSION_TYPE: "x11" },
    unattended: false,
    runtimePaths: UNUSED_PATHS,
    runtimeStateDirectory: stateDirectory,
    getRuntimeCredentials: () => Effect.succeed({ username: "codebot-e2e", password: "codebot-local-e2e-only" }),
    getDisplays: () => [DISPLAY],
    getDisplayPixels: () => DISPLAY_PIXELS,
    getIceServers: () => Effect.succeed([]),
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
  const server = createServer((request, response) => {
    const url = new URL(request.url ?? "/", "http://127.0.0.1");
    if (!gateway.handlesHttp(url)) {
      response.writeHead(404);
      response.end();
      return;
    }
    void runCauseEffect(gateway.handleHttp(request, response, url));
  });
  const origin = `http://127.0.0.1:${await listen(server)}`;
  const session = await runCauseEffect(
    gateway.createSession({
      serverId: "quality-e2e",
      memberId: "quality-e2e-member",
      teamSessionId: "quality-e2e-team-session",
      teamSessionExpiresAt: new Date(Date.now() + 86_400_000).toISOString(),
      publicHttpBaseUrl: origin,
    }),
  );
  const viewerUrl = new URL(session.viewerUrl);
  viewerUrl.searchParams.set("codebotQuality", "auto");
  const close = async () => {
    await runCauseEffect(gateway.stop());
    server.close();
    moonlight.close();
    await rm(stateDirectory, { force: true, recursive: true });
  };
  return { viewerUrl: `${viewerUrl.href}#${session.viewerGrant}`, close };
}

async function reports(page: Page) {
  const received: Array<{ at: number; report: QualityReport }> = [];
  const waiters = new Set<() => void>();
  await page.exposeBinding("codebotQualityE2eReport", (_source, data: unknown) => {
    const parsed = qualityReportSchema.safeParse(data);
    if (!parsed.success) return;
    received.push({ at: Date.now(), report: parsed.data });
    for (const waiter of waiters) waiter();
  });
  const next = (match: (report: QualityReport) => boolean, after: number, timeout: number) =>
    new Promise<{ at: number; report: QualityReport }>((resolveReport, rejectReport) => {
      const find = () => received.find((entry) => entry.at >= after && match(entry.report));
      const done = (entry: { at: number; report: QualityReport }) => {
        waiters.delete(check);
        clearTimeout(timer);
        resolveReport(entry);
      };
      const check = () => {
        const entry = find();
        if (entry) done(entry);
      };
      const timer = setTimeout(() => {
        waiters.delete(check);
        rejectReport(new Error("The viewer did not send the expected stream-quality report in time."));
      }, timeout);
      waiters.add(check);
      check();
    });
  return { received, next };
}

async function moonlightSettings(page: Page) {
  return moonlightSettingsSchema.parse(
    await page.evaluate(() => JSON.parse(localStorage.getItem("mlSettings") ?? "null")),
  );
}

async function setStatsMode(page: Page, mode: "healthy" | "stalled") {
  await page.evaluate((value) => {
    window.codebotQualityE2eMode = value;
  }, mode);
}

const browser = await chromium.launch(
  browserExecutable ? { executablePath: browserExecutable } : { channel: "chrome" },
);
await mkdir(OUT, { recursive: true });
const host = await startHost();
try {
  const page = await browser.newPage({ viewport: VIEWPORT, deviceScaleFactor: 1 });
  await page.addInitScript(() => {
    addEventListener("message", (event) => window.codebotQualityE2eReport?.(event.data));
  });
  const quality = await reports(page);
  const startedAt = Date.now();
  await page.goto(host.viewerUrl);
  await page.waitForURL(/\/moonlight\/stream\.html\?.*codebotQuality=auto/);

  const initial = await quality.next((report) => report.mode === "auto" && !report.change, startedAt, 10_000);
  const initialSettings = await moonlightSettings(page);
  assert.equal(
    initial.report.width,
    1920,
    "Auto fits the 3024 px display to the 1600 px viewer, with a 1920 px floor.",
  );
  assert.equal(initialSettings.videoSizeCustom.width, initial.report.width);
  assert.equal(initialSettings.fps, 60);
  assert.ok(initialSettings.bitrate >= 6_000, "The top step uses at least 6 Mbit/s.");

  await page.waitForTimeout(4_000);
  assert.equal(
    quality.received.some((entry) => entry.report.change),
    false,
    "A healthy stream keeps its quality.",
  );

  const stalledAt = Date.now();
  await setStatsMode(page, "stalled");
  const lowered = await quality.next((report) => report.change === "lower", stalledAt, 15_000);
  const detectionMs = lowered.at - stalledAt;
  assert.ok(detectionMs <= DETECTION_LIMIT_MS, `The viewer lowered the quality after ${detectionMs} ms.`);
  const afterLower = await quality.next((report) => report.mode === "auto" && !report.change, lowered.at, 10_000);
  const loweredSettings = await moonlightSettings(page);
  assert.ok(afterLower.report.fps < initial.report.fps || afterLower.report.bitrate < initial.report.bitrate);
  assert.equal(loweredSettings.bitrate, afterLower.report.bitrate);
  assert.equal(loweredSettings.fps, afterLower.report.fps);

  const raised = await quality.next((report) => report.change === "raise", afterLower.at, RAISE_LIMIT_MS);
  const afterRaise = await quality.next((report) => report.mode === "auto" && !report.change, raised.at, 10_000);
  assert.ok(afterRaise.report.bitrate > afterLower.report.bitrate || afterRaise.report.fps > afterLower.report.fps);

  const modeAt = Date.now();
  await page.evaluate(() => window.postMessage({ source: "codebot", type: "stream-quality", mode: "low" }, "*"));
  await quality.next((report) => report.change === "mode", modeAt, 5_000);
  const low = await quality.next((report) => report.mode === "low" && !report.change, modeAt, 10_000);
  await page.waitForURL(/codebotQuality=low/);
  const lowSettings = await moonlightSettings(page);
  assert.deepEqual(
    { width: low.report.width, fps: lowSettings.fps, bitrate: lowSettings.bitrate },
    { width: 1280, fps: 30, bitrate: 3_000 },
  );

  const lowStalledAt = Date.now();
  await setStatsMode(page, "stalled");
  await page.waitForTimeout(DETECTION_LIMIT_MS + 2_000);
  assert.equal(
    quality.received.some((entry) => entry.at >= lowStalledAt && entry.report.change),
    false,
    "A fixed quality does not change by itself.",
  );

  const report = {
    initial: initial.report,
    initialSettings,
    detectionMs,
    lowered: afterLower.report,
    raiseAfterMs: raised.at - afterLower.at,
    raised: afterRaise.report,
    low: low.report,
    lowSettings,
  };
  await writeFile(join(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  logger.info("Remote desktop quality E2E passed.", { report: join(OUT, "report.json") });
} finally {
  await browser.close();
  await host.close();
}
