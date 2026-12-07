import assert from "node:assert/strict";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer, type Server } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import type { RemoteDesktopDisplay } from "@codebot/contracts/ipc";
import { createCodeBotLogger } from "@codebot/logging";
import { Effect } from "effect";
import { chromium, type Frame, type Page } from "playwright-core";
import { WebSocketServer } from "ws";
import { runCauseEffect } from "../src/backend/effect-boundary";
import type { RemoteDesktopRuntimePaths } from "../src/main/remote-desktop-runtime-artifact";
import { RemoteScreenGateway } from "../src/main/remote-screen-gateway";
import { SunshineMoonlightRuntime } from "../src/main/sunshine-moonlight-runtime";

const logger = createCodeBotLogger("remote-desktop-sound-monitors-e2e");
const ROOT = resolve(import.meta.dirname, "..");
const OUT = resolve(ROOT, ".codebot-build/remote-desktop-sound-monitors-e2e");
const option = (name: string) => process.argv.find((arg) => arg.startsWith(`--${name}=`))?.slice(name.length + 3);
const browserExecutable = option("browser-executable");
const UNUSED_PATHS: RemoteDesktopRuntimePaths = {
  sunshine: "/nonexistent/sunshine",
  moonlightWebServer: "/nonexistent/web-server",
  moonlightStreamer: "/nonexistent/streamer",
};
const DISPLAYS: RemoteDesktopDisplay[] = [
  { id: "1", label: "Built-in display", width: 1512, height: 982, primary: true },
  { id: "2", label: "Studio Display", width: 2560, height: 1440, primary: false },
  { id: "3", label: "Side monitor", width: 1920, height: 1080, primary: false },
];
const STREAM_WITH_SOUND = `<!doctype html><html><head><meta charset="utf-8"></head><body><script>
addEventListener("load", async () => {
  window.codebotE2eFrames = [];
  const streamPath = location.pathname.replace(/\\/moonlight(?:\\/.*)?$/, "/stream");
  const socket = new WebSocket(location.origin.replace(/^http/, "ws") + streamPath);
  socket.addEventListener("message", (event) => window.codebotE2eFrames.push(event.data));
  const element = document.createElement("audio");
  element.autoplay = true;
  element.muted = true;
  document.body.append(element);
  window.codebotE2eAudio = element;
  const context = new AudioContext();
  const oscillator = context.createOscillator();
  const output = context.createMediaStreamDestination();
  oscillator.connect(output);
  oscillator.start();
  const sender = new RTCPeerConnection();
  const receiver = new RTCPeerConnection();
  sender.onicecandidate = (event) => event.candidate && receiver.addIceCandidate(event.candidate);
  receiver.onicecandidate = (event) => event.candidate && sender.addIceCandidate(event.candidate);
  receiver.addEventListener("track", (event) => {
    window.codebotE2eStream = new MediaStream([event.track]);
    element.srcObject = window.codebotE2eStream;
  });
  for (const track of output.stream.getAudioTracks()) sender.addTrack(track, output.stream);
  await sender.setLocalDescription(await sender.createOffer());
  await receiver.setRemoteDescription(sender.localDescription);
  await receiver.setLocalDescription(await receiver.createAnswer());
  await sender.setRemoteDescription(receiver.localDescription);
});
</script></body></html>`;
const CLIENT_PAGE = `<!doctype html><html><head><meta charset="utf-8"></head><body><iframe id="viewer" style="width:800px;height:500px"></iframe><script>
window.codebotE2eMessages = [];
addEventListener("message", (event) => window.codebotE2eMessages.push(event.data));
window.codebotE2eOpen = (url) => { document.getElementById("viewer").src = url; };
window.codebotE2eSetMuted = (muted, origin) =>
  document.getElementById("viewer").contentWindow.postMessage({ source: "codebot-remote-desktop", type: "audio", muted }, origin);
</script></body></html>`;

declare global {
  interface Window {
    codebotE2eAudio?: HTMLAudioElement;
    codebotE2eStream?: MediaStream;
    codebotE2eFrames?: unknown[];
    codebotE2eMessages: unknown[];
    codebotE2eOpen: (url: string) => void;
    codebotE2eSetMuted: (muted: boolean, origin: string) => void;
  }
}

function listen(server: Server): Promise<number> {
  return new Promise((resolveListen) =>
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      resolveListen(typeof address === "object" && address !== null ? address.port : 0);
    }),
  );
}

interface FakeRuntimeCalls {
  live: string[];
  restart: string[];
}

async function startHost(liveSwitch: boolean) {
  const moonlight = createServer((request, response) => {
    if ((request.url ?? "").startsWith("/stream.html")) {
      response.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
      response.end(STREAM_WITH_SOUND);
      return;
    }
    response.writeHead(404);
    response.end();
  });
  const moonlightSockets = new WebSocketServer({ server: moonlight, path: "/api/host/stream" });
  moonlightSockets.on("connection", (socket) => socket.send(JSON.stringify({ CodeBotE2eUpstream: true })));
  const moonlightPort = await listen(moonlight);
  const calls: FakeRuntimeCalls = { live: [], restart: [] };
  const gateway = new RemoteScreenGateway({
    platform: "win32",
    unattended: false,
    runtimePaths: UNUSED_PATHS,
    runtimeStateDirectory: await mkdtemp(join(tmpdir(), "codebot-sound-monitors-e2e-")),
    getRuntimeCredentials: () => Effect.succeed({ username: "codebot-e2e", password: "codebot-local-e2e-only" }),
    getDisplays: () => DISPLAYS,
    getIceServers: () => Effect.succeed([]),
    createRuntime: () => ({
      start: () =>
        Effect.succeed({
          authHeader: "x-codebot-e2e",
          baseUrl: `http://127.0.0.1:${moonlightPort}`,
          hostId: 1,
          hostIds: [1, 2, 3, 4],
          desktopAppId: 1,
          displays: DISPLAYS,
          selectedDisplayId: "1",
        }),
      selectDisplay: (displayId: string) =>
        Effect.sync(() => {
          calls.restart.push(displayId);
        }),
      switchDisplayLive: (displayId: string) =>
        Effect.sync(() => {
          calls.live.push(displayId);
          return liveSwitch;
        }),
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
  server.on("upgrade", (request, socket, head) => {
    const url = new URL(request.url ?? "/", "http://127.0.0.1");
    if (gateway.handlesUpgrade(url)) {
      gateway.handleUpgrade(request, socket, head, url);
      return;
    }
    socket.destroy();
  });
  const origin = `http://127.0.0.1:${await listen(server)}`;
  const session = await runCauseEffect(
    gateway.createSession({
      serverId: `sound-monitors-e2e-${liveSwitch ? "live" : "restart"}`,
      memberId: "sound-monitors-e2e-member",
      teamSessionId: "sound-monitors-e2e-team-session",
      teamSessionExpiresAt: new Date(Date.now() + 86_400_000).toISOString(),
      publicHttpBaseUrl: origin,
    }),
  );
  const close = async () => {
    await runCauseEffect(gateway.stop());
    moonlightSockets.close();
    server.closeAllConnections();
    server.close();
    moonlight.closeAllConnections();
    moonlight.close();
  };
  return { gateway, session, origin, calls, close };
}

async function viewerFrame(page: Page): Promise<Frame> {
  for (;;) {
    const frame = page.frames().find((candidate) => candidate.url().includes("/moonlight/stream.html"));
    if (frame) return frame;
    await page.waitForEvent("framenavigated");
  }
}

async function audioVolumes(frame: Frame): Promise<number[]> {
  return frame.evaluate(() => [...document.querySelectorAll("audio")].map((element) => element.volume));
}

async function waitForVolumes(frame: Frame, volume: number): Promise<number[]> {
  await frame.waitForFunction((expected) => {
    const elements = [...document.querySelectorAll("audio")];
    return elements.length > 0 && elements.every((element) => element.volume === expected);
  }, volume);
  return audioVolumes(frame);
}

async function waitForHost(ready: () => boolean): Promise<void> {
  const deadline = Date.now() + 15_000;
  while (!ready()) {
    if (Date.now() > deadline) throw new Error("The host did not reach the expected state.");
    await new Promise((done) => setTimeout(done, 20));
  }
}

async function sunshineAudioLine(): Promise<{ audio: string[]; liveWithoutStream: boolean }> {
  const stateDirectory = await mkdtemp(join(tmpdir(), "codebot-sound-monitors-config-"));
  try {
    const runtime = new SunshineMoonlightRuntime({
      paths: UNUSED_PATHS,
      stateDirectory,
      platform: "linux",
      credentials: { username: "codebot-e2e", password: "codebot-local-e2e-only" },
      getDisplays: () => DISPLAYS,
      getIceServers: () => Effect.succeed([]),
      allocateSunshineBasePort: () => Effect.succeed(47_990),
      allocateMoonlightPort: () => Effect.succeed(48_990),
      allocateWebRtcPortRange: () => Effect.succeed({ min: 49_000, max: 49_010 }),
      spawnProcess: () => {
        throw new Error("The E2E test does not start Sunshine.");
      },
    });
    await Effect.runPromise(Effect.exit(runtime.start()));
    const liveWithoutStream = await Effect.runPromise(runtime.switchDisplayLive("2"));
    await Effect.runPromise(Effect.exit(runtime.stop()));
    const config = await readFile(join(stateDirectory, "sunshine.conf"), "utf8");
    return { audio: config.split("\n").filter((line) => line.startsWith("stream_audio")), liveWithoutStream };
  } finally {
    await rm(stateDirectory, { force: true, recursive: true });
  }
}

await mkdir(OUT, { recursive: true });
const client = createServer((_request, response) => {
  response.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
  response.end(CLIENT_PAGE);
});
const clientOrigin = `http://127.0.0.1:${await listen(client)}`;
const browser = await chromium.launch({
  ...(browserExecutable ? { executablePath: resolve(browserExecutable) } : {}),
  args: ["--autoplay-policy=no-user-gesture-required", "--use-fake-ui-for-media-stream"],
});
const liveHost = await startHost(true);
const restartHost = await startHost(false);
try {
  const sunshine = await sunshineAudioLine();
  assert.deepEqual(sunshine.audio, ["stream_audio = enabled"]);
  assert.equal(sunshine.liveWithoutStream, false, "A runtime without a stream does not report a live switch.");

  const page = await browser.newPage();
  await page.goto(clientOrigin);
  await page.evaluate(
    (url) => window.codebotE2eOpen(url),
    `${liveHost.session.viewerUrl}#${liveHost.session.viewerGrant}`,
  );
  const frame = await viewerFrame(page);
  await page.waitForFunction(
    (sessionId) =>
      window.codebotE2eMessages.some(
        (message) =>
          typeof message === "object" &&
          message !== null &&
          "type" in message &&
          message.type === "viewer-audio" &&
          "sessionId" in message &&
          message.sessionId === sessionId,
      ),
    liveHost.session.id,
  );
  const audioMessage = await page.evaluate(() =>
    window.codebotE2eMessages.find(
      (message) =>
        typeof message === "object" && message !== null && "type" in message && message.type === "viewer-audio",
    ),
  );
  const beforeMute = await waitForVolumes(frame, 1);

  const viewerOrigin = new URL(liveHost.session.viewerUrl).origin;
  await page.evaluate((origin) => window.codebotE2eSetMuted(true, origin), viewerOrigin);
  const muted = await waitForVolumes(frame, 0);
  await frame.evaluate(() => {
    if (window.codebotE2eAudio) window.codebotE2eAudio.muted = false;
  });
  assert.deepEqual(await audioVolumes(frame), [0], "A click in the viewer does not turn the sound on again.");
  await frame.evaluate(async () => {
    const second = document.createElement("audio");
    document.body.append(second);
    second.srcObject = window.codebotE2eStream ?? null;
    await second.play();
  });
  const mutedWithNewPlayer = await waitForVolumes(frame, 0);
  assert.equal(mutedWithNewPlayer.length, 2);

  await page.evaluate((origin) => window.codebotE2eSetMuted(false, origin), viewerOrigin);
  const unmuted = await waitForVolumes(frame, 1);
  await frame.evaluate(
    () =>
      new Promise<void>((done) => {
        addEventListener("message", () => done(), { once: true });
        window.postMessage({ source: "codebot-remote-desktop", type: "audio", muted: true }, location.origin);
      }),
  );
  assert.deepEqual(await audioVolumes(frame), [1, 1], "Only the parent window can mute the viewer.");
  await page.screenshot({ path: join(OUT, "viewer-with-sound.png") });

  await frame.waitForFunction(() => (window.codebotE2eFrames?.length ?? 0) > 0);
  await waitForHost(() => liveHost.gateway.list()[0]?.phase === "connected");
  const reportsBeforeSwitch = await page.evaluate(() => window.codebotE2eMessages.length);
  await runCauseEffect(liveHost.gateway.selectDisplay("2"));
  assert.deepEqual(liveHost.calls, { live: ["2"], restart: [] });
  const switchReport = await page.waitForFunction(
    (from) =>
      window.codebotE2eMessages
        .slice(from)
        .find(
          (message) =>
            typeof message === "object" &&
            message !== null &&
            "type" in message &&
            message.type === "viewer-state" &&
            "state" in message &&
            message.state === "connected",
        ),
    reportsBeforeSwitch,
  );
  const switchedState = await switchReport.jsonValue();
  const framesSeenByMoonlight = await frame.evaluate(() => window.codebotE2eFrames ?? []);
  assert.ok(
    framesSeenByMoonlight.every((data) => typeof data !== "string" || !data.includes("CodeBotDisplaySwitched")),
    "Moonlight does not receive the display switch frame.",
  );
  assert.equal(liveHost.gateway.list()[0]?.phase, "connected");
  assert.equal(liveHost.gateway.capabilities().selectedDisplayId, "2");
  assert.equal(liveHost.gateway.list()[0]?.selectedDisplayId, "2");
  await runCauseEffect(liveHost.gateway.selectDisplay("2"));
  assert.deepEqual(liveHost.calls.live, ["2"], "Selecting the shown display does nothing.");

  await runCauseEffect(restartHost.gateway.selectDisplay("3"));
  assert.deepEqual(restartHost.calls, { live: ["3"], restart: ["3"] });
  assert.equal(restartHost.gateway.capabilities().selectedDisplayId, "3");

  const report = {
    sunshine,
    sound: { audioMessage, beforeMute, muted, mutedWithNewPlayer, unmuted },
    displays: { live: liveHost.calls, switchedState, framesSeenByMoonlight, restartFallback: restartHost.calls },
  };
  await writeFile(join(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  logger.info("Remote desktop sound and monitors E2E passed.", { report: join(OUT, "report.json") });
} finally {
  await browser.close();
  await liveHost.close();
  await restartHost.close();
  client.close();
}
